//! Command-line target resolution (`resolve_command_targets`) and file-tool /
//! search-tool subject path resolution (`resolve_subject_paths`) (contract §5, §8).

use std::collections::HashMap;

use crate::policy::limits;
use crate::policy::model::{
    AccessMode, ByteProvenance, Cap, CodeExecution, CommandUnit, ComputeBudget,
    DerivedDestinations, Exhausted, FileType, FilterDialect, FoldRules, FsCaps, Hit, HitMatch,
    HitSource, ModelRedirect, OperandRole, PartId, PartOutcome, PartResult, PipelineId,
    ProtectedSet, ResolveError, ResolvedCallPaths, SearchFilter, Separator, Target, TargetOrigin,
    TargetResolution, ToolEffects, UnitIndex, UnreadReason, ValueRole, Word, WrapperKind,
};
use crate::policy::v4::lex::fold_command_word;
use crate::policy::v4::paths::PathResolver;
use crate::policy::v4::paths::glob::expand_shell_glob_written;
use crate::policy::v4::paths::recursive::{check_filter_on_root, check_recursive_root_impl};
use crate::policy::v4::paths::resolve::{
    join_bytes, resolve_literal_impl, resolve_word_literal, word_entry_path, word_spelling,
};
use crate::policy::v4::paths::sensitive::{
    RootAliases, SharedSensitive, extend_charged, fold_path_listed, lexical_spelling,
    origin_to_part, other_spellings, push_charged, push_target_records, under_bytes,
};

#[derive(Debug, Clone)]
enum CwdState {
    /// The real (canonical) working directory, which resolution uses, and its
    /// written spelling, which protected-name checks use (D-147).
    Known(Vec<u8>, Vec<u8>),
    Unknown,
}

/// Checks `target` against `protected` and records every record: its written
/// spelling's protected names, the canonical check, unlisted equivalences,
/// identity gaps (all through `check_target`'s `Target::written`, D-147,
/// D-149) and `dev`'s alias rule for protected roots that are links.
#[allow(clippy::too_many_arguments)]
fn push_checked(
    target: &Target,
    protected: &ProtectedSet,
    resolver: &dyn PathResolver,
    caps: &mut FsCaps,
    budget: &mut ComputeBudget,
    aliases: &mut RootAliases,
    outcomes: &mut Vec<PartResult>,
) -> Result<(), Exhausted> {
    push_target_records(
        target, protected, resolver, caps, budget, aliases, outcomes, true,
    )
}

/// Charges a clone of `target` (its paths and identities) before it is made (§8).
fn charge_target_clone(target: &Target, budget: &mut ComputeBudget) -> Result<(), Exhausted> {
    let bytes = match &target.resolution {
        TargetResolution::Resolved {
            canonical,
            identities,
            ..
        } => {
            canonical.len()
                + identities.len() * std::mem::size_of::<crate::policy::model::FileIdentity>()
        }
        TargetResolution::Unread(_) => 64,
    };
    budget.charge_alloc(bytes + target.written.as_ref().map_or(0, Vec::len))
}

fn finish_call_exhausted(
    mut out: ResolvedCallPaths,
    part: PartId,
    e: Exhausted,
) -> Result<ResolvedCallPaths, Exhausted> {
    if out.outcomes.is_empty() && !out.multiply_linked_file {
        return Err(e);
    }
    if !out
        .outcomes
        .iter()
        .any(|r| matches!(r.outcome, PartOutcome::Exhausted(_)))
    {
        // Recording the exhaustion itself cannot be charged (the budget is
        // spent): it is one bounded record.
        out.outcomes.push(PartResult {
            part,
            outcome: PartOutcome::Exhausted(e.reason),
        });
    }
    Ok(out)
}

fn ensure_exhausted_recorded(out: &mut ResolvedCallPaths, part: PartId, budget: &ComputeBudget) {
    if let Some(reason) = budget.exhausted_reason()
        && !out
            .outcomes
            .iter()
            .any(|r| matches!(r.outcome, PartOutcome::Exhausted(_)))
    {
        // Recording the exhaustion itself cannot be charged (the budget is
        // spent): it is one bounded record.
        out.outcomes.push(PartResult {
            part,
            outcome: PartOutcome::Exhausted(reason),
        });
    }
}

/// `harmless_set`: the unit is the shell's own `set` with only the options
/// `set_may_move` reads as harmless (`set -e`, `set -euo pipefail`, `set --
/// …`; `harmless_set_units`). It is no tool of §6's table, so P3 gives it
/// no tool name, but the builtin writes no file: only a redirect can make
/// it a writer (M1-52 round 4 verification: `set -e; cd sub` follows the
/// `cd`).
fn unit_is_possible_writer(
    unit: &CommandUnit,
    eff: Option<&ToolEffects>,
    harmless_set: bool,
) -> bool {
    if unit
        .redirects
        .iter()
        .any(ModelRedirect::writes_outside_dev_null)
    {
        return true;
    }
    if harmless_set {
        return false;
    }
    match eff {
        None => true,
        Some(e) => e.writes || e.tool_name.is_none() || !matches!(e.code, CodeExecution::None),
    }
}

/// For each unit, whether it is a harmless `set`: its first word is
/// literally `set`, P1 removed no wrapper, no word comes right after a
/// dropped parenthesis, and `set_may_move` reads every option as harmless.
/// Empty (no unit is) when no unit starts with `set`: that O(1) look at
/// each unit's first word is covered by the caller's per-unit charge, and
/// the rest is charged first (§8).
fn harmless_set_units(
    units: &[CommandUnit],
    budget: &mut ComputeBudget,
) -> Result<Vec<bool>, Exhausted> {
    let starts_with_set =
        |u: &CommandUnit| u.argv.first().map(Word::literal_bytes) == Some(b"set".as_slice());
    if !units.iter().any(starts_with_set) {
        return Ok(Vec::new());
    }
    budget.charge(units.len() as u64 + 1)?;
    budget.charge_alloc(units.len())?;
    let mut out = Vec::with_capacity(units.len());
    for u in units {
        let harmless = starts_with_set(u)
            && u.removed_wrappers.is_empty()
            && {
                budget.charge(u.argv.len() as u64)?;
                !u.argv.iter().any(Word::after_paren)
            }
            && matches!(set_may_move(&u.argv, 0, budget)?, CommandAt::Plain { .. });
        out.push(harmless);
    }
    Ok(out)
}

fn is_path_role(role: OperandRole) -> bool {
    matches!(
        role,
        OperandRole::Path
            | OperandRole::DestinationRoot
            | OperandRole::ProgramFile
            | OperandRole::FlagValue(
                ValueRole::Path | ValueRole::DestinationRoot | ValueRole::ProgramFile
            )
    )
}

fn is_recursive_root_role(role: OperandRole) -> bool {
    matches!(
        role,
        OperandRole::Path | OperandRole::FlagValue(ValueRole::Path)
    )
}

fn is_absolute_or_tilde(word: &Word) -> bool {
    word.literal_bytes().starts_with(b"/") || word.starts_with_unquoted_tilde()
}

fn record_multiply_linked(target: &Target, flag: &mut bool) {
    if let TargetResolution::Resolved {
        multiply_linked: true,
        ..
    } = &target.resolution
    {
        *flag = true;
    }
}

fn compute_subtree_writer(
    pos: usize,
    units: &[CommandUnit],
    effects: &[ToolEffects],
    children_by_parent: &HashMap<Option<UnitIndex>, Vec<usize>>,
    memo: &mut [Option<Option<UnitIndex>>],
    visiting: &mut [bool],
    harmless_set: &[bool],
) -> Option<UnitIndex> {
    if let Some(cached) = memo[pos] {
        return cached;
    }
    if visiting[pos] {
        return None;
    }
    visiting[pos] = true;
    let unit = &units[pos];
    let quiet = harmless_set.get(pos).copied().unwrap_or(false);
    let mut writer = if unit_is_possible_writer(unit, effects.get(pos), quiet) {
        Some(unit.index)
    } else {
        None
    };
    if writer.is_none()
        && let Some(children) = children_by_parent.get(&Some(unit.index))
    {
        for &child_pos in children {
            if let Some(w) = compute_subtree_writer(
                child_pos,
                units,
                effects,
                children_by_parent,
                memo,
                visiting,
                harmless_set,
            ) {
                writer = Some(w);
                break;
            }
        }
    }
    visiting[pos] = false;
    memo[pos] = Some(writer);
    writer
}

struct ExecCtx<'a> {
    units: &'a [CommandUnit],
    effects: &'a [ToolEffects],
    /// P1 left part of the call Unread (a subshell, a background job, a
    /// function body, a substitution…): a `cd` anywhere in it may not run
    /// in this shell, so none is followed (§5, D-201; M1-52 round 2).
    p1_unread: bool,
    /// P1 saw parentheses in the call (`(`, `)`, `()`): a function
    /// definition (`f()`, `f ( )`) may hide there, so `may_change_cwd`
    /// reads every word of a unit (M1-52 round 3, finding 4).
    p1_parens: bool,
    /// An earlier unit of the line, in any scope, may have set shell state
    /// that can redirect a `cd` (`CDPATH`, zsh's `options[autocd]` or
    /// `functions[cd]`…): from then on no `cd` is followed, as §3 makes a
    /// `~` Unread after an earlier unit that may set `HOME` (M1-52 round 4).
    /// Once set it stays set; a child scope's setting reaching its parent
    /// only fails closed.
    state_set: bool,
    start_cwd: &'a [u8],
    protected: &'a ProtectedSet,
    resolver: &'a dyn PathResolver,
    caps: &'a mut FsCaps,
    budget: &'a mut ComputeBudget,
    aliases: &'a mut RootAliases,
    children_by_parent: &'a HashMap<Option<UnitIndex>, Vec<usize>>,
    pipeline_writers: &'a HashMap<PipelineId, UnitIndex>,
    subtree_writers: &'a [Option<UnitIndex>],
    visited: &'a mut [bool],
    out: &'a mut ResolvedCallPaths,
    stopped_too_large: bool,
    exhausted_err: Option<(PartId, Exhausted)>,
}

