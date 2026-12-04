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

/// §5's possible writer: a unit with a redirect that writes, a tool §6
/// marks as writing or running code, or an unknown tool.
///
/// `harmless_set` is true only in the second reading, the one the `cd`
/// follow check uses (`ExecCtx::cd_subtree_writers`; M1-52 round 6,
/// finding 3): the unit is the shell's own `set` with only options that
/// set nothing (`set -e`, `set -euo pipefail`, `set -- …`;
/// `harmless_set_units`). The builtin writes no file, so only a redirect
/// can make it one there, and `set -e; cd sub` follows the `cd`. For every
/// other purpose (`AfterPossibleWriter`, `PipelineWithPossibleWriter`) it
/// stays an unknown tool, so a possible writer (§5).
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
/// dropped parenthesis, and `set_may_move` reads it as setting nothing.
/// Empty (no unit is) when no unit starts with `set`: that O(1) look at
/// each unit's first word is covered by the caller's per-unit charge, and
/// the rest is charged first (§8). Used only for the `cd` follow check
/// (round 6, finding 3).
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
            && {
                let mut sets = false;
                let read = set_may_move(&u.argv, 0, &mut sets, budget)?;
                matches!(read, CommandAt::Plain { .. }) && !sets
            };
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
    /// The same, read for the `cd` follow check only: a harmless `set` is
    /// no writer there (round 6, finding 3). `subtree_writers` when no unit
    /// is a harmless `set`.
    cd_subtree_writers: &'a [Option<UnitIndex>],
    visited: &'a mut [bool],
    out: &'a mut ResolvedCallPaths,
    stopped_too_large: bool,
    exhausted_err: Option<(PartId, Exhausted)>,
}

