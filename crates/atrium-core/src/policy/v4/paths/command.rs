//! Command-line target resolution (`resolve_command_targets`) and file-tool /
//! search-tool subject path resolution (`resolve_subject_paths`) (contract §5, §8).

use std::collections::HashMap;

use crate::policy::limits;
use crate::policy::model::{
    AccessMode, ByteProvenance, Cap, CodeExecution, CommandUnit, ComputeBudget,
    DerivedDestinations, Exhausted, FileType, FilterDialect, FsCaps, Hit, HitMatch, HitSource,
    ModelRedirect, OperandRole, PartId, PartOutcome, PartResult, PipelineId, ProtectedSet,
    ResolveError, ResolvedCallPaths, SearchFilter, Separator, Target, TargetOrigin,
    TargetResolution, ToolEffects, UnitIndex, UnreadReason, ValueRole, Word, WrapperKind,
};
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

fn unit_is_possible_writer(unit: &CommandUnit, eff: Option<&ToolEffects>) -> bool {
    if unit
        .redirects
        .iter()
        .any(ModelRedirect::writes_outside_dev_null)
    {
        return true;
    }
    match eff {
        None => true,
        Some(e) => e.writes || e.tool_name.is_none() || !matches!(e.code, CodeExecution::None),
    }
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
) -> Option<UnitIndex> {
    if let Some(cached) = memo[pos] {
        return cached;
    }
    if visiting[pos] {
        return None;
    }
    visiting[pos] = true;
    let unit = &units[pos];
    let mut writer = if unit_is_possible_writer(unit, effects.get(pos)) {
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
    /// Units P1 left Unread (subshell, background, redirect outside the
    /// model): a `cd` among them may not move this shell (round 1, finding 6).
    p1_unread: &'a std::collections::HashSet<UnitIndex>,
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

        // Update `cd` state for subsequent sibling units in THIS scope only (§5).
        // §5, D-201 (M1-52 B3): a `cd` moves resolution only when the model
        // knows it runs and succeeds. After `&&` it runs only if the unit
        // before succeeded, which the model knows only for a `cd` it
        // followed (`cd a && cd b`); after `||` it may run or not (`pwd ||
        // cd sub`), or certainly doesn't (after a followed `cd`), which the
        // model also reads as unknown (fail closed). Pipelines are handled
        // in `next_cwd_after_cd`; a background `&` is outside the model (§3).
        let is_cd = eff.is_some_and(|e| e.tool_name == Some("cd"));
        let cd_may_not_run = match unit.separator_before {
            Separator::And => !prev_cd_succeeded,
            Separator::Or => true,
            Separator::Start | Separator::Semi | Separator::Newline | Separator::Pipe => false,
        };
        prev_cd_succeeded = false;
        if let Some(e) = eff
            && is_cd
        {
            // a `cd` P1 left Unread may run in a subshell (`(cd sub)`), in
            // the background (`cd sub &`) or not at all (round 1, finding 6)
            cwd_state = if earlier_writer.is_some()
                || cd_may_not_run
                || ctx.p1_unread.contains(&unit.index)
            {
                CwdState::Unknown
            } else {
                match next_cwd_after_cd(
                    unit,
                    e,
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
            };
            prev_cd_succeeded = matches!(cwd_state, CwdState::Known(..));
        }

        // `eval`, `source` and `.` run their code in this shell, so they may
        // run a `cd` the model can't see: the cwd of the later units in this
        // scope is unknown (§5, "any other `cd`"; P5 review 1, finding 4,
        // changed in P5 under D-176 item 4). Every other code runner, nested
        // shells included, runs in a child process and can't move this
        // shell's cwd.
        if let Some(e) = eff
            && matches!(e.tool_name, Some("eval" | "source" | "."))
        {
            cwd_state = CwdState::Unknown;
        }
        // `pushd`, `popd` (and zsh's `chdir`) move this shell's cwd in ways
        // the model doesn't follow: any other `cd` (§5; round 1, finding 6).
        if let Some(w0) = unit.argv.first() {
            let w0 = w0.literal_bytes();
            if let Err(err) = ctx.budget.charge(w0.len().min(8) as u64 + 1) {
                ctx.exhausted_err = Some((PartId::Unit(unit.index), err));
                return;
            }
            if w0.eq_ignore_ascii_case(b"pushd")
                || w0.eq_ignore_ascii_case(b"popd")
                || w0.eq_ignore_ascii_case(b"chdir")
            {
                cwd_state = CwdState::Unknown;
            }
        }
        // `builtin` runs the builtin it names in this shell too (`builtin
        // eval …`, `builtin cd …`), and it isn't a §4 wrapper, so the model
        // never sees that command (P5 review 2, finding 16). `command` and
        // `exec` are §4 wrappers and already unwrapped above; `nohup` and
        // the other external wrappers run a child, which can't move this
        // shell.
        if unit.argv.len() >= 2 {
            // the two words compared below, charged first (§8); an exhausted
            // charge is recorded like every other one here (P5 round 4:
            // ignoring it lost the Exhausted part at the run's last charge)
            if let Err(err) = ctx.budget.charge(16) {
                ctx.exhausted_err = Some((PartId::Unit(unit.index), err));
                return;
            }
            let w0 = unit.argv[0].literal_bytes();
            let w1 = unit.argv[1].literal_bytes();
            if w0.eq_ignore_ascii_case(b"builtin")
                && matches!(w1, b"eval" | b"source" | b"." | b"cd" | b"pushd" | b"popd")
            {
                cwd_state = CwdState::Unknown;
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
    p1_unread: &[UnitIndex],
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

    // P1's Unread units, for the `cd` check (round 1, finding 6), charged
    // before the set is built (§8)
    if let Err(e) = budget
        .charge(p1_unread.len() as u64 + 1)
        .and_then(|()| budget.charge_alloc(p1_unread.len() * 16 + 64))
    {
        return finish_call_exhausted(out, PartId::WholeCall, e);
    }
    let p1_unread: std::collections::HashSet<UnitIndex> = p1_unread.iter().copied().collect();

    let mut aliases = RootAliases::default();
    let mut ctx = ExecCtx {
        units,
        effects,
        p1_unread: &p1_unread,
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

fn next_cwd_after_cd(
    unit: &CommandUnit,
    eff: &ToolEffects,
    current: &CwdState,
    protected: &ProtectedSet,
    resolver: &dyn PathResolver,
    caps: &mut FsCaps,
    budget: &mut ComputeBudget,
) -> Result<CwdState, Exhausted> {
    // `cd` inside a pipeline differs across shells (subshell vs zsh last-stage).
    if unit.pipeline_id.is_some() || !eff.unread.is_empty() {
        return Ok(CwdState::Unknown);
    }
    // §5, D-201 (M1-52 round 1, finding 1): only the shell's own `cd`
    // builtin moves its cwd. A command word spelled otherwise (`/usr/bin/cd`,
    // `CD`) runs an external program, and so does a `cd` behind an external
    // wrapper (`env`, `nice`, `timeout`, `time` in `dash`); `exec cd` replaces
    // the shell. Only `command [--] cd` still runs the builtin.
    if unit.argv.first().map(Word::literal_bytes) != Some(b"cd".as_slice())
        || unit
            .removed_wrappers
            .iter()
            .any(|w| w.kind != WrapperKind::Command)
    {
        return Ok(CwdState::Unknown);
    }
    // §5, D-201 (round 1, finding 2): the shell opens a `cd`'s redirects
    // before running it, and if one fails (`cd sub < /missing`) the `cd`
    // doesn't run. Only fd duplications and closes, and `/dev/null`, which
    // always opens, leave the model sure the `cd` ran.
    budget.charge(unit.redirects.len() as u64 + 1)?;
    if unit.redirects.iter().any(|r| {
        r.target()
            .is_some_and(|t| t.literal_bytes() != b"/dev/null")
    }) {
        return Ok(CwdState::Unknown);
    }
    let CwdState::Known(cur, cur_written) = current else {
        return Ok(CwdState::Unknown);
    };
    match eff.cd_target_operand {
        Some(idx) => {
            let Some(word) = unit.argv.get(idx) else {
                return Ok(CwdState::Unknown);
            };
            if word.has_unquoted_glob() || word.literal_bytes() == b"-" {
                return Ok(CwdState::Unknown);
            }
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
            match resolved.resolution {
                TargetResolution::Resolved { canonical, .. } => {
                    // §5, D-201 (round 1, finding 3): a logical `cd` (the
                    // default, `-L`) removes `..` against the written path
                    // (`$PWD`), not the real one, so `cd dir/link/..` enters
                    // `dir` where the physical reading enters the link
                    // target's parent. The model follows it only when both
                    // readings name the same folder; it doesn't track a
                    // logical `$PWD` of its own.
                    let physical = cd_is_physical(unit, idx, budget)?;
                    if !physical && has_dot_dot(word.literal_bytes(), budget)? {
                        let logical = resolve_literal_impl(
                            &written,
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
                        let same = matches!(
                            &logical.resolution,
                            TargetResolution::Resolved { canonical: c, .. } if *c == canonical
                        );
                        if !same {
                            return Ok(CwdState::Unknown);
                        }
                    }
                    if dir_enterable(&canonical, resolver, caps, budget)? {
                        // a physical `cd` sets `$PWD` to the real path
                        let written = if physical {
                            budget.charge_alloc(canonical.len())?;
                            canonical.clone()
                        } else {
                            written
                        };
                        Ok(CwdState::Known(canonical, written))
                    } else {
                        Ok(CwdState::Unknown)
                    }
                }
                TargetResolution::Unread(_) => Ok(CwdState::Unknown),
            }
        }
        None => {
            // Bare `cd` (or `cd -L` / `cd -P` / `cd --` with no positional operand)
            // moves to `home`, if home can be entered (round 1, finding 2).
            let only_flags = unit.argv.len() == 1
                || (eff.roles.len() == unit.argv.len()
                    && eff.roles[1..].iter().all(|r| *r == OperandRole::Flag));
            if only_flags && dir_enterable(&protected.home, resolver, caps, budget)? {
                budget.charge_alloc(2 * protected.home.len())?;
                Ok(CwdState::Known(
                    protected.home.clone(),
                    protected.home.clone(),
                ))
            } else {
                Ok(CwdState::Unknown)
            }
        }
    }
}

/// Whether the `cd` in `unit`, whose target is argv word `target`, is
/// physical: the last of its `-L` / `-P` flags is `-P` (`-LP` counts its
/// letters in order). Without one it is logical, the shells' default.
fn cd_is_physical(
    unit: &CommandUnit,
    target: usize,
    budget: &mut ComputeBudget,
) -> Result<bool, Exhausted> {
    let mut physical = false;
    for w in unit.argv.get(1..target).unwrap_or(&[]) {
        let b = w.literal_bytes();
        budget.charge(b.len().max(1) as u64)?;
        if b == b"--" {
            break;
        }
        if let Some(flags) = b.strip_prefix(b"-") {
            for &c in flags {
                match c {
                    b'P' => physical = true,
                    b'L' => physical = false,
                    _ => {}
                }
            }
        }
    }
    Ok(physical)
}

/// Whether `path` has a `..` component.
fn has_dot_dot(path: &[u8], budget: &mut ComputeBudget) -> Result<bool, Exhausted> {
    budget.charge(path.len().max(1) as u64)?;
    Ok(path.split(|&b| b == b'/').any(|c| c == b".."))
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