/// Executes a sibling sequence of command units with its own lexically-scoped
/// `cwd_state` (so nested-shell `cd` never leaks back into the parent scope,
/// while child units inherit the exact cwd their parent unit had when it ran,
/// and child writers still propagate into `earlier_writer`; §5).
fn exec_unit_sequence(
    indices: &[usize],
    initial_cwd: CwdState,
    inherited_pipeline_taint: Option<UnitIndex>,
    earlier_writer: &mut Option<UnitIndex>,
    ctx: &mut ExecCtx<'_>,
) {
    let mut cwd_state = initial_cwd;
    let mut active_pipeline: Option<PipelineId> = None;
    let mut active_pipeline_writer: Option<UnitIndex> = None;
    // The unit just before is a `cd` the model followed: it knows that `cd`
    // ran and succeeded (§5, D-201; M1-52 B3).
    let mut prev_cd_succeeded = false;

    for &idx in indices {
        if ctx.stopped_too_large || ctx.exhausted_err.is_some() {
            return;
        }
        if ctx.visited[idx] {
            continue;
        }
        ctx.visited[idx] = true;

        let unit = &ctx.units[idx];
        let eff = ctx.effects.get(idx);

        // If we just left a pipeline that had a writer, promote it to `earlier_writer`.
        if unit.pipeline_id != active_pipeline {
            if let Some(pw) = active_pipeline_writer.take() {
                earlier_writer.get_or_insert(pw);
            }
            active_pipeline = unit.pipeline_id;
        }

        let own_pipeline_taint = unit
            .pipeline_id
            .and_then(|pid| ctx.pipeline_writers.get(&pid).copied());
        let pipeline_taint = own_pipeline_taint.or(inherited_pipeline_taint);
        let after_writer_taint = if pipeline_taint.is_some() {
            None
        } else {
            *earlier_writer
        };

        let mut unit_target_parts: Vec<PartId> = Vec::new();
        let mut saw_explicit_recursive_root = false;
        let mut mv_source_is_dir = false;

        if matches!(cwd_state, CwdState::Unknown)
            && let Err(err) = push_charged(
                &mut ctx.out.outcomes,
                PartResult {
                    part: PartId::Unit(unit.index),
                    outcome: PartOutcome::Unread(UnreadReason::UnknownCwd),
                },
                ctx.budget,
            )
        {
            ctx.exhausted_err = Some((PartId::WholeCall, err));
            return;
        }
        // The cwd this unit runs in, for checks that resolve part of one of
        // its words later (`key=value` values; §5, M1-52 B2). Charged first.
        if let CwdState::Known(c, w) = &cwd_state {
            let bytes = c.len() + w.len() + std::mem::size_of::<(UnitIndex, Vec<u8>, Vec<u8>)>();
            if let Err(err) = ctx
                .budget
                .charge(bytes as u64)
                .and_then(|()| ctx.budget.charge_alloc(bytes))
            {
                ctx.exhausted_err = Some((PartId::WholeCall, err));
                return;
            }
            ctx.out.unit_cwds.push((unit.index, c.clone(), w.clone()));
        }

        // `mv`'s trigger is a directory SOURCE (annex: `WhenSourceIsDir`). With
        // the table's all-`Path` operands, the last path operand is the
        // destination, unless a `-t` / `--target-directory` form names it,
        // in which case every path operand may be a source (round-3 finding 8).
        let mv_destination = mv_destination_operand(unit, eff);

        // Resolve operands according to ToolEffects roles & access modes.
        for (argv_index, word) in unit.argv.iter().enumerate() {
            let (role, access) = match eff {
                Some(e) => {
                    let r = e
                        .roles
                        .get(argv_index)
                        .copied()
                        .unwrap_or(if argv_index == 0 {
                            OperandRole::Command
                        } else {
                            OperandRole::Path
                        });
                    let a = e
                        .operand_access
                        .get(argv_index)
                        .copied()
                        .unwrap_or(AccessMode::ReadWrite);
                    (r, a)
                }
                None => (
                    if argv_index == 0 {
                        OperandRole::Command
                    } else {
                        OperandRole::Path
                    },
                    AccessMode::ReadWrite,
                ),
            };

            if !is_path_role(role) {
                continue;
            }

            if ctx.out.targets.len() >= limits::MAX_PATHS {
                if let Err(err) = push_charged(
                    &mut ctx.out.outcomes,
                    PartResult {
                        part: PartId::WholeCall,
                        outcome: PartOutcome::TooLarge(Cap::Paths),
                    },
                    ctx.budget,
                ) {
                    ctx.exhausted_err = Some((PartId::WholeCall, err));
                    return;
                }
                ctx.stopped_too_large = true;
                return;
            }

            let part = PartId::Operand {
                unit: unit.index,
                argv_index,
            };
            let origin = TargetOrigin::Operand {
                unit: unit.index,
                argv_index,
            };
            if let Err(err) = push_charged(&mut unit_target_parts, part.clone(), ctx.budget) {
                ctx.exhausted_err = Some((PartId::WholeCall, err));
                return;
            }

            let (cur_cwd, cur_written): (&[u8], &[u8]) = match &cwd_state {
                CwdState::Known(c, w) => (c.as_slice(), w.as_slice()),
                CwdState::Unknown => {
                    if !is_absolute_or_tilde(word) {
                        let unread_t = Target {
                            origin,
                            access,
                            resolution: TargetResolution::Unread(UnreadReason::UnknownCwd),
                            written: None,
                        };
                        if let Err(err) = push_charged(
                            &mut ctx.out.outcomes,
                            PartResult {
                                part,
                                outcome: PartOutcome::Unread(UnreadReason::UnknownCwd),
                            },
                            ctx.budget,
                        ) {
                            ctx.exhausted_err = Some((PartId::WholeCall, err));
                            return;
                        }
                        if let Err(err) = push_charged(&mut ctx.out.targets, unread_t, ctx.budget) {
                            ctx.exhausted_err = Some((PartId::WholeCall, err));
                            return;
                        }
                        continue;
                    }
                    (ctx.start_cwd, ctx.start_cwd)
                }
            };

            let is_rec_root =
                eff.is_some_and(|e| e.reads_recursively) && is_recursive_root_role(role);
            if is_rec_root {
                saw_explicit_recursive_root = true;
            }

            if word.has_unquoted_glob() {
                let (exp, exact_entries) = match expand_shell_glob_written(
                    word,
                    cur_cwd,
                    cur_written,
                    &ctx.protected.home,
                    part.clone(),
                    access,
                    ctx.resolver,
                    ctx.caps,
                    ctx.budget,
                ) {
                    Ok(exp) => exp,
                    Err(e) => {
                        ctx.exhausted_err = Some((part, e));
                        return;
                    }
                };
                for unread in exp.unread {
                    if let Err(err) = push_charged(
                        &mut ctx.out.outcomes,
                        PartResult {
                            part: part.clone(),
                            outcome: PartOutcome::Unread(unread),
                        },
                        ctx.budget,
                    ) {
                        ctx.exhausted_err = Some((PartId::WholeCall, err));
                        return;
                    }
                }
                for (target, entry_path) in exp.exact_matches.into_iter().zip(exact_entries) {
                    if ctx.out.targets.len() >= limits::MAX_PATHS {
                        if let Err(err) = push_charged(
                            &mut ctx.out.outcomes,
                            PartResult {
                                part: PartId::WholeCall,
                                outcome: PartOutcome::TooLarge(Cap::Paths),
                            },
                            ctx.budget,
                        ) {
                            ctx.exhausted_err = Some((PartId::WholeCall, err));
                            return;
                        }
                        ctx.stopped_too_large = true;
                        return;
                    }
                    record_multiply_linked(&target, &mut ctx.out.multiply_linked_file);
                    if is_rec_root && let Some(e) = eff {
                        match check_recursive_root_impl(
                            &target,
                            e.links,
                            &e.filters,
                            ctx.protected,
                            ctx.resolver,
                            ctx.caps,
                            ctx.budget,
                            ctx.aliases,
                        ) {
                            Ok(rec) => {
                                ctx.out.multiply_linked_file |= rec.multiply_linked_file;
                                // On exhaustion the hits are kept and the branch below records it.
                                let _ =
                                    extend_charged(&mut ctx.out.outcomes, rec.outcomes, ctx.budget);
                                // the walk's established targets, for rules
                                // (integrated review 1, finding 1)
                                let _ =
                                    extend_charged(&mut ctx.out.targets, rec.targets, ctx.budget);
                                if ctx.budget.is_exhausted() {
                                    ensure_exhausted_recorded(ctx.out, part.clone(), ctx.budget);
                                    if let Err(err) =
                                        push_charged(&mut ctx.out.targets, target, ctx.budget)
                                    {
                                        ctx.exhausted_err = Some((PartId::WholeCall, err));
                                        return;
                                    }
                                    return;
                                }
                            }
                            Err(err) => {
                                ctx.exhausted_err = Some((part, err));
                                return;
                            }
                        }
                    } else if let Err(err) = push_checked(
                        &target,
                        ctx.protected,
                        ctx.resolver,
                        ctx.caps,
                        ctx.budget,
                        ctx.aliases,
                        &mut ctx.out.outcomes,
                    ) {
                        ctx.exhausted_err = Some((part, err));
                        return;
                    }
                    if eff.is_some_and(|e| {
                        e.derived_destinations == DerivedDestinations::WhenSourceIsDir
                    }) && role == OperandRole::Path
                        && Some(argv_index) != mv_destination
                    {
                        match source_is_dir_or_unknown(
                            &target,
                            entry_path.as_deref(),
                            ctx.resolver,
                            ctx.caps,
                            ctx.budget,
                        ) {
                            Ok(is_dir) => {
                                if is_dir {
                                    mv_source_is_dir = true;
                                }
                            }
                            Err(err) => {
                                ctx.exhausted_err = Some((part, err));
                                return;
                            }
                        }
                    }
                    if let Err(err) = push_charged(&mut ctx.out.targets, target, ctx.budget) {
                        ctx.exhausted_err = Some((PartId::WholeCall, err));
                        return;
                    }
                }
                let mut emitted_variant = false;
                for target in exp.variant_only_matches {
                    if ctx.out.targets.len() >= limits::MAX_PATHS {
                        if let Err(err) = push_charged(
                            &mut ctx.out.outcomes,
                            PartResult {
                                part: PartId::WholeCall,
                                outcome: PartOutcome::TooLarge(Cap::Paths),
                            },
                            ctx.budget,
                        ) {
                            ctx.exhausted_err = Some((PartId::WholeCall, err));
                            return;
                        }
                        ctx.stopped_too_large = true;
                        return;
                    }
                    if !emitted_variant {
                        emitted_variant = true;
                        if let Err(err) = ctx.budget.charge_alloc(word.literal_bytes().len()) {
                            ctx.exhausted_err = Some((PartId::WholeCall, err));
                            return;
                        }
                        if let Err(err) = push_charged(
                            &mut ctx.out.outcomes,
                            PartResult {
                                part: part.clone(),
                                outcome: PartOutcome::Unread(UnreadReason::VariantOnlyGlobMatch {
                                    pattern: word.literal_bytes().to_vec(),
                                }),
                            },
                            ctx.budget,
                        ) {
                            ctx.exhausted_err = Some((PartId::WholeCall, err));
                            return;
                        }
                    }
                    if let Err(err) = push_charged(&mut ctx.out.targets, target, ctx.budget) {
                        ctx.exhausted_err = Some((PartId::WholeCall, err));
                        return;
                    }
                }
            } else {
                let written_spelling =
                    match word_spelling(word, cur_written, &ctx.protected.home, ctx.budget) {
                        Ok(w) => w,
                        Err(e) => {
                            ctx.exhausted_err = Some((part, e));
                            return;
                        }
                    };
                let entry_path =
                    match word_entry_path(word, cur_cwd, &ctx.protected.home, ctx.budget) {
                        Ok(p) => p,
                        Err(e) => {
                            ctx.exhausted_err = Some((part, e));
                            return;
                        }
                    };
                let target = match resolve_word_literal(
                    word,
                    cur_cwd,
                    &ctx.protected.home,
                    origin,
                    access,
                    ctx.resolver,
                    ctx.caps,
                    ctx.budget,
                ) {
                    Ok(t) => t,
                    Err(e) => {
                        ctx.exhausted_err = Some((part, e));
                        return;
                    }
                };
                let mut target = target;
                target.written = written_spelling;
                record_multiply_linked(&target, &mut ctx.out.multiply_linked_file);
                if is_rec_root && let Some(e) = eff {
                    match check_recursive_root_impl(
                        &target,
                        e.links,
                        &e.filters,
                        ctx.protected,
                        ctx.resolver,
                        ctx.caps,
                        ctx.budget,
                        ctx.aliases,
                    ) {
                        Ok(rec) => {
                            ctx.out.multiply_linked_file |= rec.multiply_linked_file;
                            // On exhaustion the hits are kept and the branch below records it.
                            let _ = extend_charged(&mut ctx.out.outcomes, rec.outcomes, ctx.budget);
                            let _ = extend_charged(&mut ctx.out.targets, rec.targets, ctx.budget);
                            if ctx.budget.is_exhausted() {
                                ensure_exhausted_recorded(ctx.out, part.clone(), ctx.budget);
                                if let Err(err) =
                                    push_charged(&mut ctx.out.targets, target, ctx.budget)
                                {
                                    ctx.exhausted_err = Some((PartId::WholeCall, err));
                                    return;
                                }
                                return;
                            }
                        }
                        Err(err) => {
                            ctx.exhausted_err = Some((part, err));
                            return;
                        }
                    }
                } else if let Err(err) = push_checked(
                    &target,
                    ctx.protected,
                    ctx.resolver,
                    ctx.caps,
                    ctx.budget,
                    ctx.aliases,
                    &mut ctx.out.outcomes,
                ) {
                    ctx.exhausted_err = Some((part, err));
                    return;
                }
                if eff
                    .is_some_and(|e| e.derived_destinations == DerivedDestinations::WhenSourceIsDir)
                    && role == OperandRole::Path
                    && Some(argv_index) != mv_destination
                {
                    match source_is_dir_or_unknown(
                        &target,
                        entry_path.as_deref(),
                        ctx.resolver,
                        ctx.caps,
                        ctx.budget,
                    ) {
                        Ok(is_dir) => {
                            if is_dir {
                                mv_source_is_dir = true;
                            }
                        }
                        Err(err) => {
                            ctx.exhausted_err = Some((part, err));
                            return;
                        }
                    }
                }
                if let Err(err) = push_charged(&mut ctx.out.targets, target, ctx.budget) {
                    ctx.exhausted_err = Some((PartId::WholeCall, err));
                    return;
                }
            }
        }

        // Implicit cwd root for recursive readers with no explicit path operand
        // (e.g. `rg pat`, `grep -r pat`, `find`).
        if let Some(e) = eff
            && e.reads_recursively
            && !saw_explicit_recursive_root
        {
            let implicit_part = PartId::Unit(unit.index);
            if let Err(err) =
                push_charged(&mut unit_target_parts, implicit_part.clone(), ctx.budget)
            {
                ctx.exhausted_err = Some((PartId::WholeCall, err));
                return;
            }
            match &cwd_state {
                CwdState::Known(cur, cur_written) => {
                    if let Err(err) = ctx.budget.charge_alloc(cur_written.len()) {
                        ctx.exhausted_err = Some((implicit_part, err));
                        return;
                    }
                    let written_spelling = Some(cur_written.clone());
                    let target = match resolve_literal_impl(
                        cur,
                        cur,
                        &ctx.protected.home,
                        TargetOrigin::ImplicitCwd {
                            unit: Some(unit.index),
                        },
                        AccessMode::Read,
                        ctx.resolver,
                        ctx.caps,
                        ctx.budget,
                    ) {
                        Ok(t) => t,
                        Err(err) => {
                            ctx.exhausted_err = Some((implicit_part, err));
                            return;
                        }
                    };
                    let mut target = target;
                    target.written = written_spelling;
                    record_multiply_linked(&target, &mut ctx.out.multiply_linked_file);
                    match check_recursive_root_impl(
                        &target,
                        e.links,
                        &e.filters,
                        ctx.protected,
                        ctx.resolver,
                        ctx.caps,
                        ctx.budget,
                        ctx.aliases,
                    ) {
                        Ok(rec) => {
                            ctx.out.multiply_linked_file |= rec.multiply_linked_file;
                            // On exhaustion the hits are kept and the branch below records it.
                            let _ = extend_charged(&mut ctx.out.outcomes, rec.outcomes, ctx.budget);
                            let _ = extend_charged(&mut ctx.out.targets, rec.targets, ctx.budget);
                            if let Err(err) = push_charged(&mut ctx.out.targets, target, ctx.budget)
                            {
                                ctx.exhausted_err = Some((PartId::WholeCall, err));
                                return;
                            }
                            if ctx.budget.is_exhausted() {
                                ensure_exhausted_recorded(ctx.out, implicit_part, ctx.budget);
                                return;
                            }
                        }
                        Err(err) => {
                            ctx.exhausted_err = Some((implicit_part, err));
                            return;
                        }
                    }
                }
                CwdState::Unknown => {
                    if let Err(err) = push_charged(
                        &mut ctx.out.targets,
                        Target {
                            origin: TargetOrigin::ImplicitCwd {
                                unit: Some(unit.index),
                            },
                            access: AccessMode::Read,
                            resolution: TargetResolution::Unread(UnreadReason::UnknownCwd),
                            written: None,
                        },
                        ctx.budget,
                    ) {
                        ctx.exhausted_err = Some((PartId::WholeCall, err));
                        return;
                    }
                }
            }
        }

        // Redirects (§3, §5).
        for (redirect_index, redir) in unit.redirects.iter().enumerate() {
            let Some(target_word) = redir.target() else {
                continue;
            };
            if ctx.out.targets.len() >= limits::MAX_PATHS {
                if let Err(err) = push_charged(
                    &mut ctx.out.outcomes,
                    PartResult {
                        part: PartId::WholeCall,
                        outcome: PartOutcome::TooLarge(Cap::Paths),
                    },
                    ctx.budget,
                ) {
                    ctx.exhausted_err = Some((PartId::WholeCall, err));
                    return;
                }
                ctx.stopped_too_large = true;
                return;
            }
            let access = match redir {
                ModelRedirect::Read { .. } => AccessMode::Read,
                ModelRedirect::Write { .. }
                | ModelRedirect::Append { .. }
                | ModelRedirect::ErrWrite { .. }
                | ModelRedirect::ErrAppend { .. } => AccessMode::Write,
                ModelRedirect::Dup { .. } | ModelRedirect::Close { .. } => continue,
            };
            let part = PartId::Redirect {
                unit: unit.index,
                redirect_index,
            };
            let origin = TargetOrigin::Redirect {
                unit: unit.index,
                redirect_index,
            };
            if let Err(err) = push_charged(&mut unit_target_parts, part.clone(), ctx.budget) {
                ctx.exhausted_err = Some((PartId::WholeCall, err));
                return;
            }

            let (cur_cwd, cur_written): (&[u8], &[u8]) = match &cwd_state {
                CwdState::Known(c, w) => (c.as_slice(), w.as_slice()),
                CwdState::Unknown => {
                    if !is_absolute_or_tilde(target_word) {
                        if let Err(err) = push_charged(
                            &mut ctx.out.outcomes,
                            PartResult {
                                part,
                                outcome: PartOutcome::Unread(UnreadReason::UnknownCwd),
                            },
                            ctx.budget,
                        ) {
                            ctx.exhausted_err = Some((PartId::WholeCall, err));
                            return;
                        }
                        if let Err(err) = push_charged(
                            &mut ctx.out.targets,
                            Target {
                                origin,
                                access,
                                resolution: TargetResolution::Unread(UnreadReason::UnknownCwd),
                                written: None,
                            },
                            ctx.budget,
                        ) {
                            ctx.exhausted_err = Some((PartId::WholeCall, err));
                            return;
                        }
                        continue;
                    }
                    (ctx.start_cwd, ctx.start_cwd)
                }
            };

            let written_spelling =
                match word_spelling(target_word, cur_written, &ctx.protected.home, ctx.budget) {
                    Ok(w) => w,

                    Err(e) => {
                        ctx.exhausted_err = Some((part, e));

                        return;
                    }
                };

            let target = match resolve_word_literal(
                target_word,
                cur_cwd,
                &ctx.protected.home,
                origin,
                access,
                ctx.resolver,
                ctx.caps,
                ctx.budget,
            ) {
                Ok(t) => t,
                Err(err) => {
                    ctx.exhausted_err = Some((part, err));
                    return;
                }
            };

            let mut target = target;

            target.written = written_spelling;
            record_multiply_linked(&target, &mut ctx.out.multiply_linked_file);
            if let Err(err) = push_checked(
                &target,
                ctx.protected,
                ctx.resolver,
                ctx.caps,
                ctx.budget,
                ctx.aliases,
                &mut ctx.out.outcomes,
            ) {
                ctx.exhausted_err = Some((part, err));
                return;
            }
            if let Err(err) = push_charged(&mut ctx.out.targets, target, ctx.budget) {
                ctx.exhausted_err = Some((PartId::WholeCall, err));
                return;
            }
        }

        // Derived destinations (§5, §10 row 18): makes the writer itself Unread,
        // while any destination-root hit checked above still stands.
        if let Some(e) = eff {
            let derived = match e.derived_destinations {
                DerivedDestinations::None => false,
                DerivedDestinations::Always => true,
                DerivedDestinations::WhenSourceIsDir => mv_source_is_dir,
            };
            if derived {
                let pushed = ctx
                    .budget
                    .charge_alloc(e.tool_name.map_or(7, str::len))
                    .and_then(|()| {
                        push_charged(
                            &mut ctx.out.outcomes,
                            PartResult {
                                part: PartId::Unit(unit.index),
                                outcome: PartOutcome::Unread(UnreadReason::DerivedDestinations {
                                    tool: e.tool_name.unwrap_or("unknown").to_string(),
                                }),
                            },
                            ctx.budget,
                        )
                    });
                if let Err(err) = pushed {
                    ctx.exhausted_err = Some((PartId::WholeCall, err));
                    return;
                }
            }
        }

        // Intra-call writer effects (§5, §10 row 21): targets of every unit
        // after a possible writer, and every stage of a pipeline containing a
        // possible writer, are Unread (hard-deny hits already pushed still stand).
        if let Some(writer_unit) = pipeline_taint {
            if unit_target_parts.is_empty() {
                if unit.index != writer_unit
                    && let Err(err) = push_charged(
                        &mut ctx.out.outcomes,
                        PartResult {
                            part: PartId::Unit(unit.index),
                            outcome: PartOutcome::Unread(
                                UnreadReason::PipelineWithPossibleWriter { writer_unit },
                            ),
                        },
                        ctx.budget,
                    )
                {
                    ctx.exhausted_err = Some((PartId::WholeCall, err));
                    return;
                }
            } else {
                for p in &unit_target_parts {
                    if let Err(err) = push_charged(
                        &mut ctx.out.outcomes,
                        PartResult {
                            part: p.clone(),
                            outcome: PartOutcome::Unread(
                                UnreadReason::PipelineWithPossibleWriter { writer_unit },
                            ),
                        },
                        ctx.budget,
                    ) {
                        ctx.exhausted_err = Some((PartId::WholeCall, err));
                        return;
                    }
                }
            }
        } else if let Some(writer_unit) = after_writer_taint {
            if unit_target_parts.is_empty() {
                if let Err(err) = push_charged(
                    &mut ctx.out.outcomes,
                    PartResult {
                        part: PartId::Unit(unit.index),
                        outcome: PartOutcome::Unread(UnreadReason::AfterPossibleWriter {
                            writer_unit,
                        }),
                    },
                    ctx.budget,
                ) {
                    ctx.exhausted_err = Some((PartId::WholeCall, err));
                    return;
                }
            } else {
                for p in &unit_target_parts {
                    if let Err(err) = push_charged(
                        &mut ctx.out.outcomes,
                        PartResult {
                            part: p.clone(),
                            outcome: PartOutcome::Unread(UnreadReason::AfterPossibleWriter {
                                writer_unit,
                            }),
                        },
                        ctx.budget,
                    ) {
                        ctx.exhausted_err = Some((PartId::WholeCall, err));
                        return;
                    }
                }
            }
        }

        // Execute nested-shell children at the EXACT cwd `unit` had when it ran,
        // isolating any `cd` inside the child from `unit`'s parent scope (§5).
        if let Some(children) = ctx.children_by_parent.get(&Some(unit.index)) {
            if let CwdState::Known(c, w) = &cwd_state
                && let Err(err) = ctx.budget.charge_alloc(c.len() + w.len())
            {
                ctx.exhausted_err = Some((PartId::WholeCall, err));
                return;
            }
            let child_entry_cwd = cwd_state.clone();
            let mut child_earlier_writer = *earlier_writer;
            exec_unit_sequence(
                children,
                child_entry_cwd,
                pipeline_taint,
                &mut child_earlier_writer,
                ctx,
            );
            if ctx.stopped_too_large || ctx.exhausted_err.is_some() || ctx.budget.is_exhausted() {
                return;
            }
            // If a child inside a non-pipelined `-c` script wrote to disk, later
            // outer units run after that writer.
            if let Some(cw) = child_earlier_writer
                && earlier_writer.is_none()
            {
                if unit.pipeline_id.is_some() {
                    active_pipeline_writer.get_or_insert(cw);
                } else {
                    *earlier_writer = Some(cw);
                }
            }
        }

        // Update the cwd for later sibling units in THIS scope only (§5).
        // §5 ("`cd` to a literal path in the model moves resolution … Any
        // other `cd` makes the cwd unknown") and D-201 (a `cd` moves
        // resolution only when the model knows it runs and succeeds), as an
        // allowlist (M1-52 round 2): a unit whose command may move this
        // shell's cwd (`may_change_cwd`, which fails closed: every unit but
        // a plain literal command outside the `cd` family, round 3)
        // makes the cwd unknown, unless it is a plain `cd` the model follows
        // (`next_cwd_after_cd`) in a line P1 read whole, after no possible
        // writer, and certain to run: at the start, after `;` or a newline,
        // or after `&&` behind a `cd` the model followed (`cd a && cd b`).
        // After `||` it may run or not. Every other command, nested shells
        // included, runs in a child or can't move this shell's cwd. An
        // unknown cwd stays unknown for the rest of the scope. No `cd` is
        // followed after an earlier unit of the line that may have set
        // shell state that can redirect it (`ctx.state_set`, round 4).
        let after_followed_cd = prev_cd_succeeded;
        prev_cd_succeeded = false;
        let mut sets_state = false;
        let moves = may_change_cwd(
            unit,
            &ctx.protected.folds,
            ctx.p1_parens,
            &mut sets_state,
            ctx.budget,
        );
        let state_set_before = ctx.state_set;
        ctx.state_set |= sets_state;
        match moves {
            Err(err) => {
                ctx.exhausted_err = Some((PartId::Unit(unit.index), err));
                return;
            }
            Ok(false) => {}
            Ok(true) => {
                let certain_to_run = match unit.separator_before {
                    Separator::And => after_followed_cd,
                    Separator::Or => false,
                    Separator::Start | Separator::Semi | Separator::Newline | Separator::Pipe => {
                        true
                    }
                };
                let may_follow = certain_to_run
                    && !ctx.p1_unread
                    && !state_set_before
                    && earlier_writer.is_none()
                    && eff.is_none_or(|e| e.unread.is_empty());
                cwd_state = if may_follow {
                    match next_cwd_after_cd(
                        unit,
                        &cwd_state,
                        ctx.protected,
                        ctx.resolver,
                        ctx.caps,
                        ctx.budget,
                    ) {
                        Ok(next) => next,
                        Err(err) => {
                            ctx.exhausted_err = Some((PartId::Unit(unit.index), err));
                            return;
                        }
                    }
                } else {
                    CwdState::Unknown
                };
                prev_cd_succeeded = matches!(cwd_state, CwdState::Known(..));
            }
        }

        // Record possible-writer status for later units.
        if let Some(w) = ctx.subtree_writers[idx] {
            if unit.pipeline_id.is_some() {
                active_pipeline_writer.get_or_insert(w);
            } else {
                earlier_writer.get_or_insert(w);
            }
        }
    }

    if let Some(pw) = active_pipeline_writer.take() {
        earlier_writer.get_or_insert(pw);
    }
}