/// Executes a sibling sequence of command units with its own lexically-scoped
/// `cwd_state` (so nested-shell `cd` never leaks back into the parent scope,
/// while child units inherit the exact cwd their parent unit had when it ran,
/// and child writers still propagate into `earlier_writer`; §5).
/// `earlier_cd_writer` follows the same rules over `cd_subtree_writers`,
/// and only the `cd` follow check reads it (round 6, finding 3).
fn exec_unit_sequence(
    indices: &[usize],
    initial_cwd: CwdState,
    inherited_pipeline_taint: Option<UnitIndex>,
    earlier_writer: &mut Option<UnitIndex>,
    earlier_cd_writer: &mut Option<UnitIndex>,
    ctx: &mut ExecCtx<'_>,
) {
    let mut cwd_state = initial_cwd;
    let mut active_pipeline: Option<PipelineId> = None;
    let mut active_pipeline_writer: Option<UnitIndex> = None;
    let mut active_pipeline_cd_writer: Option<UnitIndex> = None;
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
            if let Some(pw) = active_pipeline_cd_writer.take() {
                earlier_cd_writer.get_or_insert(pw);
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
            let mut child_earlier_cd_writer = *earlier_cd_writer;
            exec_unit_sequence(
                children,
                child_entry_cwd,
                pipeline_taint,
                &mut child_earlier_writer,
                &mut child_earlier_cd_writer,
                ctx,
            );
            if ctx.stopped_too_large || ctx.exhausted_err.is_some() || ctx.budget.is_exhausted() {
                return;
            }
            if let Some(cw) = child_earlier_cd_writer
                && earlier_cd_writer.is_none()
            {
                if unit.pipeline_id.is_some() {
                    active_pipeline_cd_writer.get_or_insert(cw);
                } else {
                    *earlier_cd_writer = Some(cw);
                }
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
                    && earlier_cd_writer.is_none()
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
        if let Some(w) = ctx.cd_subtree_writers[idx] {
            if unit.pipeline_id.is_some() {
                active_pipeline_cd_writer.get_or_insert(w);
            } else {
                earlier_cd_writer.get_or_insert(w);
            }
        }
    }

    if let Some(pw) = active_pipeline_writer.take() {
        earlier_writer.get_or_insert(pw);
    }
    if let Some(pw) = active_pipeline_cd_writer.take() {
        earlier_cd_writer.get_or_insert(pw);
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
    for pos in 0..units.len() {
        let w = compute_subtree_writer(
            pos,
            units,
            effects,
            &children_by_parent,
            &mut memo,
            &mut visiting,
            &[],
        );
        subtree_writers.push(w);
    }
    // The second reading, for the `cd` follow check only: a harmless `set`
    // is no writer there (round 6, finding 3). Without one it is the same
    // as the first, so it is only computed (and charged) when a unit is.
    let harmless_set = harmless_set_units(units, budget)?;
    let cd_subtree_writers: Option<Vec<Option<UnitIndex>>> = if harmless_set.iter().any(|&h| h) {
        budget.charge(units.len() as u64 + 1)?;
        budget.charge_alloc(
            units
                .len()
                .saturating_mul(std::mem::size_of::<Option<Option<UnitIndex>>>() + 1),
        )?;
        let mut memo: Vec<Option<Option<UnitIndex>>> = vec![None; units.len()];
        let mut visiting: Vec<bool> = vec![false; units.len()];
        Some(
            (0..units.len())
                .map(|pos| {
                    compute_subtree_writer(
                        pos,
                        units,
                        effects,
                        &children_by_parent,
                        &mut memo,
                        &mut visiting,
                        &harmless_set,
                    )
                })
                .collect(),
        )
    } else {
        None
    };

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
    let mut earlier_cd_writer: Option<UnitIndex> = None;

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
        cd_subtree_writers: cd_subtree_writers.as_deref().unwrap_or(&subtree_writers),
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
        &mut earlier_cd_writer,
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
                &mut earlier_cd_writer,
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

/// Command words that may move this shell's cwd themselves, or make a later
/// word other than `cd` move it, within the model (folded, CR-19): the
/// `cd` family and the builtins that run code in this shell (M1-52 round
/// 2), and those that define what a later word runs or run code at a later
/// point (`function`, `alias`, `trap`) (round 3, finding 4). Round 4,
/// finding 3: zsh's `repeat` (`repeat 1 cd sub`) and `emulate` (`emulate
/// zsh -c 'cd sub'`) run a later word in this shell; `setopt` and
/// `unsetopt` may turn on `AUTO_CD` (a bare folder name then moves the cwd)
/// or `NULL_GLOB`; `autoload` and zsh's `functions` can define a function
/// `ls`, and `zmodload` can load a module that does. Round 6, finding 1:
/// only these make the cwd unknown at once. `shopt`, `enable` and
/// `disable` do only in the forms their readers name (`shopt_may_move`,
/// `enable_may_move`); otherwise they, like the other state setters, only
/// keep a later `cd` from being followed (`sets_state`).
const MAY_MOVE_CWD: &[&str] = &[
    "cd",
    "chdir",
    "pushd",
    "popd",
    "eval",
    "source",
    ".",
    "function",
    "alias",
    "trap",
    "repeat",
    "emulate",
    "setopt",
    "unsetopt",
    "autoload",
    "functions",
    "zmodload",
];

/// Command words that are resolved after expansion and run a later word as
/// the command (`command`, `builtin`, `exec`, zsh's `noglob` and
/// `nocorrect`), or whose arguments `command_at` reads (`set`): a glob that
/// may name one of them may move the cwd too (`[c]ommand cd sub`, `[s]et
/// -J`; round 4, finding 3).
const GLOB_MAY_NAME_TOO: &[&str] = &["command", "builtin", "exec", "set", "noglob", "nocorrect"];

/// `set` option letters that set nothing that can redirect a `cd` or move
/// the cwd, in bash and zsh alike (`-e` errexit, `-u` nounset, `-x` xtrace,
/// `-v` verbose); `o` takes the next word as an option name (round 4,
/// finding 3).
const SET_SAFE_LETTERS: &[u8] = b"euxv";

/// `set` option letters that can make a later word other than `cd` move
/// the cwd: zsh's `-J` (`AUTO_CD`) and `-G` (`NULL_GLOB`). Every other
/// letter only sets state (round 6, finding 1).
const SET_MOVING_LETTERS: &[u8] = b"JG";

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

/// How an option name (`set -o`, `shopt`) reads, folded (ASCII lowercase,
/// `_` and `-` dropped).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OptionName {
    /// One of `SET_SAFE_NAMES`: it sets nothing that matters here.
    Safe,
    /// It holds `autocd` or `nullglob` (`AUTO_CD`, `NULL_GLOB`,
    /// `CSH_NULL_GLOB`, `noautocd`…): it may make a later word other than
    /// `cd` move the cwd.
    Moves,
    /// Any other option: it sets state.
    Other,
}

/// Reads an option name in one pass with no allocation (round 5 and 6,
/// finding 5 and 1): the safe-name comparison folds into a fixed buffer, and
/// each moving name is matched by a one-state matcher (neither `autocd` nor
/// `nullglob` has a proper prefix that is also its suffix, so on a mismatch
/// only the pattern's first byte can restart a match). The caller charged
/// the bytes.
fn read_option_name(b: &[u8]) -> OptionName {
    const MOVING: [&[u8]; 2] = [b"autocd", b"nullglob"];
    let mut buf = [0u8; SET_NAME_MAX];
    let mut len = 0usize;
    let mut fits = true;
    let mut states = [0usize; 2];
    for &raw in b {
        if raw == b'_' || raw == b'-' {
            continue;
        }
        let c = raw.to_ascii_lowercase();
        if len < SET_NAME_MAX {
            buf[len] = c;
            len += 1;
        } else {
            fits = false;
        }
        for (state, pat) in states.iter_mut().zip(MOVING) {
            if c == pat[*state] {
                *state += 1;
                if *state == pat.len() {
                    return OptionName::Moves;
                }
            } else {
                *state = usize::from(c == pat[0]);
            }
        }
    }
    if fits && SET_SAFE_NAMES.iter().any(|n| n.as_bytes() == &buf[..len]) {
        OptionName::Safe
    } else {
        OptionName::Other
    }
}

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
/// D-201), so the cwd is unknown after it unless it is a `cd` the model
/// follows. Round 6, finding 1: true only for a form that can move the cwd
/// itself, or make a later word other than `cd` move it, within the model.
/// An unknown cwd drops every later relative hit, so it is no safe default
/// for hard denies. A part outside the model is assumed to move nothing
/// (D-204; contract §1's note), and a state setter that can't move the cwd
/// only sets `sets_state`.
/// - The command word comes after leading `NAME=value` assignments, the
///   words in `BEFORE_COMMAND`, and `time`, `builtin`, `command` or `exec`
///   with their options up to `--`. §4 wrappers were already removed by P1;
///   a `cd` behind one is caught here and then not followed by
///   `next_cwd_after_cd`.
/// - A command word in `MAY_MOVE_CWD`, an element assignment, and the
///   forms of `set`, `shopt`, `enable`, `print`, `printf` and the assigning
///   builtins that `command_at` names: true.
/// - A command word with live expansion, an unquoted `{` or an unquoted
///   glob is outside the model (§3): false, with `sets_state`.
/// - A function definition (an unquoted `{` after the command word, or, in
///   a line where P1 saw parentheses, a later word that opens a body or has
///   live expansion) is outside the model too: false, with `sets_state`. A
///   later word of `MAY_MOVE_CWD` in such a line counts only in a command
///   position P1 marked (next item): `f() cd sub`, `f() { cd sub; }`; an
///   unmarked one (`$(echo cd) sub`) only sets `sets_state`.
/// - A word P1 read right after a parenthesis it dropped
///   (`Word::after_paren`) starts a command position, which is read like
///   the first (`command_at`): `a) FOO=1 cd sub`.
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
        // a function definition (round 3, finding 4) is outside the model
        // (§3: the dropped parentheses), so it is assumed to move nothing
        // (D-204): it keeps a later `cd` from being followed, and leaves the
        // cwd known (round 6, finding 1)
        if b == b"{" && w.is_all_unquoted() {
            *sets_state = true;
        }
        if p1_parens {
            if b != b"$" && has_live_expansion(w) {
                *sets_state = true;
            }
            let folded = fold_command_word(w, folds, budget)?;
            if OPENS_BODY.contains(&folded.as_str()) {
                *sets_state = true;
            }
            // a word of `MAY_MOVE_CWD` here counts only where a dropped
            // parenthesis put it in command position, which P1 marks (the
            // `command_at` above, through `BEFORE_COMMAND`: `f() cd sub`,
            // `f() { cd sub; }`, `f() if cd sub`, `a) cd sub`). An unmarked
            // one is an argument, such as `cd` in `$(echo cd) sub`, whose
            // command word is outside the model (D-204; round 6, finding 1)
            if MAY_MOVE_CWD.contains(&folded.as_str()) {
                *sets_state = true;
            }
        }
    }
    Ok(false)
}