/// Implementation of `v4::paths::resolve_command_targets` (contract §5, §8).
#[allow(clippy::too_many_arguments)]
pub(crate) fn resolve_command_targets_impl(
    units: &[CommandUnit],
    effects: &[ToolEffects],
    p1_unread: bool,
    p1_parens: bool,
    start_cwd: &[u8],
    protected: &ProtectedSet,
    resolver: &dyn PathResolver,
    caps: &mut FsCaps,
    budget: &mut ComputeBudget,
) -> Result<ResolvedCallPaths, Exhausted> {
    let mut out = ResolvedCallPaths::default();

    // A line whose path operands and redirect targets alone exceed MAX_PATHS
    // is Too large before any budget is spent (§1: TooLarge is above
    // Exhausted); its record survives an exhausted budget.
    let candidate_paths: usize = units
        .iter()
        .enumerate()
        .map(|(pos, u)| {
            let operands = (1..u.argv.len())
                .filter(|&i| {
                    let role = effects
                        .get(pos)
                        .and_then(|e| e.roles.get(i).copied())
                        .unwrap_or(OperandRole::Path);
                    is_path_role(role)
                })
                .count();
            operands + u.redirects.len()
        })
        .sum();
    if candidate_paths > limits::MAX_PATHS {
        let too_large = PartResult {
            part: PartId::WholeCall,
            outcome: PartOutcome::TooLarge(Cap::Paths),
        };
        if let Err(e) = push_charged(&mut out.outcomes, too_large, budget) {
            return finish_call_exhausted(out, PartId::WholeCall, e);
        }
        return Ok(out);
    }

    // The execution-tree maps below hold one small entry per unit; their
    // storage (with hash-table overhead) is charged first (§8).
    budget.charge((units.len() + start_cwd.len() + 1) as u64)?;
    budget.charge_alloc(
        start_cwd
            .len()
            .saturating_mul(2)
            .saturating_add(units.len().saturating_mul(160)),
    )?;

    // Build the execution tree from `parent_unit` and `depth` so nested-shell
    // children resolve at their parent's entry cwd regardless of flattening
    // order, and child `cd` changes stay isolated from the parent scope (§5).
    let mut index_to_pos: HashMap<UnitIndex, usize> = HashMap::with_capacity(units.len());
    for (pos, u) in units.iter().enumerate() {
        index_to_pos.insert(u.index, pos);
    }

    let mut children_by_parent: HashMap<Option<UnitIndex>, Vec<usize>> = HashMap::new();
    let mut orphans: Vec<usize> = Vec::new();
    for (pos, u) in units.iter().enumerate() {
        match u.parent_unit {
            None if u.depth == 0 => {
                children_by_parent.entry(None).or_default().push(pos);
            }
            Some(parent_idx) if index_to_pos.contains_key(&parent_idx) => {
                children_by_parent
                    .entry(Some(parent_idx))
                    .or_default()
                    .push(pos);
            }
            _ => {
                // Detached or depth>0 unit with missing parent: resolve fail-closed
                // under `Unknown` cwd so it is never silently dropped.
                orphans.push(pos);
            }
        }
    }

    // Compute per-unit subtree writer status bottom-up so pipelines whose stage
    // invokes a writing nested shell taint every stage of the pipeline (§5).
    let mut memo: Vec<Option<Option<UnitIndex>>> = vec![None; units.len()];
    let mut visiting: Vec<bool> = vec![false; units.len()];
    let mut subtree_writers: Vec<Option<UnitIndex>> = Vec::with_capacity(units.len());
    let harmless_set = harmless_set_units(units, budget)?;
    for pos in 0..units.len() {
        let w = compute_subtree_writer(
            pos,
            units,
            effects,
            &children_by_parent,
            &mut memo,
            &mut visiting,
            &harmless_set,
        );
        subtree_writers.push(w);
    }

    // Pre-scan pipelines so every stage of a pipeline containing a possible
    // writer — including stages BEFORE the writer — is tainted (§5, §10 row 21).
    let mut pipeline_writers: HashMap<PipelineId, UnitIndex> = HashMap::new();
    for (pos, unit) in units.iter().enumerate() {
        if let Some(pid) = unit.pipeline_id
            && let Some(w) = subtree_writers[pos]
        {
            pipeline_writers.entry(pid).or_insert(w);
        }
    }

    let mut visited = vec![false; units.len()];
    let mut earlier_writer: Option<UnitIndex> = None;

    let top_level: Vec<usize> = children_by_parent.get(&None).cloned().unwrap_or_default();

    let mut aliases = RootAliases::default();
    let mut ctx = ExecCtx {
        units,
        effects,
        p1_unread,
        p1_parens,
        state_set: false,
        start_cwd,
        protected,
        resolver,
        caps,
        budget,
        aliases: &mut aliases,
        children_by_parent: &children_by_parent,
        pipeline_writers: &pipeline_writers,
        subtree_writers: &subtree_writers,
        visited: &mut visited,
        out: &mut out,
        stopped_too_large: false,
        exhausted_err: None,
    };

    exec_unit_sequence(
        &top_level,
        CwdState::Known(start_cwd.to_vec(), start_cwd.to_vec()),
        None,
        &mut earlier_writer,
        &mut ctx,
    );

    if !ctx.stopped_too_large && ctx.exhausted_err.is_none() && !ctx.budget.is_exhausted() {
        // Resolve any detached orphans or cycle members under Unknown cwd.
        let remaining: Vec<usize> = orphans
            .into_iter()
            .chain((0..units.len()).filter(|&i| !ctx.visited[i]))
            .collect();
        if !remaining.is_empty() {
            exec_unit_sequence(
                &remaining,
                CwdState::Unknown,
                None,
                &mut earlier_writer,
                &mut ctx,
            );
        }
    }

    let exhausted_err = ctx.exhausted_err.take();
    if let Some((part, err)) = exhausted_err {
        return finish_call_exhausted(out, part, err);
    }

    Ok(out)
}

/// The argv index of `mv`'s destination operand, which is not a source for
/// the `WhenSourceIsDir` trigger: the last path-role operand. `None` (every
/// path operand may be a source) when the unit is not such a writer or when a
/// `-t` / `--target-directory` form may name the destination elsewhere; a
/// short-option cluster containing `t` counts, conservatively.
fn mv_destination_operand(unit: &CommandUnit, eff: Option<&ToolEffects>) -> Option<usize> {
    let e = eff.filter(|e| e.derived_destinations == DerivedDestinations::WhenSourceIsDir)?;
    let mut options_ended = false;
    for w in unit.argv.iter().skip(1) {
        let b = w.literal_bytes();
        if options_ended {
            continue;
        }
        if b == b"--" {
            options_ended = true;
        } else if b.starts_with(b"--target-directory")
            || (b.len() > 1 && b[0] == b'-' && b[1] != b'-' && b.contains(&b't'))
        {
            return None;
        }
    }
    (1..unit.argv.len())
        .rev()
        .find(|&i| is_path_role(e.roles.get(i).copied().unwrap_or(OperandRole::Path)))
}

/// Whether an `mv` source is a directory (or can't be established as not
/// one): the source's final entry is checked with `lstat` BEFORE following
/// it, since `mv` moves a link itself, not the directory it points to
/// (review 4, finding 6). `entry` is that final entry's path; without one the
/// target's canonical path is the fallback.
fn source_is_dir_or_unknown(
    target: &Target,
    entry: Option<&[u8]>,
    resolver: &dyn PathResolver,
    caps: &mut FsCaps,
    budget: &mut ComputeBudget,
) -> Result<bool, Exhausted> {
    let path = match (entry, &target.resolution) {
        (Some(p), _) => p,
        (None, TargetResolution::Resolved { canonical, .. }) => canonical.as_slice(),
        (None, TargetResolution::Unread(_)) => return Ok(true),
    };
    match resolver.lstat(path, caps, budget) {
        Ok(md) => Ok(md.file_type == FileType::Dir),
        Err(ResolveError::NotFound) => Ok(false),
        Err(ResolveError::Io(_) | ResolveError::CapReached(_)) => Ok(true),
        Err(ResolveError::Exhausted(e)) => Err(e),
    }
}

/// Command words that may move this shell's cwd, now or through a later
/// word (folded, CR-19): the `cd` family and the builtins that run code in
/// this shell (M1-52 round 2), and those that define what a later word runs
/// or run code at a later point (`function`, `alias`, `trap`) (round 3,
/// finding 4). Round 4, finding 3: zsh's `repeat` (`repeat 1 cd sub`) and
/// `emulate` (`emulate zsh -c 'cd sub'`) run a later word in this shell;
/// `setopt` and `unsetopt` may turn on `AUTO_CD` (a bare folder name then
/// moves the cwd) or `NULL_GLOB` (a glob command word that matches nothing
/// drops out, and the next word runs), as bash's `shopt` may turn on
/// `nullglob`; `enable`, `disable` and `autoload` change what a later `cd`
/// runs (`enable -n cd` and zsh's `disable cd` leave a `cd` that doesn't
/// move this shell, which the model would otherwise follow).
const MAY_MOVE_CWD: &[&str] = &[
    "cd", "chdir", "pushd", "popd", "eval", "source", ".", "function", "alias", "trap", "repeat",
    "emulate", "setopt", "unsetopt", "shopt", "enable", "disable", "autoload",
];

/// Command words that are resolved after expansion and run a later word as
/// the command (`command`, `builtin`, `exec`, zsh's `noglob` and
/// `nocorrect`), or whose arguments `command_at` reads (`set`): a glob that
/// may name one of them may move the cwd too (`[c]ommand cd sub`, `[s]et
/// -J`; round 4, finding 3).
const GLOB_MAY_NAME_TOO: &[&str] = &["command", "builtin", "exec", "set", "noglob", "nocorrect"];

/// `set` option letters that can't move the cwd or change what a later word
/// runs, in bash and zsh alike (`-e` errexit, `-u` nounset, `-x` xtrace,
/// `-v` verbose); `o` takes the next word as an option name. Any other
/// letter (zsh's `-J` is `AUTO_CD`, `-G` is `NULL_GLOB`) is read as "may
/// move" (round 4, finding 3).
const SET_SAFE_LETTERS: &[u8] = b"euxv";

/// `set -o` names that are safe for the same reason, folded (ASCII
/// lowercase, `_` and `-` dropped, so zsh's `ERR_EXIT` is `errexit`).
const SET_SAFE_NAMES: &[&str] = &["errexit", "nounset", "pipefail", "xtrace", "verbose"];

/// The longest `SET_SAFE_NAMES` entry's length (`pipefail`): `set_may_move`
/// folds a name into a buffer this long.
const SET_NAME_MAX: usize = 8;

const _: () = {
    let mut k = 0;
    while k < SET_SAFE_NAMES.len() {
        assert!(SET_SAFE_NAMES[k].len() <= SET_NAME_MAX);
        k += 1;
    }
};

/// Words that come before a unit's command word without being it (folded):
/// reserved words and `!` that open or continue a compound, zsh's `-`,
/// `noglob` and `nocorrect`, which run the next word as the command (round
/// 3, finding 4).
const BEFORE_COMMAND: &[&str] = &[
    "{",
    "!",
    "if",
    "then",
    "else",
    "elif",
    "while",
    "until",
    "do",
    "-",
    "noglob",
    "nocorrect",
];

/// Words that open a compound command or a function body: after a command
/// word, in a line where P1 saw parentheses, they make the unit a function
/// definition (`f() if cd sub; then :; fi`, `f ( ) { cd sub; }`).
const OPENS_BODY: &[&str] = &["{", "if", "while", "until", "for", "case", "select"];