/// Builtins that set shell state in this shell (variables, options,
/// functions, aliases, the command hash table, modules), any of which can
/// redirect a later `cd`: `CDPATH`, zsh's `cdpath`, `options[autocd]`,
/// `functions[cd]`, `aliases[cd]`, bash's `BASH_ALIASES[cd]` (round 4).
/// Folded (CR-19). The names a command-word glob is matched against
/// (`read_glob`) include them. Round 6, finding 1: how each is read is in
/// `command_at`; most only set `sets_state`.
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
    "shopt",
    "enable",
    "disable",
];

/// The builtins of `SETS_STATE` that assign to the names they are given
/// (`export X=1`, `read X`, `getopts ab X`, `let X=1`): `assigns_may_move`
/// reads their names (round 6, finding 1).
const ASSIGNS: &[&str] = &[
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
];

/// The builtins of `ASSIGNS` whose `-f` flag reaches functions (`typeset
/// -fu ls` autoloads a function `ls`): with it they may move the cwd.
const ASSIGNS_FUNCTIONS: &[&str] = &["declare", "typeset", "local"];

/// The names of the special hashes whose elements define what a later word
/// runs or which options are on (zsh's `options`, `functions`, `aliases`,
/// `galiases`, `saliases`; bash's `BASH_ALIASES`). Assigning one, or an
/// element of any array or hash, may move the cwd (round 6, finding 1).
const SPECIAL_HASHES: &[&str] = &[
    "options",
    "functions",
    "aliases",
    "galiases",
    "saliases",
    "BASH_ALIASES",
];

/// `MAY_MOVE_CWD` words that change no state but the cwd and the directory
/// stack, which the model tracks itself (§5): a followed `cd` keeps a later
/// `cd` followable (`cd sub && cd deep`).
const MOVES_CWD_ONLY: &[&str] = &["cd", "chdir", "pushd", "popd"];

/// What a command position of a unit runs, for `may_change_cwd`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CommandAt {
    /// It may move this shell's cwd within the model (see `command_at`).
    MayMove,
    /// A command that can't, at argv index `at`. `read_to` is the last
    /// index read (`at`, or past the arguments a reader looked at).
    Plain { at: usize, read_to: usize },
    /// Only assignments and prefixes up to the end of the unit.
    NoCommand,
}

/// Reads the command position that starts at `argv[start]`: skips leading
/// `NAME=value` assignments, the words in `BEFORE_COMMAND`, and `time`,
/// `builtin`, `command` or `exec` with their `-…` options up to `--`, then
/// classifies the command word (see `may_change_cwd`). Every word read is
/// charged first (§8).
///
/// Two answers, kept apart (round 6, finding 1):
/// - `sets_state`: this position may set shell state that can redirect a
///   later `cd` (round 4, after §3's rule for `HOME`), so no later `cd` is
///   followed; the cwd stays known. Every state setter sets it: an
///   assignment (prefix or standalone, to any name), the builtins of
///   `SETS_STATE`, `MAY_MOVE_CWD` (but `cd`, `chdir`, `pushd` and `popd`,
///   which change only what the model tracks), `set` with an option that
///   isn't harmless, `printf -v` and `print -v`. A part outside the model
///   (a command word with live expansion, an unquoted `{` or an unquoted
///   glob; an option of `command` with live expansion) sets it too, which
///   changes nothing, as P1's Unread part already stops every `cd`.
/// - `MayMove`: this position may move the cwd itself, or make a later
///   word other than `cd` move it, within the model, so the cwd is unknown
///   from the next unit on. Only these: an element assignment (zsh's
///   `options[autocd]=on`, `functions[ls]='cd sub'`); a word of
///   `MAY_MOVE_CWD`; `set` with `-J`, `-G` or an `autocd`/`nullglob` name
///   (`set_may_move`); `shopt -s` of one (`shopt_may_move`); `enable -f`
///   (`enable_may_move`); and `print -v`, `printf -v` or an assigning
///   builtin whose name has a `[`, a glob or an expansion, or is a special
///   hash (`assigns_may_move`, `print_may_move`). A part outside the model
///   is assumed to move nothing (D-204), so it never makes the cwd unknown
///   on its own account.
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
        // a command word with live expansion, brace expansion or a glob
        // pattern (not a lone `[` such as the `test` builtin) is outside
        // the model (§3), so it is assumed to move nothing (D-204; round 6)
        let reserved_brace = w.literal_bytes() == b"{";
        if has_live_expansion(w) || (!reserved_brace && has_unquoted_brace(w)) {
            *sets_state = true;
            return Ok(CommandAt::Plain { at: i, read_to: i });
        }
        if read_glob(w, budget)?.is_some() {
            *sets_state = true;
            return Ok(CommandAt::Plain { at: i, read_to: i });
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
                    // an option with live expansion or a brace is outside
                    // the model: assumed to move nothing (D-204; round 6)
                    if has_live_expansion(opt) || has_unquoted_brace(opt) {
                        *sets_state = true;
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
        let name = folded.as_str();
        if MAY_MOVE_CWD.contains(&name) {
            if !MOVES_CWD_ONLY.contains(&name) {
                *sets_state = true;
            }
            return Ok(CommandAt::MayMove);
        }
        let read = match name {
            "set" => set_may_move(argv, i, sets_state, budget)?,
            "shopt" => shopt_may_move(argv, i, sets_state, budget)?,
            "enable" | "disable" => enable_may_move(argv, i, name == "enable", sets_state, budget)?,
            "print" | "printf" => print_may_move(argv, i, name == "print", sets_state, budget)?,
            _ if ASSIGNS.contains(&name) => assigns_may_move(
                argv,
                i,
                ASSIGNS_FUNCTIONS.contains(&name),
                sets_state,
                budget,
            )?,
            _ if SETS_STATE.contains(&name) => {
                // `unset`, `unalias`, `unfunction`, `hash`, `unhash`: they
                // remove or reset, which can redirect a later `cd` but
                // can't make another word move the cwd
                *sets_state = true;
                CommandAt::Plain { at: i, read_to: i }
            }
            _ => CommandAt::Plain { at: i, read_to: i },
        };
        if read == CommandAt::MayMove {
            *sets_state = true;
        }
        return Ok(read);
    }
}