/// Whether `unit` may move this shell's cwd (§5: `cd` and "any other `cd`";
/// D-201). Fail closed (M1-52 round 3, finding 4): false only when the
/// unit's command word is a plain literal outside `MAY_MOVE_CWD`, and the
/// unit defines no function.
/// - The command word comes after leading `NAME=value` assignments, the
///   words in `BEFORE_COMMAND`, and `time`, `builtin`, `command` or `exec`
///   with their options up to `--`. §4 wrappers were already removed by P1;
///   a `cd` behind one is caught here and then not followed by
///   `next_cwd_after_cd`.
/// - A command word with live expansion (an unquoted or double-quoted `$`
///   or backquote: `$X`, `cd${IFS}sub`, `$(echo cd)`): true. One with an
///   unquoted glob: true when the glob may name a word of `MAY_MOVE_CWD`
///   (`c?` may be `cd`; `c?t` and `/bin/ca*` can't be).
/// - A command word in `MAY_MOVE_CWD`: true.
/// - A function definition: an unquoted `{` after the command word
///   (`f() { cd sub; }`), or, in a line where P1 saw parentheses
///   (`p1_parens`, where `f()`, `f ( )` and a `case` arm's `a)` hide, each
///   followed by a command), any later word that opens a body or is in
///   `MAY_MOVE_CWD`, or that has live expansion other than a lone `$`
///   (zsh's `f() cd sub`, `f() $X`). A lone `$` is the `$` of `$(…)`,
///   whose own words are read here too (`$(echo cd)`). The definition makes
///   the cwd unknown for the rest of the scope, so a later call (`f`) is
///   covered too.
/// - A word P1 read right after a parenthesis it dropped
///   (`Word::after_paren`) starts a command position, which is read like
///   the first (`command_at`): `f() $(printf 'c%s' d) sub`, `b) $(printf
///   'c%s' d) sub`, `a) FOO=1 cd sub`.
///
/// zsh's `=cmd` runs the external program, in a child: false. A unit of
/// nothing but assignments and prefixes runs no command: false. Every word
/// read is charged first (§8), and each is read once (round 4, finding 2):
/// a marked word that an earlier command position already read past (as an
/// assignment, a prefix, an option or a `set` argument) isn't read again.
/// From there `command_at` would find a plain word (an option) or reach
/// the same command word, so the skip changes no answer.
///
/// `sets_state` is set when the unit may also set shell state that can
/// redirect a later `cd` (round 4, the in-line half of the forms found
/// while reading finding 3; see `command_at`). A function definition sets
/// it too: the function may be named `cd`.
fn may_change_cwd(
    unit: &CommandUnit,
    folds: &FoldRules,
    p1_parens: bool,
    sets_state: &mut bool,
    budget: &mut ComputeBudget,
) -> Result<bool, Exhausted> {
    let argv = &unit.argv;
    let (i, mut read_to) = match command_at(argv, 0, folds, sets_state, budget)? {
        CommandAt::MayMove => return Ok(true),
        CommandAt::NoCommand => return Ok(false),
        CommandAt::Plain { at, read_to } => (at, read_to),
    };
    for (j, w) in argv.iter().enumerate().skip(i + 1) {
        // a word right after a parenthesis P1 dropped may be in command
        // position (`f() $(printf 'c%s' d) sub`, `a) cd sub`): it is read
        // as a command word (round 3, finding 4's residual), unless an
        // earlier command position read past it
        if w.after_paren() && j > read_to {
            match command_at(argv, j, folds, sets_state, budget)? {
                CommandAt::MayMove => return Ok(true),
                CommandAt::NoCommand => read_to = argv.len(),
                CommandAt::Plain { read_to: end, .. } => read_to = end,
            }
        }
        budget.charge(w.len() as u64 + 1)?;
        let b = w.literal_bytes();
        if b == b"{" && w.is_all_unquoted() {
            *sets_state = true;
            return Ok(true);
        }
        if p1_parens {
            if b != b"$" && has_live_expansion(w) {
                *sets_state = true;
                return Ok(true);
            }
            let folded = fold_command_word(w, folds, budget)?;
            if OPENS_BODY.contains(&folded.as_str()) || MAY_MOVE_CWD.contains(&folded.as_str()) {
                *sets_state = true;
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// Builtins that set shell state in this shell (variables, options,
/// functions, aliases, the command hash table, modules), any of which can
/// redirect a later `cd`: `CDPATH`, zsh's `cdpath`, `options[autocd]`,
/// `functions[cd]`, `aliases[cd]`, bash's `BASH_ALIASES[cd]` (round 4).
/// Folded (CR-19). `MAY_MOVE_CWD` (`eval`, `source`, `alias`, `setopt`,
/// `shopt`, `enable`…) counts too, `set` is read by `set_may_move`, and
/// `printf` counts with an option (`printf -v CDPATH …`).
const SETS_STATE: &[&str] = &[
    "export",
    "declare",
    "typeset",
    "local",
    "readonly",
    "integer",
    "float",
    "private",
    "read",
    "getopts",
    "mapfile",
    "readarray",
    "vared",
    "let",
    "unset",
    "unalias",
    "unfunction",
    "functions",
    "hash",
    "unhash",
    "zmodload",
    // zsh's `print -v NAME …` assigns, `options[autocd]` and
    // `functions[ls]` among the names (round 5, finding 2)
    "print",
];

/// `MAY_MOVE_CWD` words that change no state but the cwd and the directory
/// stack, which the model tracks itself (§5): a followed `cd` keeps a later
/// `cd` followable (`cd sub && cd deep`).
const MOVES_CWD_ONLY: &[&str] = &["cd", "chdir", "pushd", "popd"];

/// What a command position of a unit runs, for `may_change_cwd`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CommandAt {
    /// It may move this shell's cwd: a word with live expansion, a glob that
    /// may name `MAY_MOVE_CWD`, or a word of `MAY_MOVE_CWD`.
    MayMove,
    /// A plain literal command outside `MAY_MOVE_CWD`, at argv index `at`.
    /// `read_to` is the last index read (`at`, or past `set`'s arguments).
    Plain { at: usize, read_to: usize },
    /// Only assignments and prefixes up to the end of the unit.
    NoCommand,
}

/// Reads the command position that starts at `argv[start]`: skips leading
/// `NAME=value` assignments, the words in `BEFORE_COMMAND`, and `time`,
/// `builtin`, `command` or `exec` with their `-…` options up to `--`, then
/// classifies the command word (see `may_change_cwd`). Every word read is
/// charged first (§8). Round 4, finding 3:
/// - An unquoted `{` in the command word (other than the reserved word `{`
///   itself) is brace expansion, which may build `cd sub` (`{cd,sub}`):
///   "may move".
/// - An option word of `time`, `builtin`, `command` or `exec` with live
///   expansion or an unquoted `{` may split into more words, a command among
///   them (`command -$X` with `X='p cd sub'`): "may move".
/// - A glob that may name `GLOB_MAY_NAME_TOO` counts as well as one that may
///   name `MAY_MOVE_CWD`.
/// - `set` is read with its arguments (`set_may_move`).
///
/// It also sets `sets_state` when this command position may set shell state
/// that can redirect a later `cd` (round 4, after §3's rule for `HOME`: an
/// earlier unit of the line that may set it makes the later use Unread).
/// Fail closed: anything but a plain literal command outside `SETS_STATE`
/// and `MAY_MOVE_CWD` (a followed `cd`, `pushd` and `popd` excepted, which
/// change only what the model tracks) and outside `set`'s and `printf`'s
/// setting forms. So an assignment (prefix or standalone, to any name), a
/// command word with live expansion, an unquoted `{` or an unquoted glob,
/// and the builtins of `SETS_STATE` all set it.
///
/// State that can make a later word other than `cd` move the cwd also makes
/// this position "may move", so the cwd is unknown from the next unit on:
/// zsh's `options[autocd]=on` (a bare folder name then moves the cwd),
/// `functions[ls]='cd sub'` and `aliases[ls]=…` (`is_element_assignment`),
/// and the builtins of `SETS_STATE` and `printf -v`, which may assign those
/// elements (`read 'functions[ls]'`). A plain `NAME=value` sets only a
/// variable (`CDPATH` among them), which can redirect a `cd` but runs no
/// code: it sets `sets_state` and leaves the cwd known (`X=1; cat f`).
fn command_at(
    argv: &[Word],
    start: usize,
    folds: &FoldRules,
    sets_state: &mut bool,
    budget: &mut ComputeBudget,
) -> Result<CommandAt, Exhausted> {
    let mut i = start;
    loop {
        let Some(w) = argv.get(i) else {
            return Ok(CommandAt::NoCommand);
        };
        // every pass over `w` below, charged before any runs (§8; round 5,
        // finding 5): `is_assignment` and `is_element_assignment` take up
        // to two each, `has_live_expansion` and `has_unquoted_brace` one
        // each. `read_glob` and `fold_command_word` charge their own.
        budget.charge((w.len() as u64).saturating_mul(6) + 1)?;
        if is_assignment(w.literal_bytes()) {
            *sets_state = true;
            i += 1;
            continue;
        }
        if is_element_assignment(w.literal_bytes()) {
            *sets_state = true;
            return Ok(CommandAt::MayMove);
        }
        let reserved_brace = w.literal_bytes() == b"{";
        if has_live_expansion(w) || (!reserved_brace && has_unquoted_brace(w)) {
            *sets_state = true;
            return Ok(CommandAt::MayMove);
        }
        // a glob pattern (not a lone `[` such as the `test` builtin) may
        // expand to any command, a state-setting one among them
        if let Some(may_name) = read_glob(w, budget)? {
            *sets_state = true;
            if may_name {
                return Ok(CommandAt::MayMove);
            }
        }
        let folded = fold_command_word(w, folds, budget)?;
        if BEFORE_COMMAND.contains(&folded.as_str()) {
            i += 1;
            continue;
        }
        if matches!(folded.as_str(), "time" | "builtin" | "command" | "exec") {
            i += 1;
            while let Some(opt) = argv.get(i) {
                // two passes: `has_live_expansion`, `has_unquoted_brace`
                budget.charge((opt.len() as u64).saturating_mul(2) + 1)?;
                let b = opt.literal_bytes();
                if b.len() > 1 && b[0] == b'-' {
                    if has_live_expansion(opt) || has_unquoted_brace(opt) {
                        *sets_state = true;
                        return Ok(CommandAt::MayMove);
                    }
                    i += 1;
                    if b == b"--" {
                        break;
                    }
                } else {
                    break;
                }
            }
            continue;
        }
        if MAY_MOVE_CWD.contains(&folded.as_str()) {
            if !MOVES_CWD_ONLY.contains(&folded.as_str()) {
                *sets_state = true;
            }
            return Ok(CommandAt::MayMove);
        }
        if folded == "set" {
            let read = set_may_move(argv, i, budget)?;
            if read == CommandAt::MayMove {
                *sets_state = true;
            }
            return Ok(read);
        }
        if SETS_STATE.contains(&folded.as_str()) {
            *sets_state = true;
            return Ok(CommandAt::MayMove);
        }
        if folded == "printf"
            && let Some(first) = argv.get(i + 1)
        {
            // `printf -v NAME …` assigns; any option, or a first word that
            // may become one, counts: live expansion, or an unquoted glob
            // (`?v` matches a file `-v`; round 5, finding 2). Two passes,
            // charged first.
            budget.charge((first.len() as u64).saturating_mul(2) + 1)?;
            let b = first.literal_bytes();
            if (b.first() == Some(&b'-') && b != b"--")
                || has_live_expansion(first)
                || first.has_unquoted_glob()
            {
                *sets_state = true;
                return Ok(CommandAt::MayMove);
            }
        }
        return Ok(CommandAt::Plain { at: i, read_to: i });
    }
}

/// `NAME[subscript]=value` or `NAME[subscript]+=value`: an assignment to an
/// array or hash element, which bash and zsh read as an assignment before
/// any glob (zsh's `options[autocd]=on`, `functions[cd]=…`, `aliases[ls]=…`;
/// bash's `BASH_ALIASES[cd]=…`). Over-approximated: a shell name, a `[`,
/// and a later `]=` or `]+=`, quotes in the subscript not looked at. The
/// caller charged the bytes.
fn is_element_assignment(b: &[u8]) -> bool {
    let name_len = b
        .iter()
        .position(|c| !(c.is_ascii_alphanumeric() || *c == b'_'))
        .unwrap_or(b.len());
    if name_len == 0 || b[0].is_ascii_digit() || b.get(name_len) != Some(&b'[') {
        return false;
    }
    b[name_len..].windows(2).any(|p| p == b"]=" || p == b"]+")
}

/// Reads the arguments of `set` at `argv[at]` (round 4, finding 3): zsh's
/// `set -J` and `set -o autocd` turn on `AUTO_CD` (a bare folder name then
/// moves the cwd), `set -G` turns on `NULL_GLOB`. Fail closed: "may move"
/// unless every option before `--` is a cluster of `SET_SAFE_LETTERS`
/// (`-e`, `-euo pipefail`, `+x`) whose `o` names are in `SET_SAFE_NAMES`.
/// A word that doesn't start with `-` or `+` is a positional parameter,
/// harmless; so is everything after `--`, which isn't read. A word with
/// live expansion, an unquoted `{` or an unquoted glob before `--` may
/// become any option: "may move". A lone `-` or `+` is read as "may move"
/// too. The reading stops before a word P1 marked as coming right after a
/// parenthesis, which `may_change_cwd` reads as a command position. Every
/// word is charged before it is read (§8).
fn set_may_move(
    argv: &[Word],
    at: usize,
    budget: &mut ComputeBudget,
) -> Result<CommandAt, Exhausted> {
    let mut read_to = at;
    let mut names_due = 0usize;
    for (k, a) in argv.iter().enumerate().skip(at + 1) {
        if a.after_paren() {
            break;
        }
        // up to four passes over the word: expansion, brace, glob, name
        budget.charge((a.len() as u64).saturating_mul(4) + 1)?;
        read_to = k;
        if has_live_expansion(a) || has_unquoted_brace(a) || a.has_unquoted_glob() {
            return Ok(CommandAt::MayMove);
        }
        let b = a.literal_bytes();
        if names_due > 0 {
            names_due -= 1;
            // folded into a fixed buffer, no allocation (round 5, finding
            // 5): the longest safe name, `pipefail`, has 8 bytes, so a
            // longer folded name is no safe one
            let mut name = [0u8; SET_NAME_MAX];
            let mut len = 0usize;
            for &c in b {
                if c == b'_' || c == b'-' {
                    continue;
                }
                if len == SET_NAME_MAX {
                    return Ok(CommandAt::MayMove);
                }
                name[len] = c.to_ascii_lowercase();
                len += 1;
            }
            if !SET_SAFE_NAMES.iter().any(|n| n.as_bytes() == &name[..len]) {
                return Ok(CommandAt::MayMove);
            }
            continue;
        }
        match b.first() {
            Some(b'-') if b == b"--" => break,
            Some(b'-' | b'+') => {
                if b.len() == 1 {
                    return Ok(CommandAt::MayMove);
                }
                for &c in &b[1..] {
                    if c == b'o' {
                        names_due += 1;
                    } else if !SET_SAFE_LETTERS.contains(&c) {
                        return Ok(CommandAt::MayMove);
                    }
                }
            }
            _ => {}
        }
    }
    Ok(CommandAt::Plain { at, read_to })
}

/// `NAME=value` or `NAME+=value` with a shell name (`[A-Za-z_][A-Za-z0-9_]*`):
/// an assignment before the command word. The caller charged the bytes.
fn is_assignment(b: &[u8]) -> bool {
    let Some(eq) = b.iter().position(|&c| c == b'=') else {
        return false;
    };
    let name = b[..eq].strip_suffix(b"+").unwrap_or(&b[..eq]);
    matches!(name.first(), Some(c) if c.is_ascii_alphabetic() || *c == b'_')
        && name.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'_')
}

/// The word has live expansion: an unquoted or double-quoted `$` or
/// backquote, so the shell doesn't run its literal bytes. The caller
/// charged the bytes.
fn has_live_expansion(w: &Word) -> bool {
    w.literal_bytes()
        .iter()
        .zip(w.provenance())
        .any(|(&b, &p)| {
            matches!(b, b'$' | b'`')
                && matches!(p, ByteProvenance::Unquoted | ByteProvenance::DoubleQuoted)
        })
}

/// The word has an unquoted `{`, which bash and zsh may brace-expand into
/// several words (`{cd,sub}`, `c{d,}`). The caller charged the bytes.
fn has_unquoted_brace(w: &Word) -> bool {
    w.literal_bytes()
        .iter()
        .zip(w.provenance())
        .any(|(&b, &p)| b == b'{' && p == ByteProvenance::Unquoted)
}

/// One element of a command-word glob, for `glob_may_name`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum GlobAtom {
    /// Any bytes: an unquoted `*`, or the rest of a word whose bracket
    /// expression holds another `[` (`[[:alpha:]]`), read as anything.
    Any,
    /// One byte: an unquoted `?` or a `[…]` bracket expression. A class
    /// matches one character; the names are ASCII, so one byte suffices.
    One,
    /// The byte itself, ASCII lowercase.
    Byte(u8),
}

/// Reads a word as glob atoms, a superset of what the shell may match, in
/// linear time (round 4, finding 1): every byte is visited at most three
/// times (once by the main pass, once by at most one search for a `]`, and
/// once more as the peek after a `[` in that search), so the caller charges
/// `3 × len + 1` before calling. Returns the atoms and the number of byte
/// visits.
/// - A bracket expression is an unquoted `[`, then an optional unquoted `!`
///   or `^`, then an optional `]` that is a member, up to the first
///   unquoted `]`: one byte. If an unquoted `[:`, `[=` or `[.` comes first
///   (a character class, an equivalence class or a collating symbol, whose
///   own `]` would end the search too early), the rest of the word is read
///   as `Any`, a superset.
/// - An unquoted `[` with no unquoted `]` after it is a literal `[`. Once a
///   search for a `]` fails, no later `[` searches again: none remains.
pub(super) fn glob_atoms(bytes: &[u8], prov: &[ByteProvenance]) -> (Vec<GlobAtom>, usize) {
    let unquoted = |j: usize| prov[j] == ByteProvenance::Unquoted;
    let mut atoms = Vec::with_capacity(bytes.len());
    let mut visits = 0usize;
    let mut no_close = false;
    let mut k = 0;
    while k < bytes.len() {
        visits += 1;
        let b = bytes[k];
        if !unquoted(k) {
            atoms.push(GlobAtom::Byte(b.to_ascii_lowercase()));
            k += 1;
            continue;
        }
        match b {
            b'*' => atoms.push(GlobAtom::Any),
            b'?' => atoms.push(GlobAtom::One),
            b'[' if !no_close => {
                let mut s = k + 1;
                if s < bytes.len() && unquoted(s) && matches!(bytes[s], b'!' | b'^') {
                    visits += 1;
                    s += 1;
                }
                if s < bytes.len() && bytes[s] == b']' {
                    visits += 1;
                    s += 1;
                }
                let mut end = None;
                for j in s..bytes.len() {
                    visits += 1;
                    if unquoted(j) && bytes[j] == b']' {
                        end = Some((j, false));
                        break;
                    }
                    if unquoted(j) && bytes[j] == b'[' && j + 1 < bytes.len() {
                        visits += 1;
                        if matches!(bytes[j + 1], b':' | b'=' | b'.') {
                            end = Some((j, true));
                            break;
                        }
                    }
                }
                match end {
                    Some((_, true)) => {
                        atoms.push(GlobAtom::Any);
                        return (atoms, visits);
                    }
                    Some((j, false)) => {
                        atoms.push(GlobAtom::One);
                        k = j + 1;
                        continue;
                    }
                    None => {
                        no_close = true;
                        atoms.push(GlobAtom::Byte(b'['));
                    }
                }
            }
            b => atoms.push(GlobAtom::Byte(b.to_ascii_lowercase())),
        }
        k += 1;
    }
    (atoms, visits)
}

/// Whether `w`, a command word with an unquoted glob, may expand to a word
/// of `MAY_MOVE_CWD`, `GLOB_MAY_NAME_TOO`, `SETS_STATE` or `printf`: its
/// atoms (`glob_atoms`) are matched against each name, ASCII case ignored
/// (a superset). False for a word without an unquoted glob. Every step is
/// charged before it runs (§8).
pub(super) fn glob_may_name(w: &Word, budget: &mut ComputeBudget) -> Result<bool, Exhausted> {
    Ok(read_glob(w, budget)? == Some(true))
}

/// `glob_may_name`'s reading: `None` when the word is no pattern at all
/// (no unquoted glob character, or only `[`s with no `]`, as the `test`
/// builtin `[` and bash's `[[`), else whether it may name such a word.
fn read_glob(w: &Word, budget: &mut ComputeBudget) -> Result<Option<bool>, Exhausted> {
    // the look for a glob character scans the word: charged before it
    // runs (§8; round 5, finding 5)
    budget.charge(w.len() as u64 + 1)?;
    if !w.has_unquoted_glob() {
        return Ok(None);
    }
    let bytes = w.literal_bytes();
    budget.charge((bytes.len() as u64).saturating_mul(3) + 1)?;
    budget.charge_alloc(bytes.len() * std::mem::size_of::<GlobAtom>())?;
    let (atoms, _) = glob_atoms(bytes, w.provenance());
    // each atom but `Any` takes one byte: a word with more of them than a
    // name has bytes can't match it, so a long word costs no matcher steps
    budget.charge(atoms.len() as u64 + 1)?;
    // one pass: the one-byte atoms, and whether any atom is a pattern
    let (mut fixed, mut pattern) = (0usize, false);
    for a in &atoms {
        fixed += usize::from(*a != GlobAtom::Any);
        pattern |= !matches!(a, GlobAtom::Byte(_));
    }
    if !pattern {
        return Ok(None);
    }
    for name in MAY_MOVE_CWD
        .iter()
        .chain(GLOB_MAY_NAME_TOO)
        .chain(SETS_STATE)
        .chain(&["printf"])
    {
        let name = name.as_bytes();
        budget.charge(1)?;
        if fixed > name.len() {
            continue;
        }
        let steps = (atoms.len() as u64 + 1).saturating_mul(name.len() as u64 + 1);
        budget.charge(steps)?;
        budget.charge_alloc((name.len() + 1) * 2)?;
        let mut prev = vec![false; name.len() + 1];
        let mut next = vec![false; name.len() + 1];
        prev[0] = true;
        for atom in &atoms {
            next.fill(false);
            match *atom {
                GlobAtom::Any => {
                    let mut seen = false;
                    for (n, &p) in next.iter_mut().zip(&prev) {
                        seen |= p;
                        *n = seen;
                    }
                }
                GlobAtom::One => {
                    for (n, &p) in next[1..].iter_mut().zip(&prev) {
                        *n = p;
                    }
                }
                GlobAtom::Byte(c) => {
                    for ((n, &p), &b) in next[1..].iter_mut().zip(&prev).zip(name) {
                        *n = p && b == c;
                    }
                }
            }
            std::mem::swap(&mut prev, &mut next);
        }
        if prev[name.len()] {
            return Ok(Some(true));
        }
    }
    Ok(Some(false))
}

/// The cwd after `unit`, a command `may_change_cwd` found, that is certain
/// to run (the caller checks the separator, P1 and earlier writers). §5 and
/// D-201 as an allowlist (M1-52 round 2): the model follows the unit only
/// when all of these hold, so it knows the `cd` runs in this shell and
/// succeeds; anything else makes the cwd unknown.
/// - The command word is literally `cd` (quotes that cook to `cd` are
///   fine), so the shell runs its builtin: not `/usr/bin/cd`, `CD`, `pushd`,
///   `eval`…
/// - No §4 wrapper was removed, or only `command` itself, spelled `command`,
///   with nothing but `--`: every other wrapper runs a child (`env`,
///   `nice`, `timeout`, `time` in `dash`) or replaces the shell (`exec`).
/// - It is not in a pipeline (a stage may run in a subshell).
/// - Its only redirects are to `/dev/null`, which always opens, and fd
///   duplications. A redirect to anything else may fail, and then the `cd`
///   doesn't run (`cd sub < /missing`); a close may make a later
///   duplication fail (`cd sub >&- 2>&1`).
/// - Its flags are only `-L` and `-P` (and `--`), before exactly one
///   operand (the operand ends the options: round 3, finding 2): a literal
///   word, no glob, not starting with `-` or `+` (`$OLDPWD`, zsh's
///   directory stack: round 3, finding 3), with no `..` component. Logical
///   and physical `cd` read `..` differently, and `..` after a missing,
///   plain or locked component fails in some shells; the model doesn't
///   follow either. A bare `cd` (home) is not followed either.
/// - The operand, as written, is a folder the user can enter
///   (`dir_enterable` on the entry path, so a link whose target holds `..`
///   after a bad component fails as `chdir` does: round 3, finding 1), and
///   it resolves (in the current cwd, which must be known) to one.
fn next_cwd_after_cd(
    unit: &CommandUnit,
    current: &CwdState,
    protected: &ProtectedSet,
    resolver: &dyn PathResolver,
    caps: &mut FsCaps,
    budget: &mut ComputeBudget,
) -> Result<CwdState, Exhausted> {
    if unit.pipeline_id.is_some()
        || unit.argv.first().map(Word::literal_bytes) != Some(b"cd".as_slice())
    {
        return Ok(CwdState::Unknown);
    }
    budget.charge((unit.removed_wrappers.len() + unit.redirects.len()) as u64 + 1)?;
    let builtin_wrappers = match unit.removed_wrappers.as_slice() {
        [] => true,
        [w] => {
            w.kind == WrapperKind::Command
                && w.words.len() <= 2
                && w.words.first().map(Word::literal_bytes) == Some(b"command".as_slice())
                && w.words[1..].iter().all(|x| x.literal_bytes() == b"--")
        }
        _ => false,
    };
    if !builtin_wrappers {
        return Ok(CwdState::Unknown);
    }
    let redirects_certain = unit.redirects.iter().all(|r| match r {
        ModelRedirect::Dup { .. } => true,
        ModelRedirect::Close { .. } => false,
        _ => r
            .target()
            .is_some_and(|t| t.literal_bytes() == b"/dev/null"),
    });
    if !redirects_certain {
        return Ok(CwdState::Unknown);
    }
    // the flags and the one operand
    let mut operand = None;
    let mut options_ended = false;
    for (i, w) in unit.argv.iter().enumerate().skip(1) {
        let b = w.literal_bytes();
        budget.charge(b.len() as u64 + 1)?;
        if !options_ended && b == b"--" {
            options_ended = true;
        } else if !options_ended && b.len() > 1 && b[0] == b'-' {
            if !b[1..].iter().all(|&c| c == b'L' || c == b'P') {
                return Ok(CwdState::Unknown);
            }
        } else {
            // the first operand ends the options: a later `-L`, `-P` or
            // `--` is a second operand, and `cd sub -L` fails (bash: too
            // many arguments; zsh: `cd old new`) (M1-52 round 3, finding 2)
            options_ended = true;
            if operand.replace(i).is_some() {
                return Ok(CwdState::Unknown);
            }
        }
    }
    let Some(idx) = operand else {
        return Ok(CwdState::Unknown);
    };
    let word = &unit.argv[idx];
    let bytes = word.literal_bytes();
    // An operand that starts with `-` or `+` is not followed, after `--`
    // too: `-` is `$OLDPWD`, and `+N` / `-N` pick zsh's directory stack
    // (`cd +0` stays put even when `./+0` exists) (M1-52 round 3, finding 3)
    if word.has_unquoted_glob()
        || matches!(bytes.first(), Some(b'-' | b'+'))
        || bytes.split(|&b| b == b'/').any(|c| c == b"..")
    {
        return Ok(CwdState::Unknown);
    }
    let CwdState::Known(cur, cur_written) = current else {
        return Ok(CwdState::Unknown);
    };
    let Some(written) = word_spelling(word, cur_written, &protected.home, budget)? else {
        return Ok(CwdState::Unknown);
    };
    let resolved = resolve_word_literal(
        word,
        cur,
        &protected.home,
        TargetOrigin::Operand {
            unit: unit.index,
            argv_index: idx,
        },
        AccessMode::Read,
        resolver,
        caps,
        budget,
    )?;
    let TargetResolution::Resolved { canonical, .. } = resolved.resolution else {
        return Ok(CwdState::Unknown);
    };
    // The kernel's `chdir` walks the operand as written, through each link
    // to its target as the link spells it: `link -> sub/nonexistent/..`
    // fails although the resolution collapses `..` onto `sub`. So the entry
    // path itself (not collapsed, links not resolved) must be enterable, and
    // the folder the resolution names too (M1-52 round 3, finding 1).
    let Some(entry) = word_entry_path(word, cur, &protected.home, budget)? else {
        return Ok(CwdState::Unknown);
    };
    if dir_enterable(&entry, resolver, caps, budget)?
        && dir_enterable(&canonical, resolver, caps, budget)?
    {
        Ok(CwdState::Known(canonical, written))
    } else {
        Ok(CwdState::Unknown)
    }
}

/// Whether a `cd` into `dir` (a real path) succeeds: it is an existing
/// directory the user can enter. Otherwise `cd` fails at runtime and later
/// units run in the prior directory, so the caller makes the cwd unknown
/// (fail closed). `stat` of `dir/.` needs search permission on `dir`, as
/// `chdir` does, so a folder that can't be entered fails here too (§5,
/// D-201; M1-52 B3 and round 1, finding 2).
fn dir_enterable(
    dir: &[u8],
    resolver: &dyn PathResolver,
    caps: &mut FsCaps,
    budget: &mut ComputeBudget,
) -> Result<bool, Exhausted> {
    let sep = usize::from(dir.last() != Some(&b'/'));
    budget.charge_alloc(dir.len() + sep + 1)?;
    let mut enter = Vec::with_capacity(dir.len() + sep + 1);
    enter.extend_from_slice(dir);
    if sep == 1 {
        enter.push(b'/');
    }
    enter.push(b'.');
    match resolver.stat(&enter, caps, budget) {
        Ok(md) => Ok(md.file_type == FileType::Dir),
        Err(ResolveError::NotFound | ResolveError::Io(_) | ResolveError::CapReached(_)) => {
            Ok(false)
        }
        Err(ResolveError::Exhausted(e)) => Err(e),
    }
}

/// Lexically normalizes an absolute byte path containing `.` / `..` for
/// best-effort selector probe matching on absent targets.
fn lexical_normalize_selector(base: &[u8], glob: &str, home: &[u8]) -> Vec<u8> {
    let raw = glob.as_bytes();
    let abs = if raw == b"~" {
        home.to_vec()
    } else if let Some(rest) = raw.strip_prefix(b"~/") {
        join_bytes(home, rest)
    } else if raw.starts_with(b"/") {
        raw.to_vec()
    } else {
        join_bytes(base, raw)
    };
    let mut segs: Vec<&[u8]> = Vec::new();
    for seg in abs.split(|&b| b == b'/').filter(|s| !s.is_empty()) {
        if seg == b"." {
            continue;
        }
        if seg == b".." {
            segs.pop();
        } else {
            segs.push(seg);
        }
    }
    if segs.is_empty() {
        return b"/".to_vec();
    }
    let mut out = Vec::with_capacity(abs.len());
    for seg in segs {
        out.push(b'/');
        out.extend_from_slice(seg);
    }
    out
}

/// Best-effort probe check for selector globs (`../.aws/credentia?s`,
/// `~/.azure/msal*`) so absent protected paths still produce their probe hits
/// (§2, §5).
fn check_selector_probes(
    base: &[u8],
    glob: &str,
    protected: &ProtectedSet,
    shared: &SharedSensitive,
    budget: &mut ComputeBudget,
    outcomes: &mut Vec<PartResult>,
) -> Result<(), Exhausted> {
    let est_len = base.len().max(protected.home.len()) + glob.len() + 2;
    // Both copies (the joined and the normalized path) are charged.
    budget.charge((est_len as u64).saturating_mul(2))?;
    budget.charge_alloc(
        est_len.saturating_mul(2) + (est_len / 2 + 1) * std::mem::size_of::<&[u8]>(),
    )?;
    let norm = lexical_normalize_selector(base, glob, &protected.home);
    let folded = fold_path_listed(&norm, protected.folds, budget)?;
    let Ok(pat_str) = std::str::from_utf8(&folded) else {
        return Ok(());
    };
    budget.charge((pat_str.len() as u64).saturating_mul(8).max(8))?;
    budget.charge_alloc(pat_str.len().saturating_mul(16).max(64))?;
    let Ok(g) = globset::GlobBuilder::new(pat_str)
        .literal_separator(true)
        .build()
    else {
        return Ok(());
    };
    let matcher = g.compile_matcher();
    let filter_part = PartId::Filter { unit: None };
    for (probe_bytes, hard_id) in shared.hard_deny_probes(budget)? {
        budget.charge(probe_bytes.len().max(1) as u64)?;
        if let Ok(ps) = std::str::from_utf8(&probe_bytes)
            && matcher.is_match(ps)
        {
            budget.charge_alloc(ps.len())?;
            push_charged(
                outcomes,
                PartResult {
                    part: filter_part.clone(),
                    outcome: PartOutcome::HardDenyHit(Hit {
                        hard_deny_id: Some(hard_id),
                        source: HitSource::BestEffort,
                        matched: HitMatch::ProbeName {
                            probe: ps.to_string(),
                        },
                        part: filter_part.clone(),
                    }),
                },
                budget,
            )?;
            break;
        }
    }
    for (probe_bytes, _family) in shared.store_probes(budget)? {
        budget.charge(probe_bytes.len().max(1) as u64)?;
        if let Ok(ps) = std::str::from_utf8(&probe_bytes)
            && matcher.is_match(ps)
        {
            budget.charge_alloc(ps.len())?;
            push_charged(
                outcomes,
                PartResult {
                    part: filter_part.clone(),
                    outcome: PartOutcome::StoreHit(Hit {
                        hard_deny_id: None,
                        source: HitSource::Model,
                        matched: HitMatch::ProbeName {
                            probe: ps.to_string(),
                        },
                        part: filter_part.clone(),
                    }),
                },
                budget,
            )?;
            break;
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// File-tool and search-tool subject resolution (`resolve_subject_paths`, §5)
// ---------------------------------------------------------------------------

fn is_selector_glob(glob: &str) -> bool {
    glob.starts_with('/') || glob.starts_with('~') || glob.split('/').any(|seg| seg == "..")
}

/// Implementation of `v4::paths::resolve_subject_paths` (contract §5, §8).
#[allow(clippy::too_many_arguments)]
pub(crate) fn resolve_subject_paths_impl(
    paths: &[String],
    glob: Option<&str>,
    recursive: bool,
    access: AccessMode,
    protected: &ProtectedSet,
    resolver: &dyn PathResolver,
    caps: &mut FsCaps,
    budget: &mut ComputeBudget,
) -> Result<ResolvedCallPaths, Exhausted> {
    let mut out = ResolvedCallPaths::default();
    let mut aliases = RootAliases::default();

    // A structural limit decides before any budget is spent (§1: TooLarge is
    // above Exhausted), and its record survives an exhausted budget.
    if paths.len() > limits::MAX_USES {
        if let Err(e) = push_charged(
            &mut out.outcomes,
            PartResult {
                part: PartId::WholeCall,
                outcome: PartOutcome::TooLarge(Cap::Uses),
            },
            budget,
        ) {
            return finish_call_exhausted(out, PartId::WholeCall, e);
        }
        return Ok(out);
    }
    budget.charge((paths.len() + 1) as u64)?;

    let selector_glob = glob.filter(|g| is_selector_glob(g));
    // The filter's `Word` (bytes and provenance) is charged before it is built (§8).
    let non_selector_filter = match glob.filter(|g| !is_selector_glob(g)) {
        Some(g) => {
            budget.charge_alloc(g.len().saturating_mul(2))?;
            Some(SearchFilter {
                dialect: FilterDialect::SearchGlob,
                pattern: Word::derived(g.as_bytes().to_vec()),
                case_insensitive: false,
                argv_index: None,
            })
        }
        None => None,
    };
    let filter_part = PartId::Filter { unit: None };

    // Helper: check a single resolved root immediately (so any earlier hit is
    // already stored in `out.outcomes` if a later root exhausts the budget; §8).
    let mut roots: Vec<Target> = Vec::new();
    let mut roots_written: Vec<Option<Vec<u8>>> = Vec::new();

    // File-tool paths are ALWAYS literal (M1-32 round 4 finding 3; §5; §10 row 11).
    for (path_index, raw) in paths.iter().enumerate() {
        if out.targets.len() >= limits::MAX_PATHS {
            if let Err(e) = push_charged(
                &mut out.outcomes,
                PartResult {
                    part: PartId::WholeCall,
                    outcome: PartOutcome::TooLarge(Cap::Paths),
                },
                budget,
            ) {
                return finish_call_exhausted(out, PartId::WholeCall, e);
            }
            return Ok(out);
        }
        let part = PartId::SubjectPath { path_index };
        let written =
            match lexical_spelling(raw.as_bytes(), &protected.cwd, &protected.home, budget) {
                Ok(w) => w,
                Err(e) => return finish_call_exhausted(out, part, e),
            };
        let target = match resolve_literal_impl(
            raw.as_bytes(),
            &protected.cwd,
            &protected.home,
            TargetOrigin::SubjectPath { path_index },
            access,
            resolver,
            caps,
            budget,
        ) {
            Ok(t) => t,
            Err(e) => return finish_call_exhausted(out, part, e),
        };
        record_multiply_linked(&target, &mut out.multiply_linked_file);

        if selector_glob.is_some() {
            if let Err(e) = push_checked(
                &target,
                protected,
                resolver,
                caps,
                budget,
                &mut aliases,
                &mut out.outcomes,
            ) {
                return finish_call_exhausted(out, part, e);
            }
            if let Err(e) = charge_target_clone(&target, budget)
                .and_then(|()| push_charged(&mut roots, target.clone(), budget))
                .and_then(|()| {
                    budget.charge_alloc(written.as_ref().map_or(0, Vec::len))?;
                    push_charged(&mut roots_written, written.clone(), budget)
                })
            {
                return finish_call_exhausted(out, part, e);
            }
        } else if recursive {
            let filters_slice = non_selector_filter.as_slice();
            match check_recursive_root_impl(
                &target,
                Default::default(),
                filters_slice,
                protected,
                resolver,
                caps,
                budget,
                &mut aliases,
            ) {
                Ok(rec) => {
                    out.multiply_linked_file |= rec.multiply_linked_file;
                    // On exhaustion the hits are kept and the check below records it.
                    let _ = extend_charged(&mut out.outcomes, rec.outcomes, budget);
                    let _ = extend_charged(&mut out.targets, rec.targets, budget);
                    if let Err(e) = push_charged(&mut out.targets, target, budget) {
                        return finish_call_exhausted(out, PartId::WholeCall, e);
                    }
                    if budget.is_exhausted() {
                        ensure_exhausted_recorded(&mut out, part, budget);
                        return Ok(out);
                    }
                    continue;
                }
                Err(e) => return finish_call_exhausted(out, part, e),
            }
        } else {
            if let Err(e) = push_checked(
                &target,
                protected,
                resolver,
                caps,
                budget,
                &mut aliases,
                &mut out.outcomes,
            ) {
                return finish_call_exhausted(out, part, e);
            }
            if let Some(filter) = &non_selector_filter
                && let TargetResolution::Resolved { canonical, .. } = &target.resolution
            {
                let shared = match SharedSensitive::for_protected_budgeted(protected, budget) {
                    Ok(s) => s,
                    Err(e) => return finish_call_exhausted(out, filter_part, e),
                };
                if let Err(e) = budget
                    .charge(canonical.len().max(1) as u64)
                    .and_then(|()| budget.charge_alloc(canonical.len().max(1)))
                {
                    return finish_call_exhausted(out, filter_part, e);
                }
                let folded_root = match fold_path_listed(canonical, protected.folds, budget) {
                    Ok(f) => f,
                    Err(e) => return finish_call_exhausted(out, filter_part, e),
                };
                // Probes see every spelling: written and protected-root
                // alias (D-154; review 7, finding 2).
                let spellings = match other_spellings(
                    target.written.as_deref(),
                    canonical,
                    &folded_root,
                    protected,
                    resolver,
                    caps,
                    budget,
                    &mut aliases,
                ) {
                    Ok(s) => s,
                    Err(e) => return finish_call_exhausted(out, filter_part, e),
                };
                if let Err(e) = check_filter_on_root(
                    canonical,
                    &folded_root,
                    target.written.as_deref(),
                    &spellings,
                    filter,
                    false,
                    &filter_part,
                    protected,
                    &shared,
                    resolver,
                    caps,
                    budget,
                    &mut out.outcomes,
                    &mut out.multiply_linked_file,
                    &mut aliases,
                    &mut out.targets,
                ) {
                    return finish_call_exhausted(out, filter_part, e);
                }
            }
        }
        if let Err(e) = push_charged(&mut out.targets, target, budget) {
            return finish_call_exhausted(out, PartId::WholeCall, e);
        }
    }

    // Implicit cwd root when `paths` is empty and a recursive or glob search runs.
    if paths.is_empty() && (recursive || glob.is_some()) {
        let part = PartId::WholeCall;
        if let Err(e) = budget.charge_alloc(protected.cwd.len()) {
            return finish_call_exhausted(out, part, e);
        }
        let written = Some(protected.cwd.clone());
        let implicit = match resolve_literal_impl(
            &protected.cwd,
            &protected.cwd,
            &protected.home,
            TargetOrigin::ImplicitCwd { unit: None },
            access,
            resolver,
            caps,
            budget,
        ) {
            Ok(t) => t,
            Err(e) => return finish_call_exhausted(out, part, e),
        };
        record_multiply_linked(&implicit, &mut out.multiply_linked_file);

        if selector_glob.is_some() {
            if let Err(e) = push_checked(
                &implicit,
                protected,
                resolver,
                caps,
                budget,
                &mut aliases,
                &mut out.outcomes,
            ) {
                return finish_call_exhausted(out, part, e);
            }
            if let Err(e) = charge_target_clone(&implicit, budget)
                .and_then(|()| push_charged(&mut roots, implicit.clone(), budget))
                .and_then(|()| {
                    budget.charge_alloc(written.as_ref().map_or(0, Vec::len))?;
                    push_charged(&mut roots_written, written.clone(), budget)
                })
            {
                return finish_call_exhausted(out, part, e);
            }
        } else if recursive {
            let filters_slice = non_selector_filter.as_slice();
            match check_recursive_root_impl(
                &implicit,
                Default::default(),
                filters_slice,
                protected,
                resolver,
                caps,
                budget,
                &mut aliases,
            ) {
                Ok(rec) => {
                    out.multiply_linked_file |= rec.multiply_linked_file;
                    // On exhaustion the hits are kept and the check below records it.
                    let _ = extend_charged(&mut out.outcomes, rec.outcomes, budget);
                    let _ = extend_charged(&mut out.targets, rec.targets, budget);
                    if let Err(e) = push_charged(&mut out.targets, implicit, budget) {
                        return finish_call_exhausted(out, PartId::WholeCall, e);
                    }
                    if budget.is_exhausted() {
                        ensure_exhausted_recorded(&mut out, part, budget);
                    }
                    return Ok(out);
                }
                Err(e) => return finish_call_exhausted(out, part, e),
            }
        } else {
            if let Err(e) = push_checked(
                &implicit,
                protected,
                resolver,
                caps,
                budget,
                &mut aliases,
                &mut out.outcomes,
            ) {
                return finish_call_exhausted(out, part, e);
            }
            if let Some(filter) = &non_selector_filter
                && let TargetResolution::Resolved { canonical, .. } = &implicit.resolution
            {
                let shared = match SharedSensitive::for_protected_budgeted(protected, budget) {
                    Ok(s) => s,
                    Err(e) => return finish_call_exhausted(out, filter_part, e),
                };
                if let Err(e) = budget
                    .charge(canonical.len().max(1) as u64)
                    .and_then(|()| budget.charge_alloc(canonical.len().max(1)))
                {
                    return finish_call_exhausted(out, filter_part, e);
                }
                let folded_root = match fold_path_listed(canonical, protected.folds, budget) {
                    Ok(f) => f,
                    Err(e) => return finish_call_exhausted(out, filter_part, e),
                };
                // Probes see every spelling: written and protected-root
                // alias (D-154; review 7, finding 2).
                let spellings = match other_spellings(
                    implicit.written.as_deref(),
                    canonical,
                    &folded_root,
                    protected,
                    resolver,
                    caps,
                    budget,
                    &mut aliases,
                ) {
                    Ok(s) => s,
                    Err(e) => return finish_call_exhausted(out, filter_part, e),
                };
                if let Err(e) = check_filter_on_root(
                    canonical,
                    &folded_root,
                    implicit.written.as_deref(),
                    &spellings,
                    filter,
                    false,
                    &filter_part,
                    protected,
                    &shared,
                    resolver,
                    caps,
                    budget,
                    &mut out.outcomes,
                    &mut out.multiply_linked_file,
                    &mut aliases,
                    &mut out.targets,
                ) {
                    return finish_call_exhausted(out, filter_part, e);
                }
            }
        }
        if let Err(e) = push_charged(&mut out.targets, implicit, budget) {
            return finish_call_exhausted(out, PartId::WholeCall, e);
        }
    }

    // Selector glob (`../...`, `/...`, `~...`): expand like shell glob + D-100 escaping Unread.
    if let Some(g) = selector_glob {
        if let Err(e) = budget.charge_alloc(g.len().saturating_mul(2)) {
            return finish_call_exhausted(out, filter_part, e);
        }
        let mut word = Word::new();
        word.extend_with_provenance(g.as_bytes(), ByteProvenance::Unquoted);
        let shared = match SharedSensitive::for_protected_budgeted(protected, budget) {
            Ok(s) => s,
            Err(e) => return finish_call_exhausted(out, filter_part, e),
        };
        let anchored = g.starts_with('/') || g.starts_with('~');
        // Each base is the root's canonical path with its written spelling
        // (D-147); the list and its copies are charged first (§8).
        let bases_bytes: usize = roots
            .iter()
            .zip(&roots_written)
            .map(|(r, w)| match &r.resolution {
                TargetResolution::Resolved { canonical, .. } => {
                    canonical.len() + w.as_ref().map_or(canonical.len(), Vec::len)
                }
                TargetResolution::Unread(_) => 0,
            })
            .sum::<usize>()
            + 2 * protected.cwd.len()
            + (roots.len() + 1) * std::mem::size_of::<(Vec<u8>, Vec<u8>)>();
        if let Err(e) = budget.charge_alloc(bases_bytes) {
            return finish_call_exhausted(out, filter_part, e);
        }
        let root_bases: Vec<(Vec<u8>, Vec<u8>)> = if anchored {
            vec![(protected.cwd.clone(), protected.cwd.clone())]
        } else {
            roots
                .iter()
                .zip(&roots_written)
                .filter_map(|(r, w)| match &r.resolution {
                    TargetResolution::Resolved { canonical, .. } => Some((
                        canonical.clone(),
                        w.clone().unwrap_or_else(|| canonical.clone()),
                    )),
                    TargetResolution::Unread(_) => None,
                })
                .collect()
        };
        if let Err(e) = budget.charge_alloc(roots.len() * std::mem::size_of::<Vec<u8>>()) {
            return finish_call_exhausted(out, filter_part, e);
        }
        let mut root_folded: Vec<Vec<u8>> = Vec::with_capacity(roots.len());
        for r in &roots {
            if let TargetResolution::Resolved { canonical, .. } = &r.resolution {
                match fold_path_listed(canonical, protected.folds, budget) {
                    Ok(f) => root_folded.push(f),
                    Err(e) => return finish_call_exhausted(out, filter_part, e),
                }
            }
        }

        let mut escaped = root_bases.is_empty() && !anchored;
        for (base, base_written) in &root_bases {
            let (exp, _entries) = match expand_shell_glob_written(
                &word,
                base,
                base_written,
                &protected.home,
                filter_part.clone(),
                access,
                resolver,
                caps,
                budget,
            ) {
                Ok(exp) => exp,
                Err(e) => return finish_call_exhausted(out, filter_part, e),
            };
            for unread in exp.unread {
                if let Err(e) = push_charged(
                    &mut out.outcomes,
                    PartResult {
                        part: filter_part.clone(),
                        outcome: PartOutcome::Unread(unread),
                    },
                    budget,
                ) {
                    return finish_call_exhausted(out, PartId::WholeCall, e);
                }
            }
            for target in exp.exact_matches {
                if out.targets.len() >= limits::MAX_PATHS {
                    if let Err(e) = push_charged(
                        &mut out.outcomes,
                        PartResult {
                            part: PartId::WholeCall,
                            outcome: PartOutcome::TooLarge(Cap::Paths),
                        },
                        budget,
                    ) {
                        return finish_call_exhausted(out, PartId::WholeCall, e);
                    }
                    return Ok(out);
                }
                if let TargetResolution::Resolved { canonical, .. } = &target.resolution {
                    let tf = match fold_path_listed(canonical, protected.folds, budget) {
                        Ok(f) => f,
                        Err(e) => return finish_call_exhausted(out, filter_part, e),
                    };
                    if !root_folded.iter().any(|rf| under_bytes(&tf, rf).is_some()) {
                        escaped = true;
                    }
                }
                record_multiply_linked(&target, &mut out.multiply_linked_file);
                if let Err(e) = push_checked(
                    &target,
                    protected,
                    resolver,
                    caps,
                    budget,
                    &mut aliases,
                    &mut out.outcomes,
                ) {
                    return finish_call_exhausted(out, filter_part, e);
                }
                if let Err(e) = push_charged(&mut out.targets, target, budget) {
                    return finish_call_exhausted(out, PartId::WholeCall, e);
                }
            }
            let mut emitted_variant = false;
            for target in exp.variant_only_matches {
                escaped = true;
                if !emitted_variant {
                    emitted_variant = true;
                    if let Err(e) = budget.charge_alloc(g.len()) {
                        return finish_call_exhausted(out, PartId::WholeCall, e);
                    }
                    if let Err(e) = push_charged(
                        &mut out.outcomes,
                        PartResult {
                            part: filter_part.clone(),
                            outcome: PartOutcome::Unread(UnreadReason::VariantOnlyGlobMatch {
                                pattern: g.as_bytes().to_vec(),
                            }),
                        },
                        budget,
                    ) {
                        return finish_call_exhausted(out, PartId::WholeCall, e);
                    }
                }
                if let Err(e) = push_charged(&mut out.targets, target, budget) {
                    return finish_call_exhausted(out, PartId::WholeCall, e);
                }
            }
            if let Err(e) =
                check_selector_probes(base, g, protected, &shared, budget, &mut out.outcomes)
            {
                return finish_call_exhausted(out, filter_part, e);
            }
            if base_written != base
                && let Err(e) = check_selector_probes(
                    base_written,
                    g,
                    protected,
                    &shared,
                    budget,
                    &mut out.outcomes,
                )
            {
                return finish_call_exhausted(out, filter_part, e);
            }
            // And on the base's protected-root alias (D-154; review 7,
            // finding 2), when it differs from both.
            let alias = match aliases.scan(base, protected, resolver, caps, budget) {
                Ok(s) => s.alias,
                Err(e) => return finish_call_exhausted(out, filter_part, e),
            };
            if let Some(alias) = alias
                && alias != *base
                && alias != *base_written
                && let Err(e) =
                    check_selector_probes(&alias, g, protected, &shared, budget, &mut out.outcomes)
            {
                return finish_call_exhausted(out, filter_part, e);
            }
        }
        // An anchored selector (`~/…`, `/…`) is Unread only when it escapes
        // its roots, as on `dev` (`GlobEscape::leaves`): a match outside a
        // root is `escaped` here, and the best-effort pass reads the
        // selector's variants for an escape no match shows (P5 round 4,
        // review 2 finding 10: `Glob ["~/proj"] ~/proj/**/*.md` is Allow).
        if escaped {
            // D-100: an escaping selector cannot be allowed by Home or
            // scoped/prefix rules; only unscoped Any or FullAccess allows
            // it (unless a HardDeny hit was already recorded above).
            if let Err(e) = push_charged(
                &mut out.outcomes,
                PartResult {
                    part: filter_part.clone(),
                    outcome: PartOutcome::Unread(UnreadReason::UnsupportedFilterForm),
                },
                budget,
            ) {
                return finish_call_exhausted(out, PartId::WholeCall, e);
            }
        }
        // If recursive is also set on the subject, run S8 / hard-link checks on roots.
        if recursive {
            for root in &roots {
                match check_recursive_root_impl(
                    root,
                    Default::default(),
                    &[],
                    protected,
                    resolver,
                    caps,
                    budget,
                    &mut aliases,
                ) {
                    Ok(rec) => {
                        out.multiply_linked_file |= rec.multiply_linked_file;
                        // On exhaustion the hits are kept and the check below records it.
                        let _ = extend_charged(&mut out.outcomes, rec.outcomes, budget);
                        let _ = extend_charged(&mut out.targets, rec.targets, budget);
                        if budget.is_exhausted() {
                            ensure_exhausted_recorded(
                                &mut out,
                                origin_to_part(&root.origin),
                                budget,
                            );
                            return Ok(out);
                        }
                    }
                    Err(e) => return finish_call_exhausted(out, origin_to_part(&root.origin), e),
                }
            }
        }
    }

    Ok(out)
}