/// Whether an assigned name (the bytes and provenance of a word up to its
/// first `=`, or the whole word) may make a later word other than `cd` move
/// the cwd (round 6, finding 1): it has a `[` (an element of an array or
/// hash: `functions[ls]`, `options[autocd]`), an unquoted glob character
/// (it may expand to such a name), or live expansion, or it is one of
/// `SPECIAL_HASHES`. The caller charged four passes over the bytes.
fn assigned_name_may_move(bytes: &[u8], prov: &[ByteProvenance]) -> bool {
    let end = bytes.iter().position(|&c| c == b'=').unwrap_or(bytes.len());
    let (name, prov) = (&bytes[..end], &prov[..end.min(prov.len())]);
    name.iter().zip(prov).any(|(&c, &p)| {
        c == b'['
            || (p == ByteProvenance::Unquoted && matches!(c, b'*' | b'?'))
            || (matches!(c, b'$' | b'`')
                && matches!(p, ByteProvenance::Unquoted | ByteProvenance::DoubleQuoted))
    }) || SPECIAL_HASHES.iter().any(|h| h.as_bytes() == name)
}

/// Reads the arguments of an assigning builtin of `ASSIGNS` at `argv[at]`
/// (round 6, finding 1). It always sets `sets_state`. "May move" when a
/// name it may assign may make another word move the cwd
/// (`assigned_name_may_move`: `read 'functions[ls]'`, `export
/// 'options[autocd]=on'`), when an option word has an unquoted glob (its
/// matches may hold such a name), or, for `declare`, `typeset` and
/// `local`, when an option holds `f` (`typeset -fu ls`). Every word that
/// isn't an option counts as a name, option arguments included (`read -p
/// prompt`), which only over-reads. An option with live expansion is
/// outside the model and assumed to change nothing (D-204). Stops before a
/// word P1 marked as coming right after a parenthesis. Each word is charged
/// before it is read (§8).
fn assigns_may_move(
    argv: &[Word],
    at: usize,
    function_flags: bool,
    sets_state: &mut bool,
    budget: &mut ComputeBudget,
) -> Result<CommandAt, Exhausted> {
    *sets_state = true;
    let mut read_to = at;
    let mut options_done = false;
    for (k, a) in argv.iter().enumerate().skip(at + 1) {
        if a.after_paren() {
            break;
        }
        // up to five passes: glob, the option's letters, and the name's
        // `=`, characters and comparison
        budget.charge((a.len() as u64).saturating_mul(5) + 1)?;
        read_to = k;
        let b = a.literal_bytes();
        if !options_done && b.len() > 1 && matches!(b[0], b'-' | b'+') {
            if b == b"--" {
                options_done = true;
                continue;
            }
            if a.has_unquoted_glob() || (function_flags && b[1..].contains(&b'f')) {
                return Ok(CommandAt::MayMove);
            }
            continue;
        }
        if assigned_name_may_move(b, a.provenance()) {
            return Ok(CommandAt::MayMove);
        }
    }
    Ok(CommandAt::Plain { at, read_to })
}

/// Reads `print` (zsh) or `printf` at `argv[at]` (round 5, finding 2; round
/// 6, finding 1). `printf -v NAME …` and zsh's `print -v NAME …` (also in a
/// cluster, `print -rv NAME`, or attached, `-vNAME`) assign NAME: that sets
/// `sets_state`, and "may move" when NAME may make another word move the
/// cwd (`assigned_name_may_move`). An option word with an unquoted glob
/// may expand to `-v` and its name both (`printf ?v …`, `print * on`): "may
/// move". One with live expansion is outside the model and assumed to
/// assign nothing (D-204); it sets `sets_state` only. `print` without `-v`
/// sets nothing. Options end at `--`, `-` or the first word that isn't one
/// (`printf` reads only its first word). Stops before a word P1 marked as
/// coming right after a parenthesis; each word is charged before it is read
/// (§8).
fn print_may_move(
    argv: &[Word],
    at: usize,
    is_print: bool,
    sets_state: &mut bool,
    budget: &mut ComputeBudget,
) -> Result<CommandAt, Exhausted> {
    let mut read_to = at;
    let mut k = at + 1;
    while let Some(a) = argv.get(k) {
        if a.after_paren() {
            break;
        }
        // three passes: glob, expansion, the letters
        budget.charge((a.len() as u64).saturating_mul(3) + 1)?;
        read_to = k;
        if a.has_unquoted_glob() {
            return Ok(CommandAt::MayMove);
        }
        if has_live_expansion(a) {
            *sets_state = true;
            break;
        }
        let b = a.literal_bytes();
        if b.len() < 2 || b[0] != b'-' || b == b"--" {
            break;
        }
        let v = if is_print {
            b[1..].iter().position(|&c| c == b'v').map(|p| p + 1)
        } else {
            (b[1] == b'v').then_some(1)
        };
        let Some(v) = v else {
            if !is_print {
                // another `printf` option: an error, but set state anyway
                *sets_state = true;
                break;
            }
            k += 1;
            continue;
        };
        *sets_state = true;
        // the name: the rest of this word, or the next word
        let named = if v + 1 < b.len() {
            assigned_name_may_move(&b[v + 1..], &a.provenance()[v + 1..])
        } else if let Some(n) = argv.get(k + 1).filter(|n| !n.after_paren()) {
            budget.charge((n.len() as u64).saturating_mul(4) + 1)?;
            read_to = k + 1;
            assigned_name_may_move(n.literal_bytes(), n.provenance())
        } else {
            false
        };
        return Ok(if named {
            CommandAt::MayMove
        } else {
            CommandAt::Plain { at, read_to }
        });
    }
    Ok(CommandAt::Plain { at, read_to })
}

/// Reads bash's `shopt` at `argv[at]` (round 6, finding 1). It sets
/// `sets_state` (`shopt -s cdable_vars` redirects a later `cd`). "May move"
/// when it turns on (`-s`) an option whose name holds `autocd` or
/// `nullglob` (`read_option_name`), and when an argument is dynamic, a glob,
/// or an option letter other than `s`, `u`, `p`, `q` and `o`, whose effect
/// the reading doesn't know. Stops before a word P1 marked as coming right
/// after a parenthesis; each word is charged before it is read (§8).
fn shopt_may_move(
    argv: &[Word],
    at: usize,
    sets_state: &mut bool,
    budget: &mut ComputeBudget,
) -> Result<CommandAt, Exhausted> {
    *sets_state = true;
    let mut read_to = at;
    let mut turns_on = false;
    let mut moving_name = false;
    for (k, a) in argv.iter().enumerate().skip(at + 1) {
        if a.after_paren() {
            break;
        }
        // four passes: expansion, brace, glob, the letters or the name
        budget.charge((a.len() as u64).saturating_mul(4) + 1)?;
        read_to = k;
        if has_live_expansion(a) || has_unquoted_brace(a) || a.has_unquoted_glob() {
            return Ok(CommandAt::MayMove);
        }
        let b = a.literal_bytes();
        if b.len() > 1 && b[0] == b'-' {
            for &c in &b[1..] {
                match c {
                    b's' => turns_on = true,
                    b'u' | b'p' | b'q' | b'o' => {}
                    _ => return Ok(CommandAt::MayMove),
                }
            }
        } else if read_option_name(b) == OptionName::Moves {
            moving_name = true;
        }
    }
    Ok(if turns_on && moving_name {
        CommandAt::MayMove
    } else {
        CommandAt::Plain { at, read_to }
    })
}

/// Reads `enable` or `disable` at `argv[at]` (round 6, finding 1). Both set
/// `sets_state`: `enable -n cd` and zsh's `disable cd` leave a `cd` that
/// doesn't move this shell, so a later `cd` isn't followed. "May move" for
/// `enable` with an option holding `f` (bash loads a builtin from a shared
/// object; zsh re-enables functions) or with an unquoted glob in an option
/// word. Options end at the first word that isn't one. Stops before a word
/// P1 marked as coming right after a parenthesis; each word is charged
/// before it is read (§8).
fn enable_may_move(
    argv: &[Word],
    at: usize,
    is_enable: bool,
    sets_state: &mut bool,
    budget: &mut ComputeBudget,
) -> Result<CommandAt, Exhausted> {
    *sets_state = true;
    let mut read_to = at;
    for (k, a) in argv.iter().enumerate().skip(at + 1) {
        if a.after_paren() {
            break;
        }
        // two passes: glob, the letters
        budget.charge((a.len() as u64).saturating_mul(2) + 1)?;
        read_to = k;
        let b = a.literal_bytes();
        if is_enable && a.has_unquoted_glob() {
            return Ok(CommandAt::MayMove);
        }
        if b.len() < 2 || b[0] != b'-' || b == b"--" {
            break;
        }
        if is_enable && b[1..].contains(&b'f') {
            return Ok(CommandAt::MayMove);
        }
    }
    Ok(CommandAt::Plain { at, read_to })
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

/// Reads the arguments of `set` at `argv[at]` (round 4, finding 3; round 6,
/// finding 1). Two answers:
/// - "May move" when an option may make a later word other than `cd` move
///   the cwd: zsh's `-J` (`AUTO_CD`: a bare folder name then moves the cwd)
///   or `-G` (`NULL_GLOB`), or a `-o` name holding `autocd` or `nullglob`
///   (`read_option_name`). An option word, or a `-o` name, with live
///   expansion, an unquoted `{` or an unquoted glob may become any of
///   them: "may move" too.
/// - Otherwise `sets_state` when any option isn't harmless: a letter
///   outside `SET_SAFE_LETTERS`, a `-o` name outside `SET_SAFE_NAMES`, or a
///   lone `-` or `+`. `set -e`, `set -euo pipefail` and `set +x` set
///   nothing.
///
/// Options end at `--`, at a lone `-` or `+`, and at the first positional
/// parameter (`set foo -J` sets `$1` and `$2`, no option); positional
/// parameters are harmless. The reading stops before a word P1 marked as
/// coming right after a parenthesis, which `may_change_cwd` reads as a
/// command position. Every word is charged before it is read (§8).
fn set_may_move(
    argv: &[Word],
    at: usize,
    sets_state: &mut bool,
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
        let b = a.literal_bytes();
        let dynamic = has_live_expansion(a) || has_unquoted_brace(a) || a.has_unquoted_glob();
        if names_due > 0 {
            names_due -= 1;
            if dynamic {
                *sets_state = true;
                return Ok(CommandAt::MayMove);
            }
            match read_option_name(b) {
                OptionName::Safe => {}
                OptionName::Moves => {
                    *sets_state = true;
                    return Ok(CommandAt::MayMove);
                }
                OptionName::Other => *sets_state = true,
            }
            continue;
        }
        match b.first() {
            Some(b'-' | b'+') if dynamic => {
                *sets_state = true;
                return Ok(CommandAt::MayMove);
            }
            Some(b'-') if b == b"--" => break,
            Some(b'-' | b'+') if b.len() == 1 => {
                *sets_state = true;
                break;
            }
            Some(b'-' | b'+') => {
                for &c in &b[1..] {
                    if c == b'o' {
                        names_due += 1;
                    } else if SET_MOVING_LETTERS.contains(&c) {
                        *sets_state = true;
                        return Ok(CommandAt::MayMove);
                    } else if !SET_SAFE_LETTERS.contains(&c) {
                        *sets_state = true;
                    }
                }
            }
            // a positional parameter ends the options; one with live
            // expansion may become an option: "may move"
            _ if dynamic => {
                *sets_state = true;
                return Ok(CommandAt::MayMove);
            }
            _ => break,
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
    // the two scans below (glob, `..` components), charged before they
    // run; the loop above charged one (§8; round 6, finding 4)
    budget.charge((bytes.len() as u64).saturating_mul(2) + 1)?;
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
    // the copy below, compute and allocation, charged first (§8; round 6,
    // finding 4)
    budget.charge((dir.len() + sep + 1) as u64)?;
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
