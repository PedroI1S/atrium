//! Rev 4 decision procedure and end-to-end call evaluation (owned by P5;
//! contract §1, §2, §8, §9).

mod dev;
mod dir_scan;
#[cfg(test)]
mod tests;
mod workspace;

use std::collections::{HashMap, HashSet};

use atrium_protocol::agent::{ToolKind, UnreadNotice};
use atrium_protocol::policy::{HARD_DENY_DEFAULTS, Preset, Rule, ToolSubject};
use serde_json::Value;

use crate::policy::limits;
use crate::policy::model::{
    AccessMode, BestEffortRecord, CallEvaluation, CallOutcome, Cap, CodeExecution, CommandUnit,
    ComputeBudget, DerivedDestinations, ExhaustReason, Exhausted, FoldRules, FsCap, FsCaps, Hit,
    HitSource, LinkPolicy, ModelRedirect, OperandRole, PartId, PartOutcome, PartResult,
    ProtectedSet, ResolvedCallPaths, RuleCoverage, RuleEvalContext, Target, TargetOrigin,
    TargetResolution, ToolEffects, UnitIndex, UnreadReason,
};
use crate::policy::tools::{self, ToolRowKind};
use crate::policy::v4::lex::lex_best_effort;
use crate::policy::v4::paths::sensitive::{
    ASK_FILES, ASK_NAME_PREFIXES, ASK_TREES, BROWSER_ROOTS, CRED_FILES, CRED_TREES, RootAliases,
    SharedSensitive, fold_path_listed, push_charged, push_target_records, under_bytes,
};
use crate::policy::v4::paths::{
    PathResolver, resolve_command_targets_with_unread, resolve_literal, resolve_subject_paths,
    resolve_word_target, units_change_dir,
};
use crate::policy::v4::rules::{
    AllowRules, evaluate_rules, evaluate_rules_covering, remember_matcher,
};
use crate::policy::v4::tools::{check_git_selection_into, classify_unit, unknown_runner_options};
use crate::policy::v4::units::{UnitReasonSink, build_units_with_hook};
use crate::{PolicyInput, PolicyVerdict};
use workspace::{ClearParts, clear_parts, clear_path_parts};

/// Runs the §2 best-effort pass over raw text, tolerant-lexer units (including
/// derived `-c` script units), and hard-deny glob/search-filter probes: `dev`'s
/// own matching, restored in `evaluate/dev/` (D-178).
///
/// **Owned by:** P5 · **Contract:** §2, §8.
pub(crate) fn run_best_effort(
    record: &BestEffortRecord,
    protected: &ProtectedSet,
    budget: &mut ComputeBudget,
) -> Result<Vec<PartResult>, Exhausted> {
    let mut out = Vec::new();
    match dev::check_command(
        &record.raw_texts,
        &record.units,
        &protected.cwd,
        ToolKind::Execute,
        protected,
        &dev::Hooks::default(),
        budget,
        &mut out,
    ) {
        Ok(()) => Ok(out),
        Err(e) => {
            // §8: a hit found before the budget ran out still stands, and
            // exhaustion never creates a hit.
            if out.is_empty() {
                Err(e)
            } else {
                out.push(PartResult {
                    part: PartId::WholeCall,
                    outcome: PartOutcome::Exhausted(e.reason),
                });
                Ok(out)
            }
        }
    }
}

/// Pure §1 decision procedure combining every part's outcome in `outcome` with
/// `rule_coverage`, `preset`, and Home read-only eligibility:
/// 1. `TooLarge` → `Deny` ("too large to check");
/// 2. Any `HardDenyHit` (model or best-effort) → `HardDeny`;
/// 3. Winning Deny rule → `Deny`;
/// 4. Multiply-linked regular file → `Ask`;
/// 5. Any `Exhausted` part → `Ask`;
/// 6. Any uncovered `Unread` part → `Ask` (D-223, D-224, D-225), or `Allow`
///    under FullAccess (D-P003) unless it is a whole-tree read of home
///    (D-P007); otherwise every part authorized by §2's table under `preset`
///    and covering rules → `Allow`, otherwise `Ask`.
///
/// For a call without a folder; [`decide_clear`] also takes S1's table.
///
/// Its look at the parts is charged by [`decide_recorded`] (§8).
///
/// **Owned by:** P5 · **Contract:** §1, §2.
pub(crate) fn decide(
    outcome: &CallOutcome,
    rule_coverage: &RuleCoverage,
    preset: Preset,
    home_readonly_all: bool,
) -> PolicyVerdict {
    decide_clear(
        outcome,
        rule_coverage,
        preset,
        ClearParts::Home {
            read_only: home_readonly_all,
        },
    )
}

/// The hit of `outcome` when it is a hard deny in `preset`. D-P011: a
/// search's word that names a protected path, though the model reads it as no
/// path, blocks in every setting but FullAccess.
fn hard_deny_in(preset: Preset, outcome: &PartOutcome) -> Option<&Hit> {
    match outcome {
        PartOutcome::HardDenyHit(hit)
            if hit.source != HitSource::SearchWord || preset != Preset::FullAccess =>
        {
            Some(hit)
        }
        _ => None,
    }
}

/// [`decide`], with what the preset says about the Clear parts no rule
/// covers (`clear`): rev 4's presets, or S1's table for a workspace call.
fn decide_clear(
    outcome: &CallOutcome,
    rule_coverage: &RuleCoverage,
    preset: Preset,
    clear: ClearParts,
) -> PolicyVerdict {
    // Step 1: TooLarge → Deny ("too large to check").
    if outcome
        .parts
        .iter()
        .any(|p| matches!(p.outcome, PartOutcome::TooLarge(_)))
    {
        return PolicyVerdict::Deny {
            reason: "too large to check".into(),
            rule: None,
        };
    }

    // Step 2: HardDenyHit (model or best-effort) → HardDeny.
    // Pick the first id in `HARD_DENY_DEFAULTS` list order for deterministic precedence (`dev`).
    let mut hard_ids: Vec<&'static str> = Vec::new();
    for p in &outcome.parts {
        if let Some(hit) = hard_deny_in(preset, &p.outcome) {
            hard_ids.push(hit.hard_deny_id.unwrap_or("credential-read"));
        }
    }
    if !hard_ids.is_empty() {
        let id = HARD_DENY_DEFAULTS
            .iter()
            .map(|d| d.id)
            .find(|id| hard_ids.contains(id))
            .unwrap_or(hard_ids[0]);
        return PolicyVerdict::HardDeny { id };
    }

    // Step 3: Winning Deny rule → Deny.
    if let Some((reason, rule_id)) = &rule_coverage.deny {
        return PolicyVerdict::Deny {
            reason: reason.clone(),
            rule: Some(rule_id.clone()),
        };
    }

    // Step 4: Multiply-linked regular file → Ask in every setting.
    if outcome.multiply_linked_file {
        return PolicyVerdict::Ask;
    }

    // Step 5: Any Exhausted part → Ask in every setting.
    if outcome
        .parts
        .iter()
        .any(|p| matches!(p.outcome, PartOutcome::Exhausted(_)))
    {
        return PolicyVerdict::Ask;
    }

    // D-223, D-225 (rev 4 §2, "An Unread line always asks"): a call of any
    // subject with an Unread part is at least a non-rememberable Ask in
    // every setting but FullAccess, unscoped Any included (`remember_matcher`
    // offers nothing on an Unread outcome). Under FullAccess the preset, not
    // a rule, lets it run (D-P003), unless the call reads all of home, which
    // asks there too (D-P007). The one Unread part that doesn't
    // count is a command line's Unread (program) that a prefix or exact rule
    // naming that program covers (§7, D-224). One place for every subject:
    // `evaluate_command`, `evaluate_paths`, `evaluate_fetch`, `evaluate_mcp`.
    if outcome.parts.iter().any(|p| match &p.outcome {
        PartOutcome::Unread(UnreadReason::Program { .. }) => {
            !part_names_program(&p.part, rule_coverage)
        }
        PartOutcome::Unread(_) => true,
        _ => false,
    }) {
        let whole_home = outcome.parts.iter().any(|p| {
            matches!(
                p.outcome,
                PartOutcome::Unread(UnreadReason::WholeTreeOfHome { .. })
            )
        });
        return if preset == Preset::FullAccess && !whole_home {
            PolicyVerdict::Allow { rule: None }
        } else {
            PolicyVerdict::Ask
        };
    }

    // Step 6: §2 authorization table.
    let all_slots_ruled = !rule_coverage.per_unit.is_empty()
        && rule_coverage
            .per_unit
            .iter()
            .all(|u| u.allow_rule.is_some());
    let first_allow_rule = || {
        rule_coverage.unscoped_any_rule.clone().or_else(|| {
            rule_coverage
                .per_unit
                .iter()
                .find_map(|u| u.allow_rule.clone())
        })
    };

    // Unscoped Any Allow rule authorizes Clear and StoreHit in every preset
    // (Unread asked above, D-223).
    if let Some(rule_id) = &rule_coverage.unscoped_any_rule {
        return PolicyVerdict::Allow {
            rule: Some(rule_id.clone()),
        };
    }

    // FullAccess authorizes Clear and StoreHit (after HardDeny, Deny,
    // multiply-linked, Exhausted and Unread above).
    if preset == Preset::FullAccess {
        let rule = if all_slots_ruled && all_parts_rule_authorized(outcome, rule_coverage) {
            first_allow_rule()
        } else {
            None
        };
        return PolicyVerdict::Allow { rule };
    }

    // Home / Careful / Normal / Trusted without an unscoped Any rule:
    // every individual part must be authorized.
    for pr in &outcome.parts {
        match &pr.outcome {
            PartOutcome::Clear => {}
            PartOutcome::StoreHit(_) => {
                // StoreHit is authorized ONLY by a covering Allow rule (D-082),
                // never by Home / Careful / Normal / Trusted alone.
                if !part_has_covering_allow(&pr.part, rule_coverage) {
                    return PolicyVerdict::Ask;
                }
            }
            PartOutcome::Unread(UnreadReason::Program { .. }) => {
                // Unread (program) is authorized ONLY by a covering rule naming
                // that program (§1 step 6, §7, D-224).
                if !part_names_program(&pr.part, rule_coverage) {
                    return PolicyVerdict::Ask;
                }
            }
            PartOutcome::Unread(_) => {
                // Plain Unread is NEVER authorized by prefix/exact/scoped rules
                // or Home / Careful / Normal / Trusted (§2).
                return PolicyVerdict::Ask;
            }
            PartOutcome::TooLarge(_) | PartOutcome::HardDenyHit(_) | PartOutcome::Exhausted(_) => {
                // Handled in steps 1, 2, 5.
                return PolicyVerdict::Ask;
            }
        }
    }

    // If every slot is covered by an Allow rule, allow in every preset (including Careful).
    if all_slots_ruled {
        return PolicyVerdict::Allow {
            rule: first_allow_rule(),
        };
    }

    // Otherwise, preset decides for Clear parts not covered by a rule.
    if clear.authorized_by(preset) {
        PolicyVerdict::Allow {
            rule: first_allow_rule(),
        }
    } else {
        PolicyVerdict::Ask
    }
}

/// `decide` at the end of a call's evaluation, for every subject: its look
/// at the parts is charged first (§8; one more for the part
/// `ensure_exhausted_recorded` may add), and before the exhaustion is
/// recorded, so a budget spent there still shows the Exhausted notice (§9;
/// M1-57 round 5, review round 4, finding 4). A call whose own words spent
/// a filesystem cap is Exhausted beside its Unread parts (§2; M2S1-06 round
/// 3, finding 1).
fn decide_recorded(
    outcome: &mut CallOutcome,
    rule_coverage: &RuleCoverage,
    preset: Preset,
    clear: ClearParts,
    fs_caps: &FsCaps,
    budget: &mut ComputeBudget,
) -> PolicyVerdict {
    let _ = budget.charge(outcome.parts.len() as u64 + 1);
    ensure_exhausted_recorded(budget, &mut outcome.parts);
    if fs_caps.padded() {
        record_exhausted(
            &mut outcome.parts,
            PartId::WholeCall,
            ExhaustReason::FilesystemCaps,
        );
    }
    decide_clear(outcome, rule_coverage, preset, clear)
}

fn part_slot_index(part: &PartId, slot_count: usize) -> Option<usize> {
    match part {
        PartId::Unit(u) | PartId::Operand { unit: u, .. } | PartId::Redirect { unit: u, .. } => {
            Some(u.0)
        }
        PartId::Filter { unit: Some(u) } => Some(u.0),
        PartId::SubjectPath { .. } | PartId::Filter { unit: None } => Some(0),
        PartId::WholeCall => (slot_count == 1).then_some(0),
        PartId::BestEffortUnit(_) => None,
    }
}

fn part_has_covering_allow(part: &PartId, coverage: &RuleCoverage) -> bool {
    let Some(slot) = part_slot_index(part, coverage.per_unit.len()) else {
        return false;
    };
    coverage
        .per_unit
        .get(slot)
        .is_some_and(|u| u.allow_rule.is_some())
}

/// D-224: whether a prefix or exact Allow rule that names the program
/// covers this Unread (program) part (§7). An unscoped Any rule never does
/// (D-223).
fn part_names_program(part: &PartId, coverage: &RuleCoverage) -> bool {
    let Some(slot) = part_slot_index(part, coverage.per_unit.len()) else {
        return false;
    };
    coverage
        .per_unit
        .get(slot)
        .is_some_and(|u| u.allow_rule.is_some() && u.covers_pinned_program)
}

fn all_parts_rule_authorized(outcome: &CallOutcome, coverage: &RuleCoverage) -> bool {
    outcome.parts.iter().all(|pr| match &pr.outcome {
        PartOutcome::Clear => true,
        PartOutcome::StoreHit(_) => part_has_covering_allow(&pr.part, coverage),
        PartOutcome::Unread(UnreadReason::Program { .. }) => part_names_program(&pr.part, coverage),
        PartOutcome::Unread(_)
        | PartOutcome::TooLarge(_)
        | PartOutcome::HardDenyHit(_)
        | PartOutcome::Exhausted(_) => false,
    })
}

/// Computes the UI notice (`ApprovalRequested.unread`) for an evaluation outcome (§9).
pub(crate) fn unread_notice_for_outcome(outcome: &CallOutcome) -> Option<UnreadNotice> {
    if outcome
        .parts
        .iter()
        .any(|p| matches!(p.outcome, PartOutcome::Exhausted(_)))
    {
        Some(UnreadNotice::Exhausted)
    } else if outcome
        .parts
        .iter()
        .any(|p| matches!(p.outcome, PartOutcome::Unread(_)))
    {
        Some(UnreadNotice::Unread)
    } else {
        None
    }
}

/// Full rev 4 evaluation entry point wiring P1 (lex/units), P3 (tool effects),
/// P2 (paths/globs/filters), best-effort pass, P3 (rules), and [`decide`].
///
/// **Owned by:** P5 · **Contract:** §1, §2, §13.
pub(crate) fn evaluate_call(
    input: &PolicyInput<'_>,
    rules: &[Rule],
    protected: &ProtectedSet,
    resolver: &dyn PathResolver,
) -> CallEvaluation {
    let mut budget = ComputeBudget::with_default_limits();
    evaluate_call_with_budget(input, rules, protected, resolver, &mut budget)
}

/// Same as [`evaluate_call`] with a caller-provided [`ComputeBudget`] (used by
/// exhaustion tests and §13 boundary property tests).
pub(crate) fn evaluate_call_with_budget(
    input: &PolicyInput<'_>,
    rules: &[Rule],
    protected: &ProtectedSet,
    resolver: &dyn PathResolver,
    budget: &mut ComputeBudget,
) -> CallEvaluation {
    evaluate_call_seeded(
        input,
        rules,
        protected,
        resolver,
        budget,
        CallOutcome::default(),
    )
}

/// [`evaluate_call`] for a call whose protected set could not be built: no
/// identity is known, so the call starts with an Exhausted part (Ask in
/// every setting, §2), and only a higher step of §1 (a size limit, a hit by
/// name or by the best-effort pass, a winning Deny) decides otherwise (§8;
/// review 1, finding 9). One evaluation, against the names in `protected`
/// (review 2, finding 8).
pub(crate) fn evaluate_call_exhausted(
    input: &PolicyInput<'_>,
    rules: &[Rule],
    protected: &ProtectedSet,
    resolver: &dyn PathResolver,
    reason: ExhaustReason,
    budget: &mut ComputeBudget,
) -> CallEvaluation {
    // the call's own budget, as spent by the failed build (integrated
    // review 1, finding 3): a hit already found stands, exhaustion creates
    // none, and the Deny reserve still finds a winning Deny
    let mut seed = CallOutcome::default();
    seed.parts.push(PartResult {
        part: PartId::WholeCall,
        outcome: PartOutcome::Exhausted(reason),
    });
    evaluate_call_seeded(input, rules, protected, resolver, budget, seed)
}

fn evaluate_call_seeded(
    input: &PolicyInput<'_>,
    rules: &[Rule],
    protected: &ProtectedSet,
    resolver: &dyn PathResolver,
    budget: &mut ComputeBudget,
    seed: CallOutcome,
) -> CallEvaluation {
    // the Deny reserve, from this budget (a caller that reserved before
    // building the protected set keeps that one)
    budget.reserve_for_deny();
    let mut fs_caps = FsCaps::with_default_limits();
    let folds = protected.folds;
    let mut outcome = seed;

    match &input.check.subject {
        ToolSubject::Command { line, cwd } => evaluate_command(
            input,
            line,
            cwd.as_deref(),
            rules,
            protected,
            resolver,
            folds,
            &mut fs_caps,
            budget,
            &mut outcome,
        ),
        ToolSubject::Paths {
            paths,
            glob,
            recursive,
        } => evaluate_paths(
            input,
            paths,
            glob.as_deref(),
            *recursive,
            rules,
            protected,
            resolver,
            folds,
            &mut fs_caps,
            budget,
            &mut outcome,
        ),
        ToolSubject::Fetch { url } => evaluate_fetch(
            input,
            url,
            rules,
            protected,
            resolver,
            folds,
            &mut fs_caps,
            budget,
            &mut outcome,
        ),
        ToolSubject::Mcp { .. } => evaluate_mcp(
            input,
            rules,
            protected,
            resolver,
            folds,
            &mut fs_caps,
            budget,
            &mut outcome,
        ),
        ToolSubject::None => evaluate_none(input, rules, folds, budget, outcome),
        ToolSubject::Unknown => evaluate_unknown(
            input,
            rules,
            protected,
            resolver,
            folds,
            &mut fs_caps,
            budget,
            &mut outcome,
        ),
    }
}

// ---------------------------------------------------------------------------
// 1. `ToolSubject::Command`
// ---------------------------------------------------------------------------

/// D-219 (under D-218, rev 4 §2): whether the call's raw text may change
/// directory, by the conservative scan in [`dir_scan`] (Neon round 25,
/// findings 1, 2 and 4: `env` clusters and `-S` payloads, backslash-newline
/// joined, CR-19's `ſ` fold). It errs toward asking (`grep cd notes.txt`
/// asks) and never makes a line Allow.
///
/// Charged before it runs (§8); a budget that can't pay for it counts as a
/// directory change.
fn text_changes_dir(text: &str, budget: &mut ComputeBudget) -> bool {
    dir_scan::changes_dir_charged(text, budget).unwrap_or(true)
}

#[allow(clippy::too_many_arguments)]
fn evaluate_command(
    input: &PolicyInput<'_>,
    line: &str,
    cwd_override: Option<&str>,
    rules: &[Rule],
    protected: &ProtectedSet,
    resolver: &dyn PathResolver,
    folds: FoldRules,
    fs_caps: &mut FsCaps,
    budget: &mut ComputeBudget,
    outcome: &mut CallOutcome,
) -> CallEvaluation {
    // Structural cap FIRST before any fallible charge (D-150): the line and
    // the directory it runs in (§1 step 1, §8; M1-52 m1).
    if line.len() > limits::MAX_BYTES || cwd_override.is_some_and(|c| c.len() > limits::MAX_BYTES) {
        outcome.parts.push(PartResult {
            part: PartId::WholeCall,
            outcome: PartOutcome::TooLarge(Cap::Bytes),
        });
        return finalize_too_large(std::mem::take(outcome));
    }

    // D-219 (under D-218, rev 4 §2): the conservative text scan of the
    // whole line is the floor of "a directory change always asks"; the
    // precise scanners of P1 and `dev` below add to it
    let text_changes_dir = text_changes_dir(line, budget);

    // 1. P1: exact lex + unwrap + nested shells + best-effort lex, wired with
    //    P3's `CodeRunnerHook` (`build_units_with_hook` / `UnitReasonSink`) so
    //    code-runner reasons are attached while units are built and `classify_unit`
    //    runs once per unit.
    let mut hook_effects: Vec<(UnitIndex, ToolEffects, bool)> = Vec::new();
    // how many of the hook's reasons don't stop a `cd` (issue 122)
    let mut unknown_options = 0usize;
    let parsed = {
        let mut hook = |unit: &CommandUnit,
                        _folded: &str,
                        sink: &mut UnitReasonSink<'_>,
                        budget: &mut ComputeBudget|
         -> Result<(), Exhausted> {
            let eff = classify_unit(unit, &folds, budget)?;
            let is_nested_shell = eff
                .tool_name
                .and_then(tools::lookup)
                .is_some_and(tools::ToolSpec::is_nested_shell);
            let mut pushed_unread = false;
            if !is_nested_shell && !eff.unread.is_empty() {
                let is_code_runner = eff.code != CodeExecution::None
                    || eff.tool_name.and_then(tools::lookup).is_some_and(|s| {
                        matches!(
                            s.kind,
                            ToolRowKind::CodeRunner(_) | ToolRowKind::ConditionalRunner(_)
                        )
                    });
                if is_code_runner {
                    budget.charge(eff.unread.len() as u64)?;
                    sink.reserve(eff.unread.len(), budget)?;
                    for r in &eff.unread {
                        sink.push(r.clone(), budget)?;
                    }
                    pushed_unread = true;
                    unknown_options += unknown_runner_options(&eff);
                }
            }
            push_vec_charged(&mut hook_effects, (unit.index, eff, pushed_unread), budget)?;
            Ok(())
        };
        match build_units_with_hook(line, &folds, Some(&mut hook), budget) {
            Ok(p) => p,
            Err(PartOutcome::TooLarge(cap)) => {
                outcome.parts.push(PartResult {
                    part: PartId::WholeCall,
                    outcome: PartOutcome::TooLarge(cap),
                });
                return finalize_too_large(std::mem::take(outcome));
            }
            Err(other) => {
                let ran_out = matches!(other, PartOutcome::Exhausted(_));
                outcome.parts.push(PartResult {
                    part: PartId::WholeCall,
                    outcome: other,
                });
                if ran_out {
                    // §1 step 3 before step 5: a Deny rule over the
                    // command still wins once the call's budget is spent
                    // (by discovery, say), so the line is read and
                    // classified on the first half of the Deny reserve set
                    // aside from that same budget, and the rules run on the
                    // second (integrated review 1, finding 3). Its hard
                    // denies come first, on their own reserve (step 2;
                    // M1-67), from the directory the call names
                    let mut reserve = budget.take_hard_deny_reserve();
                    let start =
                        start_on_reserve(cwd_override, protected, resolver, fs_caps, &mut reserve);
                    dev::check_on_reserve(
                        &[line],
                        &[],
                        &start,
                        input.check.kind,
                        protected,
                        &dev::Hooks::default(),
                        &mut reserve,
                        &mut outcome.parts,
                    );
                    return deny_after_parse_exhaustion(
                        input,
                        rules,
                        line,
                        folds,
                        budget,
                        std::mem::take(outcome),
                    );
                }
                return finalize_exhausted_or_ask(
                    input,
                    rules,
                    folds,
                    &[],
                    &[],
                    &[],
                    &BestEffortRecord::default(),
                    budget,
                    std::mem::take(outcome),
                    false,
                );
            }
        }
    };

    // Preserve all P1 outcomes (and remember which units P1 rejected as nested shells).
    let mut p1_rejected_nested: HashSet<UnitIndex> = HashSet::new();
    let mut p1_exhausted = false;
    // whether P1 left any part of the line Unread (the whole call, a unit or
    // a parent unit): then no `cd` in it is followed (§5, D-201; M1-52 round
    // 2). One flag, no collection; the scan is charged first (§8), and a
    // spent budget is sticky and recorded below. `p1_parens`: P1 saw
    // parentheses (`(`, `)`, `()`, `((`, `))`), where a function definition
    // (`f()`, `f ( )`) may hide, so P2 reads every word of a unit before it
    // calls it a plain command that can't move the cwd (M1-52 round 3,
    // finding 4). Two units per outcome: the kind and the construct's first
    // byte.
    // `read_twice`: every reason only names an option the hook doesn't know
    // (`git`, `sed`, `find`). P1 read that line, so a second reading follows
    // its `cd`s (step 7, issue 122).
    let mut p1_unread = false;
    let mut unread_parts = 0usize;
    let mut p1_parens = false;
    let _ = budget.charge((parsed.outcomes.len() as u64).saturating_mul(2) + 1);
    for pr in &parsed.outcomes {
        if matches!(pr.outcome, PartOutcome::Exhausted(_)) {
            p1_exhausted = true;
        }
        p1_unread |= matches!(pr.outcome, PartOutcome::Unread(_));
        unread_parts += usize::from(matches!(pr.outcome, PartOutcome::Unread(_)));
        p1_parens |= matches!(
            &pr.outcome,
            PartOutcome::Unread(UnreadReason::ReservedWordOrConstruct { construct })
                if construct.starts_with(['(', ')'])
        );
        if let PartId::Unit(uid) = pr.part
            && matches!(
                pr.outcome,
                PartOutcome::Unread(
                    UnreadReason::UnsupportedNestedShellForm { .. }
                        | UnreadReason::MaxNestingDepthReached
                        | UnreadReason::Program { .. }
                        | UnreadReason::CommandWordGlob
                )
            )
        {
            p1_rejected_nested.insert(uid);
        }
    }
    let read_twice = p1_unread && unread_parts <= unknown_options;
    outcome.parts.extend(parsed.outcomes);

    // §1 step 1, §8: the structural `MAX_USES` cap on the command's uses
    // (operand words and redirect targets), as on `dev` (integrated review
    // 1, finding 2). Counted on the exact model's units, so a brace or
    // variant expansion the best-effort pass reads doesn't count here.
    // (Charged first; a spent budget is recorded by the steps below.)
    let _ = budget.charge(parsed.units.len() as u64 + 1);
    if command_uses(&parsed.units) > limits::MAX_USES {
        outcome.parts.push(PartResult {
            part: PartId::WholeCall,
            outcome: PartOutcome::TooLarge(Cap::Uses),
        });
        return finalize_too_large(std::mem::take(outcome));
    }

    // Resolve optional per-call `cwd` override relative to `protected.cwd`.
    let mut effective_start_cwd: Vec<u8> = protected.cwd.clone();
    // whether that is settled; if the budget runs out first, the reserve
    // settles it (M1-67)
    let mut start_settled = cwd_override.is_none();
    if let Some(sub_cwd) = cwd_override
        && !budget.is_exhausted()
    {
        match resolve_command_cwd_override(sub_cwd, protected, resolver, fs_caps, budget) {
            Ok(Ok(canon)) => {
                effective_start_cwd = canon;
                start_settled = true;
            }
            Ok(Err(unread)) => {
                start_settled = true;
                record_part_preserving(
                    &mut outcome.parts,
                    PartResult {
                        part: PartId::WholeCall,
                        outcome: PartOutcome::Unread(unread),
                    },
                    budget,
                );
            }
            Err(e) => {
                record_exhausted(&mut outcome.parts, PartId::WholeCall, e.reason);
            }
        }
    }

    // 2. P3: reuse `ToolEffects` computed during the hook (or classify units
    //    the hook did not visit) + Git name-selection / wildcard checks.
    let mut effects: Vec<ToolEffects> = Vec::with_capacity(parsed.units.len());
    let mut hook_iter = hook_effects.into_iter().peekable();
    for u in &parsed.units {
        if budget.is_exhausted() {
            record_exhausted(
                &mut outcome.parts,
                PartId::Unit(u.index),
                budget
                    .exhausted_reason()
                    .unwrap_or(ExhaustReason::ComputeBudget),
            );
            break;
        }

        let classified: Result<(ToolEffects, bool), Exhausted> =
            if hook_iter.peek().is_some_and(|(idx, _, _)| *idx == u.index) {
                let (_, eff, pushed_by_hook) = hook_iter.next().unwrap();
                Ok((eff, pushed_by_hook))
            } else {
                classify_unit(u, &folds, budget).map(|eff| (eff, false))
            };

        match classified {
            Ok((mut eff, pushed_by_hook)) => {
                // Wiring: if P1 expanded this `sh`/`bash`/`dash -c SCRIPT` unit
                // into child units (modeled §4 form), give the parent unit
                // non-writing modeled nested-shell effects (matching P2's
                // `p2_tests.rs:3757` expectation) instead of P3's standalone
                // `UnsupportedNestedShellForm`.
                if !p1_exhausted
                    && !p1_rejected_nested.contains(&u.index)
                    && eff
                        .tool_name
                        .and_then(tools::lookup)
                        .is_some_and(tools::ToolSpec::is_nested_shell)
                    && eff
                        .unread
                        .iter()
                        .any(|r| matches!(r, UnreadReason::UnsupportedNestedShellForm { .. }))
                {
                    eff = modeled_nested_shell_effects(u, eff.tool_name.unwrap_or("sh"));
                }

                // CR-P5-1 is closed in P3's `classify_home_readonly` (D-176
                // item 4): a read-only row with no forbidden flag already has
                // `Read` operand access.

                // Push unit-level Unread reasons from P3 (avoiding duplicate
                // reasons already pushed by P1 or by the `CodeRunnerHook`).
                if !pushed_by_hook {
                    for reason in &eff.unread {
                        let dup_p1_program = matches!(reason, UnreadReason::Program { .. })
                            && p1_rejected_nested.contains(&u.index);
                        if !dup_p1_program {
                            record_part_preserving(
                                &mut outcome.parts,
                                PartResult {
                                    part: PartId::Unit(u.index),
                                    outcome: PartOutcome::Unread(reason.clone()),
                                },
                                budget,
                            );
                        }
                    }
                }

                // P3 Git name-selection & wildcard-pathspec checks (§6).
                if eff.tool_name == Some("git")
                    && !budget.is_exhausted()
                    && let Err(e) =
                        check_git_selection_into(u, &eff, &folds, &mut outcome.parts, budget)
                {
                    record_exhausted(&mut outcome.parts, PartId::Unit(u.index), e.reason);
                }

                effects.push(eff);
            }
            Err(e) => {
                record_exhausted(&mut outcome.parts, PartId::Unit(u.index), e.reason);
                break;
            }
        }
    }
    // 3. P2: resolve command targets, globs, recursive roots, filters, writers, cd.
    let mut targets: Vec<Target> = Vec::new();
    let mut unit_cwds: Vec<(UnitIndex, Vec<u8>, Vec<u8>)> = Vec::new();
    // D-206 (M1-52 round 8): the last cwd P2 knew for each unit at an
    // unknown one, and the operand targets resolved there (for `dev`'s
    // hard-deny checks only)
    let mut unit_last_known_cwds: Vec<(UnitIndex, Vec<u8>, Vec<u8>)> = Vec::new();
    let mut last_known_targets: Vec<Target> = Vec::new();
    if !budget.is_exhausted() && !parsed.units.is_empty() {
        match resolve_command_targets_with_unread(
            &parsed.units,
            &effects,
            p1_unread,
            p1_parens,
            &effective_start_cwd,
            protected,
            resolver,
            fs_caps,
            budget,
        ) {
            Ok(resolved) => {
                outcome.multiply_linked_file |= resolved.multiply_linked_file;
                outcome.parts.extend(resolved.outcomes);
                targets = resolved.targets;
                unit_cwds = resolved.unit_cwds;
                unit_last_known_cwds = resolved.unit_last_known_cwds;
                last_known_targets = resolved.last_known_targets;
            }
            Err(e) => {
                record_exhausted(&mut outcome.parts, PartId::WholeCall, e.reason);
            }
        }
    }

    // 3b. Resolve `key=value` / `--flag=value` RHS path operands on modeled
    //     units (e.g. `dd if=link`, `cat --file=link`) at the unit's cwd so
    //     symlinks to hard-deny targets behind `=` are caught on disk; hits,
    //     multiply-linked files and path-resolution doubts are kept, and
    //     ordinary non-path flag values (`--color=auto`) name nothing, so
    //     they never emit Unread. The values' canonical paths go
    //     on to `dev`'s checks that need them (`dd of=link` to a device;
    //     M1-52 B2).
    let mut value_paths: Vec<(UnitIndex, usize, dev::ValueKey, Vec<u8>)> = Vec::new();
    let mut value_targets: Vec<Target> = Vec::new();
    if !budget.is_exhausted()
        && !parsed.units.is_empty()
        && let Err(e) = resolve_kv_hard_deny_aliases(
            (&parsed.units, None),
            &effects,
            &unit_cwds,
            &unit_last_known_cwds,
            (&targets, &last_known_targets),
            &effective_start_cwd,
            protected,
            resolver,
            fs_caps,
            budget,
            &mut outcome.parts,
            &mut outcome.multiply_linked_file,
            &mut value_paths,
            &mut value_targets,
        )
    {
        record_exhausted(&mut outcome.parts, PartId::WholeCall, e.reason);
    }

    // D-218 (rev 4 §2, "A directory change always asks"): a unit that
    // changes directory, wherever P1 (below) or `dev`'s lexer (in its pass)
    // sees it, or the text scan above (D-219)
    let mut changes_dir = text_changes_dir;

    // 4. §2 best-effort pass: `dev`'s matching (restored, D-178) over the raw
    //    text and every tolerant-lexer unit, with the rev 4 facts it keeps
    //    (P5 rounds 4 and 5).
    // its own caps, as P2 may have spent the call's (M2S1-06 round 3,
    // finding 1)
    let expander = P2Expand {
        resolver,
        caps: std::cell::RefCell::new(FsCaps::with_default_limits()),
        globs: std::cell::RefCell::default(),
        home: &protected.home,
    };
    {
        // D-209 (M1-52 round 18): the exact units by origin, which alone
        // lend `dev` the facts that remove a hit, only on a line P1 read in
        // full; on any other line `dev` keeps its own reading plus P2's
        // additive facts (`Hooks::by_eff`)
        let read_in_full = !p1_unread && !p1_exhausted;
        let mut hooks: dev::Hooks<'_> = command_hooks(
            (
                &parsed.units,
                read_in_full.then_some(parsed.origins.as_slice()),
                None,
            ),
            &effects,
            &targets,
            &last_known_targets,
            &value_paths,
            (&unit_cwds, &unit_last_known_cwds),
            budget,
        );
        // M1-67: facts that stop halfway (P2's, or these) can lend one
        // unit's path to another unit's word of the same text (`by_word`,
        // when the unit's own facts are missing), so the pass on the
        // reserve takes none of them
        if budget.is_exhausted() {
            hooks = dev::Hooks::default();
        }
        hooks.expand = Some(&expander);
        // D-212, D-213 (M1-52 round 22): `dev` adds no literal reading of a
        // `~` of its own only on a call read in full: P1 read the line in
        // full, and no stage before this one left a part Unread or
        // Exhausted (P2 not following a `cd`, `UnknownCwd`). The scan is
        // charged first (§8); a spent budget stops `dev` below anyway.
        hooks.read_in_full = read_in_full
            && budget.charge(outcome.parts.len() as u64 + 1).is_ok()
            && !outcome.parts.iter().any(|p| {
                matches!(
                    p.outcome,
                    PartOutcome::Unread(_) | PartOutcome::Exhausted(_)
                )
            });
        if !budget.is_exhausted()
            && let Err(e) = dev::check_command_noting_cd(
                &parsed.best_effort.raw_texts,
                &parsed.best_effort.units,
                &effective_start_cwd,
                input.check.kind,
                protected,
                &hooks,
                budget,
                &mut outcome.parts,
                Some(&mut changes_dir),
            )
        {
            record_exhausted(&mut outcome.parts, PartId::WholeCall, e.reason);
        }
        // M1-67 (§1 step 2 before step 5): the budget was spent before or
        // inside that pass, so the commands it didn't reach are matched on
        // the reserve. The line itself, not P1's copy of it, which is
        // missing when the budget ran out inside P1.
        if budget.is_exhausted() {
            let mut reserve = budget.take_hard_deny_reserve();
            if !start_settled {
                effective_start_cwd =
                    start_on_reserve(cwd_override, protected, resolver, fs_caps, &mut reserve);
            }
            dev::check_on_reserve(
                &[line],
                &parsed.best_effort.units,
                &effective_start_cwd,
                input.check.kind,
                protected,
                &hooks,
                &mut reserve,
                &mut outcome.parts,
            );
        }
        fs_caps.add_padding_of(&expander.caps.borrow());
    }
    if !changes_dir {
        match units_change_dir(&parsed.units, &folds, budget) {
            Ok(b) => changes_dir = b,
            Err(e) => record_exhausted(&mut outcome.parts, PartId::WholeCall, e.reason),
        }
    }

    // The rules see the values' resolved targets after P2's own (§7; round
    // 2, finding 5), charged before the storage grows (§8). Home's
    // read-only check below keeps P2's targets only (`p2_targets`). When
    // the spare capacity is short, the storage is reallocated to the exact
    // size (`reserve_exact`, so `append` doesn't double it), which is
    // charged first: the new buffer, and one unit per target copied, those
    // already there included. Otherwise only the moved targets are charged
    // (round 3, finding 5).
    let p2_targets = targets.len();
    if !value_targets.is_empty() {
        let n = value_targets.len();
        let charged = if targets.capacity() - targets.len() < n {
            let total = targets.len().saturating_add(n);
            budget
                .charge(total as u64)
                .and_then(|()| {
                    budget.charge_alloc(total.saturating_mul(std::mem::size_of::<Target>()))
                })
                .map(|()| targets.reserve_exact(n))
        } else {
            budget.charge(n as u64)
        };
        match charged {
            Ok(()) => targets.append(&mut value_targets),
            Err(e) => record_exhausted(&mut outcome.parts, PartId::WholeCall, e.reason),
        }
    }

    // 5. P3: evaluate rules (a winning Deny decides even past exhaustion,
    //    §1 step 3 before step 5). D-218: no Allow rule covers a call that
    //    changes directory, so it never hides a lower-ranked Deny (M1 gate
    //    round 2, finding 5), as an Unread part never does (D-223, D-225).
    let allow = if changes_dir {
        AllowRules::None
    } else {
        AllowRules::Cover
    };
    let (mut rule_coverage, rules_exhausted) = {
        let rule_ctx = RuleEvalContext {
            check: input.check,
            preset: input.preset,
            thread_id: input.thread,
            workspace_id: input.workspace_id,
            units: &parsed.units,
            effects: &effects,
            best_effort: &parsed.best_effort,
            targets: &targets,
            outcomes: &outcome.parts,
            folds: &folds,
        };
        evaluate_rules_reserving_deny_covering(&rule_ctx, rules, allow, budget)
    };
    if let Some(e) = rules_exhausted {
        record_exhausted(&mut outcome.parts, PartId::WholeCall, e.reason);
    }

    // 6. Compute Home read-only eligibility across uncovered units (including
    //    Home's newline guard and recursive-root strictly-inside-home guard).
    let home_readonly_all = compute_command_home_readonly(
        line,
        &parsed.units,
        &effects,
        &targets[..p2_targets],
        &rule_coverage,
        protected,
        RootRule::of(input),
        budget,
        &mut outcome.parts,
    );

    // 7. Issue 122, the second reading: the commands behind a `cd` that only
    //    an unknown option of `git`, `sed` or `find` stopped, in the folder
    //    that `cd` leads to. It runs last and gives back only denies. A call
    //    that changes directory asks without one (D-218), so nothing else it
    //    finds could count. Its budget and caps are copies of what is left:
    //    when it runs out, the call didn't.
    if read_twice && changes_dir {
        let rule_ctx = RuleEvalContext {
            check: input.check,
            preset: input.preset,
            thread_id: input.thread,
            workspace_id: input.workspace_id,
            units: &parsed.units,
            effects: &effects,
            best_effort: &parsed.best_effort,
            targets: &[],
            outcomes: &outcome.parts,
            folds: &folds,
        };
        let (mut hits, deny) = read_behind_cd(
            &rule_ctx,
            (rules, allow),
            p1_parens,
            &effective_start_cwd,
            protected,
            (resolver, &expander),
            std::mem::take(&mut targets),
            fs_caps.clone(),
            budget.clone(),
        );
        outcome.parts.append(&mut hits);
        rule_coverage.deny = rule_coverage.deny.or(deny);
    }

    // D-223, D-224, D-225 (an uncovered Unread part asks) are `decide`'s,
    // for every subject
    let mut verdict = decide_recorded(
        outcome,
        &rule_coverage,
        input.preset,
        clear_parts(input, home_readonly_all),
        fs_caps,
        budget,
    );
    // D-218: after the hard-deny checks, a call that changes directory is
    // at least Ask in every setting; no rule covers it (an Allow becomes
    // Ask; a Deny stays), and the ask is not rememberable
    if changes_dir && matches!(verdict, PolicyVerdict::Allow { .. }) {
        verdict = PolicyVerdict::Ask;
    }
    let remember = if verdict == PolicyVerdict::Ask && !changes_dir {
        let rule_ctx = RuleEvalContext {
            check: input.check,
            preset: input.preset,
            thread_id: input.thread,
            workspace_id: input.workspace_id,
            units: &parsed.units,
            effects: &effects,
            best_effort: &parsed.best_effort,
            targets: &targets,
            outcomes: &outcome.parts,
            folds: &folds,
        };
        remember_matcher(&rule_ctx, outcome)
    } else {
        None
    };

    CallEvaluation {
        verdict,
        outcome: std::mem::take(outcome),
        remember_matcher: remember,
    }
}

/// The second reading of a command line (issue 122), on `budget` and
/// `fs_caps`: its hard denies, and the user's Deny rule that wins over its
/// paths and the first reading's `targets`.
#[allow(clippy::too_many_arguments)]
fn read_behind_cd(
    ctx: &RuleEvalContext<'_>,
    (rules, allow): (&[Rule], AllowRules),
    p1_parens: bool,
    start_cwd: &[u8],
    protected: &ProtectedSet,
    on: (&dyn PathResolver, &P2Expand<'_>),
    targets: Vec<Target>,
    mut fs_caps: FsCaps,
    mut budget: ComputeBudget,
) -> (
    Vec<PartResult>,
    Option<(String, atrium_protocol::policy::RuleId)>,
) {
    let mut found: Vec<PartResult> = Vec::new();
    let targets = targets_behind_cd(
        ctx,
        p1_parens,
        start_cwd,
        protected,
        on,
        targets,
        &mut fs_caps,
        &mut budget,
        &mut found,
    );
    let deny = targets.ok().and_then(|targets| {
        let ctx = RuleEvalContext {
            targets: &targets,
            ..*ctx
        };
        let (coverage, _) = evaluate_rules_reserving_deny_covering(&ctx, rules, allow, &mut budget);
        coverage.deny
    });
    found.retain(|p| hard_deny_in(ctx.preset, &p.outcome).is_some());
    (found, deny)
}

/// P2 with its `cd`s followed, for the commands behind the first of them in
/// each shell, then their `key=value` words and `dev`'s checks of what they
/// write, as in the first reading. What is found goes to `found`, whatever
/// it is. Gives the call's targets: the first reading's, and this one's for
/// the words it had no folder for, so a scoped Deny rule sees them all.
#[allow(clippy::too_many_arguments)]
fn targets_behind_cd(
    ctx: &RuleEvalContext<'_>,
    p1_parens: bool,
    start_cwd: &[u8],
    protected: &ProtectedSet,
    (resolver, expander): (&dyn PathResolver, &P2Expand<'_>),
    mut targets: Vec<Target>,
    fs_caps: &mut FsCaps,
    budget: &mut ComputeBudget,
    found: &mut Vec<PartResult>,
) -> Result<Vec<Target>, Exhausted> {
    let (units, effects) = (ctx.units, ctx.effects);
    let behind = resolve_command_targets_with_unread(
        units, effects, false, p1_parens, start_cwd, protected, resolver, fs_caps, budget,
    )?;
    *found = behind.outcomes;
    // the units it read: the others are the first reading's
    let (cwds, last_known) = (&behind.unit_cwds, &behind.unit_last_known_cwds);
    budget.charge((cwds.len() + last_known.len() + units.len()) as u64 + 1)?;
    budget.charge_alloc(units.len())?;
    let mut read = vec![false; units.len()];
    for (unit, ..) in cwds.iter().chain(last_known) {
        read[unit.0] = true;
    }

    let (mut value_paths, mut value_targets) = (Vec::new(), Vec::new());
    resolve_kv_hard_deny_aliases(
        (units, Some(&read)),
        effects,
        cwds,
        last_known,
        (&behind.targets, &behind.last_known_targets),
        start_cwd,
        protected,
        resolver,
        fs_caps,
        budget,
        found,
        // it only asks, as the call does
        &mut false,
        &mut value_paths,
        &mut value_targets,
    )?;
    let mut hooks = command_hooks(
        (units, None, Some(&read)),
        effects,
        &behind.targets,
        &behind.last_known_targets,
        &value_paths,
        (cwds, last_known),
        budget,
    );
    hooks.expand = Some(expander);

    // Only for the units read here: a word in front of the first `cd` that
    // has no folder is still a target no scope covers.
    let n = targets.len() + behind.targets.len() + value_targets.len();
    budget.charge(n as u64 + 1)?;
    budget.charge_alloc(n * std::mem::size_of::<Target>())?;
    targets.retain(|t| {
        let unknown = matches!(
            t.resolution,
            TargetResolution::Unread(UnreadReason::UnknownCwd)
        );
        let unit = match &t.origin {
            TargetOrigin::Operand { unit, .. }
            | TargetOrigin::Redirect { unit, .. }
            | TargetOrigin::ImplicitCwd { unit: Some(unit) } => unit.0,
            _ => return true,
        };
        !(unknown && read[unit])
    });
    targets.extend(behind.targets);
    targets.append(&mut value_targets);
    // (when it runs out, the Deny rules have their reserve)
    let _ = dev::check_command(
        &[],
        &ctx.best_effort.units,
        start_cwd,
        ctx.check.kind,
        protected,
        &hooks,
        budget,
        found,
    );
    Ok(targets)
}

/// The rev 4 facts the restored `dev` matching keeps (P5 rounds 4 and 5;
/// review 3, findings 2–4; review 4, findings 3–6), from the exact model's
/// units, P3's operand roles and P2's targets, per unit and per argv word
/// (`dev::Hooks`). Charged as built (§8); on exhaustion what was built so
/// far is returned (the pass then stops on the spent budget).
///
/// D-207 (M1-52 round 9, findings 1 and 2): also per unit, P2's cwds (its
/// real cwd, or the last known one at an unknown cwd: `cwds`) and its
/// redirect targets' canonical paths (`dev::UnitPaths`), and each glob
/// operand's established matches at the last known cwd, so `dev`'s
/// `disk-wipe` and `recursive-delete-outside-cwd` checks see what P2
/// resolved.
///
/// M1-52 round 17: each unit with an origin (`ParsedCommandUnits::origins`,
/// indexed like `units`) goes to `Hooks::by_origin`, whole; every unit's
/// additive facts merge into `Hooks::by_eff` by its effective argv. D-209
/// (round 18): `origins` is `None` on a line P1 didn't read in full, and
/// then `Hooks::by_origin` stays empty. With `read`, only the units it
/// marks have hooks.
#[allow(clippy::type_complexity)]
fn command_hooks(
    (units, origins, read): (
        &[CommandUnit],
        Option<&[Option<crate::policy::model::UnitOrigin>]>,
        Option<&[bool]>,
    ),
    effects: &[ToolEffects],
    targets: &[Target],
    last_known_targets: &[Target],
    value_paths: &[(UnitIndex, usize, dev::ValueKey, Vec<u8>)],
    cwds: (
        &[(UnitIndex, Vec<u8>, Vec<u8>)],
        &[(UnitIndex, Vec<u8>, Vec<u8>)],
    ),
    budget: &mut ComputeBudget,
) -> dev::Hooks<'static> {
    use crate::policy::model::ValueRole;
    let mut hooks = dev::Hooks::default();
    let word_string = |w: &crate::policy::model::Word, budget: &mut ComputeBudget| {
        let b = w.literal_bytes();
        budget
            .charge(b.len().max(1) as u64)
            .and_then(|()| budget.charge_alloc(b.len() + 48))
            .ok()
            .map(|()| String::from_utf8_lossy(b).into_owned())
    };
    let path_of = |b: &[u8], budget: &mut ComputeBudget| {
        budget
            .charge_alloc(b.len() + 32)
            .ok()
            .map(|()| std::path::PathBuf::from(&*String::from_utf8_lossy(b)))
    };
    // each unit's argv as text and its words' facts, in `units` order
    let mut built: Vec<(Vec<String>, Vec<dev::WordHook>)> = Vec::new();
    // per unit: its origin (round 17), only on a line read in full (D-209)
    let mut unit_origins: Vec<Option<crate::policy::model::UnitOrigin>> = Vec::new();
    let origin_slot = origins.map_or(0, |_| {
        std::mem::size_of::<Option<crate::policy::model::UnitOrigin>>()
    });
    // per unit: the §4 wrapper words P1 stripped from its front, as text,
    // and their hooks (quoting and `~` reading only)
    let mut wrapped: Vec<(Vec<String>, Vec<dev::WordHook>)> = Vec::new();
    // per unit and word: no unquoted `$` or backtick (P2 reads it as written)
    let mut plain: Vec<Vec<bool>> = Vec::new();
    let mut at: HashMap<UnitIndex, usize> = HashMap::new();
    for (u, e) in units.iter().zip(effects) {
        if read.is_some_and(|read| !read[u.index.0]) {
            continue;
        }
        if budget
            .charge_alloc(
                u.argv.len() * (std::mem::size_of::<dev::WordHook>() + 25) + 96 + origin_slot,
            )
            .is_err()
        {
            return hooks;
        }
        let mut argv = Vec::with_capacity(u.argv.len());
        let mut words = Vec::with_capacity(u.argv.len());
        let mut word_plain = Vec::with_capacity(u.argv.len());
        for (k, w) in u.argv.iter().enumerate() {
            let Some(s) = word_string(w, budget) else {
                return hooks;
            };
            // §11 item 9: pattern, text, ref and member operands, and a
            // flag P3 knows (its attached value, if any, is not a path: an
            // attached path value has the role `Path`; review 4, finding 4)
            let non_path_value = |r: ValueRole| {
                matches!(
                    r,
                    ValueRole::Pattern
                        | ValueRole::ArchiveMember
                        | ValueRole::Ref
                        | ValueRole::Text
                )
            };
            // (D-210: whether the word is a pattern, for the raw-text
            // matcher on a call read in full)
            let mut pattern = false;
            let non_path = k > 0
                && match e.roles.get(k) {
                    Some(OperandRole::Pattern) => {
                        pattern = true;
                        true
                    }
                    Some(OperandRole::ArchiveMember | OperandRole::Ref | OperandRole::Text) => true,
                    Some(OperandRole::FlagValue(r)) => {
                        pattern = *r == ValueRole::Pattern;
                        non_path_value(*r)
                    }
                    // a flag word: only when the value attached to it has a
                    // non-path role in P3's table (`-e.npmrc`), not a
                    // destination, program file or code (`cp -t/h/u/.ssh`),
                    // and not a cluster of flags with no value
                    Some(OperandRole::Flag) => {
                        match attached_value_role(e.tool_name, w.literal_bytes(), budget) {
                            Ok(r) => {
                                pattern = r == Some(ValueRole::Pattern);
                                r.is_some_and(non_path_value)
                            }
                            Err(()) => return hooks,
                        }
                    }
                    _ => false,
                };
            if pattern && origins.is_some() {
                // charged as copied, the slot too
                if budget.charge(s.len() as u64 + 1).is_err()
                    || budget
                        .charge_alloc(s.len() + 2 * std::mem::size_of::<String>())
                        .is_err()
                {
                    return hooks;
                }
                hooks.pattern_words.push(s.clone());
            }
            // §3 provenance per byte: anything but an unquoted byte was
            // written quoted, escaped, or produced by expansion (literal)
            if budget.charge(w.len().max(1) as u64).is_err()
                || budget.charge_alloc(w.len() + 24).is_err()
            {
                return hooks;
            }
            let quoted: Vec<bool> = w
                .provenance()
                .iter()
                .map(|&p| p != crate::policy::model::ByteProvenance::Unquoted)
                .collect();
            // P2 reads the word as written only when no `$` or backtick is
            // live: unquoted, or inside double quotes, where the shell still
            // expands it (`"$HOME"`; review 6, finding 2)
            word_plain.push(
                !w.literal_bytes()
                    .iter()
                    .zip(w.provenance())
                    .any(|(&b, &p)| {
                        matches!(b, b'$' | b'`')
                            && matches!(
                                p,
                                crate::policy::model::ByteProvenance::Unquoted
                                    | crate::policy::model::ByteProvenance::DoubleQuoted
                            )
                    }),
            );
            argv.push(s);
            words.push(dev::WordHook {
                non_path,
                quoted,
                // §3: P1's reading of a leading unquoted `~` (M1-52 B1)
                tilde_literal: w.has_literal_unquoted_tilde(),
                ..dev::WordHook::default()
            });
        }
        // the §4 wrapper words P1 stripped, as text (round 12, finding 2),
        // with their own quoting and `~` reading (round 13, finding 3:
        // `''~/env rm -rf ''~/env`), each charged as it is made
        if budget.charge(u.removed_wrappers.len() as u64 + 1).is_err() {
            return hooks;
        }
        let n_pre: usize = u.removed_wrappers.iter().map(|r| r.words.len()).sum();
        if budget
            .charge_alloc(
                n_pre * (std::mem::size_of::<String>() + std::mem::size_of::<dev::WordHook>()) + 48,
            )
            .is_err()
        {
            return hooks;
        }
        let mut pre = Vec::with_capacity(n_pre);
        let mut pre_hooks = Vec::with_capacity(n_pre);
        for w in u.removed_wrappers.iter().flat_map(|r| r.words.iter()) {
            let Some(s) = word_string(w, budget) else {
                return hooks;
            };
            if budget.charge(w.len().max(1) as u64).is_err()
                || budget.charge_alloc(w.len() + 24).is_err()
            {
                return hooks;
            }
            let quoted: Vec<bool> = w
                .provenance()
                .iter()
                .map(|&p| p != crate::policy::model::ByteProvenance::Unquoted)
                .collect();
            pre.push(s);
            pre_hooks.push(dev::WordHook {
                quoted,
                tilde_literal: w.has_literal_unquoted_tilde(),
                ..dev::WordHook::default()
            });
        }
        at.insert(u.index, built.len());
        built.push((argv, words));
        plain.push(word_plain);
        if let Some(origins) = origins {
            unit_origins.push(origins.get(u.index.0).copied().flatten());
        }
        wrapped.push((pre, pre_hooks));
    }
    // per unit, in `built`'s order: P2's facts for the unit as a whole
    // (D-207), charged before they are made
    if budget
        .charge_alloc(built.len() * std::mem::size_of::<dev::UnitPaths>() + 16)
        .is_err()
    {
        return hooks;
    }
    let mut unit_paths: Vec<dev::UnitPaths> = vec![dev::UnitPaths::default(); built.len()];
    // P2's cwd for each unit when it knows it, and its last known cwd when
    // it doesn't (D-206), the real folder (`c`)
    for (unit, c, _) in cwds.0.iter().chain(cwds.1) {
        if budget.charge(c.len() as u64 + 1).is_err() {
            return hooks;
        }
        let Some(u) = at.get(unit).and_then(|&i| unit_paths.get_mut(i)) else {
            continue;
        };
        let Some(p) = path_of(c, budget) else {
            return hooks;
        };
        // each once (round 10, finding 3)
        u.cwds.insert(p);
    }
    // §5: P2's canonical paths for operand words, and its established glob
    // matches (not the literal no-match fallback, which still spells the
    // glob characters). Then a word's canonical paths and glob matches at
    // its unit's last known cwd (D-206; D-207 for the matches): `dev`'s
    // checks only add hard denies, so another path for the word can only
    // add a hit found there. A write redirect's canonical path goes to the
    // call's set (D-207, round 13 finding 1), here or at the last known cwd.
    let n_known = targets.len();
    for (n, t) in targets.iter().chain(last_known_targets).enumerate() {
        let at_last_known = n >= n_known;
        if let TargetOrigin::Redirect { .. } = &t.origin {
            // Round 13, finding 1: P2's resolved write redirects, over the
            // whole call, not matched to a `dev` unit by argv text (P1 and
            // `dev` split and unwrap units differently: `X=1 echo hi > f`,
            // `(echo hi) > f`, `echo $(true) > f`). A write to a device is a
            // disk-wipe whatever the command, so `dev` checks the set once.
            // Read redirects (`< f`) never enter it. Each path once, in a
            // hash set (round 14, finding 2): the text's decoding and the
            // lookup's hashing charged first, and only for a new path its
            // insert's hashing and its copy, before it is made. Round 15,
            // finding 3: text that isn't UTF-8 is decoded into a new string
            // of up to 3 bytes per byte, charged first; the hashing is
            // charged on the decoded text; and a decoded string becomes the
            // path without a second copy.
            if t.access != AccessMode::Write {
                continue;
            }
            let TargetResolution::Resolved { canonical, .. } = &t.resolution else {
                continue;
            };
            if budget.charge(canonical.len() as u64 + 1).is_err() {
                return hooks;
            }
            // Round 17, finding 5: the decode of text that isn't UTF-8 is
            // charged in full first, compute and allocation (up to 3 bytes
            // per byte each), and done in one pass into a string of that
            // capacity, with no other scan of the text.
            let s: std::borrow::Cow<'_, str> = match std::str::from_utf8(canonical) {
                Ok(s) => std::borrow::Cow::Borrowed(s),
                Err(_) => {
                    let n = canonical.len().saturating_mul(3);
                    if budget.charge(n as u64 + 1).is_err() || budget.charge_alloc(n).is_err() {
                        return hooks;
                    }
                    let mut d = String::with_capacity(n);
                    for chunk in canonical.utf8_chunks() {
                        d.push_str(chunk.valid());
                        if !chunk.invalid().is_empty() {
                            d.push(char::REPLACEMENT_CHARACTER);
                        }
                    }
                    std::borrow::Cow::Owned(d)
                }
            };
            if budget.charge(s.len() as u64 + 1).is_err() {
                return hooks;
            }
            if !hooks
                .write_redirect_paths
                .contains(std::path::Path::new(&*s))
            {
                let copy = match &s {
                    std::borrow::Cow::Borrowed(b) => b.len(),
                    std::borrow::Cow::Owned(_) => 0,
                };
                if budget.charge(s.len() as u64 + 1).is_err()
                    || budget.charge_alloc(copy + 96).is_err()
                {
                    return hooks;
                }
                hooks
                    .write_redirect_paths
                    .insert(std::path::PathBuf::from(s.into_owned()));
            }
            continue;
        }
        let (unit, k, is_match, variant_only) = match &t.origin {
            TargetOrigin::Operand { unit, argv_index } => (*unit, *argv_index, false, false),
            TargetOrigin::ExpandedFrom {
                source: PartId::Operand { unit, argv_index },
                variant_only,
            } => (*unit, *argv_index, true, *variant_only),
            _ => continue,
        };
        // P2 expanded this word as a glob and read it as the shell does (no
        // unquoted `$` or backtick, which it takes literally; `plain`): its
        // matches are P2's answer. Not for matches at the last known cwd,
        // which only add to the word's matches (`dev` still expands it at
        // its own cwd).
        if is_match
            && !at_last_known
            && let Some(&i) = at.get(&unit)
            && plain.get(i).and_then(|p| p.get(k)).copied() == Some(true)
            && let Some(h) = built.get_mut(i).and_then(|(_, words)| words.get_mut(k))
        {
            h.expanded = true;
        }
        let TargetResolution::Resolved { canonical, .. } = &t.resolution else {
            continue;
        };
        if variant_only {
            continue;
        }
        if budget.charge(canonical.len() as u64 + 1).is_err() {
            return hooks;
        }
        // only a glob's literal fallback (no match: `spelled` unset) whose
        // path still holds a glob character is dropped; a real match stays
        // whatever bytes its path holds (`$HOME/store[1]/d`; M1-52 round
        // 24, Neon round 23, finding 2)
        if is_match
            && t.spelled.is_none()
            && canonical.iter().any(|b| matches!(b, b'*' | b'?' | b'['))
        {
            continue;
        }
        let Some((argv, words)) = at.get(&unit).and_then(|&i| built.get_mut(i)) else {
            continue;
        };
        let (Some(s), Some(h)) = (argv.get(k), words.get_mut(k)) else {
            continue;
        };
        let Some(p) = path_of(canonical, budget) else {
            return hooks;
        };
        if is_match {
            h.matches.push(p);
        } else {
            // by spelling for the call, each path once (round 10
            // verification: 240 units of one argv made 240 copies)
            if by_word_insert(&mut hooks.by_word, s, &p, budget).is_err() {
                return hooks;
            }
            h.canonical.push(p);
        }
    }
    // §5 (M1-52 B2): P2's canonical paths for the value of a `key=value`
    // word, resolved at the unit's cwd (`resolve_kv_hard_deny_aliases`), by
    // argv position and by the key it was read under (round 11, findings 1
    // and 4). `dev` reads `of` values (`dd`) and flag values (a writer's
    // `--output=`); any other key's value is checked by P2's records only.
    for (unit, k, key, canonical) in value_paths {
        if *key == dev::ValueKey::Other {
            continue;
        }
        if budget.charge(canonical.len() as u64 + 1).is_err() {
            return hooks;
        }
        let Some(h) = at
            .get(unit)
            .and_then(|&i| built.get_mut(i))
            .and_then(|(_, words)| words.get_mut(*k))
        else {
            continue;
        };
        let Some(p) = path_of(canonical, budget) else {
            return hooks;
        };
        match key {
            dev::ValueKey::Of => h.value_of.push(p),
            _ => h.value_flag.push(p),
        }
    }
    // Round 11, finding 2: a word identical to an earlier one of its unit
    // (same text, quoting, `~` reading and role) that P2 recorded nothing
    // for (it expands a repeated glob operand once) stands for that one:
    // `dev` reads the first's facts, `expanded` and matches included, by
    // index, not a copy. Each word's hashing is charged first. Round 12,
    // finding 3: only P2's own facts count as recorded (not the values
    // `literal_kv` adds to a repeat: `cat of=a* of=a*`), and only a recorded
    // word is one a later word stands for, so an earlier unrecorded word
    // never hides a later recorded one (`cat -* -- -* -*`).
    for ((argv, words), word_plain) in built.iter_mut().zip(&plain) {
        let mut first: HashMap<(&str, &[bool], bool, bool, bool), usize> = HashMap::new();
        let mut repeats: Vec<(usize, usize)> = Vec::new();
        for (k, (s, h)) in argv.iter().zip(words.iter()).enumerate().skip(1) {
            if budget
                .charge((s.len() + h.quoted.len()) as u64 + 1)
                .and_then(|()| budget.charge_alloc(96))
                .is_err()
            {
                return hooks;
            }
            let key = (
                s.as_str(),
                h.quoted.as_slice(),
                h.tilde_literal,
                h.non_path,
                word_plain.get(k).copied().unwrap_or(false),
            );
            let p2_recorded = h.expanded || !h.canonical.is_empty() || !h.matches.is_empty();
            if p2_recorded {
                first.entry(key).or_insert(k);
            } else if let Some(&j) = first.get(&key) {
                repeats.push((k, j));
            }
        }
        drop(first);
        for (k, j) in repeats {
            if let Some(h) = words.get_mut(k) {
                h.same_as = Some(j);
            }
        }
    }
    // M1-52 round 17: a `dev` unit takes the facts that may remove a hit
    // only from the exact unit at its origin (`Hooks::by_origin`), never by
    // argv text and occurrence counts (round 16, finding 1). Each unit:
    //
    // - merges into `Hooks::by_eff`, by its effective argv (`same_as` as P1
    //   made it), only the facts that add hard denies (`WordHook::additive`:
    //   P2's paths for each word and `same_as`) and its cwds (finding 2:
    //   `find -delete`'s implicit `.`), for a `dev` unit no exact unit is
    //   matched to. `push_with` charges what it copies: the first unit of an
    //   argv is copied, a later one adds only its new paths (review 6,
    //   finding 7; round 10 verification). The key is hashed (charged) at
    //   each lookup and copied (charged) only when new.
    // - with an origin, moves in whole to `Hooks::by_origin`: its argv as
    //   written, the §4 wrapper words P1 stripped first (round 12, finding
    //   2), with hooks for those (their quoting and `~` reading, no paths)
    //   so positions line up (`same_as` moved with them). The longer lists
    //   are charged first and reserved exactly (round 14, finding 3).
    //
    // `Hooks::wrapped_by_eff` and its `spelled_otherwise` gate (rounds 14
    // and 15) are gone: any unit not matched by origin borrows only
    // additive facts. D-209 (round 18): with no origins (a line P1 didn't
    // read in full) nothing goes to `Hooks::by_origin`.
    let mut clashed: HashSet<crate::policy::model::UnitOrigin> = HashSet::new();
    for (k, (((argv, words), paths), (pre, pre_hooks))) in
        built.into_iter().zip(unit_paths).zip(wrapped).enumerate()
    {
        // the key's length, then its hashing (round 17, finding 5: one
        // lookup on a hit, the entry on a miss)
        if budget.charge(argv.len() as u64 + 1).is_err() {
            return hooks;
        }
        let key: usize = argv.iter().map(|s| s.len() + 1).sum();
        if budget.charge(key as u64 + 1).is_err() {
            return hooks;
        }
        let merged = if let Some(merge) = hooks.by_eff.get_mut(argv.as_slice()) {
            merge.push_with(&words, &paths, budget)
        } else {
            // the insert's hashing and the key's copy
            if budget
                .charge(key as u64 + 1)
                .and_then(|()| {
                    budget.charge_alloc(
                        key + argv.len() * std::mem::size_of::<String>()
                            + std::mem::size_of::<(Vec<String>, dev::UnitHooks)>()
                            + 32,
                    )
                })
                .is_err()
            {
                return hooks;
            }
            hooks
                .by_eff
                .entry(argv.clone())
                .or_default()
                .push_with(&words, &paths, budget)
        };
        if !merged {
            return hooks;
        }
        let Some(origin) = unit_origins.get(k).copied().flatten() else {
            continue;
        };
        let n = pre.len();
        // the entry, and its key's hashing (a fixed-size key)
        if budget
            .charge(16)
            .and_then(|()| {
                budget.charge_alloc(
                    std::mem::size_of::<(crate::policy::model::UnitOrigin, dev::ExactUnit)>() + 32,
                )
            })
            .is_err()
        {
            return hooks;
        }
        let (full, full_words) = if n == 0 {
            (argv, words)
        } else {
            if budget
                .charge((n + argv.len()) as u64 + 1)
                .and_then(|()| {
                    budget.charge_alloc(
                        (n + argv.len())
                            * (std::mem::size_of::<String>()
                                + std::mem::size_of::<dev::WordHook>()),
                    )
                })
                .is_err()
            {
                return hooks;
            }
            let mut full = pre;
            full.reserve_exact(argv.len());
            full.extend(argv);
            let mut full_words = pre_hooks;
            full_words.reserve_exact(words.len());
            full_words.extend(words.into_iter().map(|mut h| {
                h.same_as = h.same_as.map(|s| s + n);
                h
            }));
            (full, full_words)
        };
        // two units at one origin can't be told apart: neither is matched
        // (none is expected: two commands never start at one byte)
        if clashed.contains(&origin) {
            continue;
        }
        if hooks.by_origin.remove(&origin).is_some() {
            if budget
                .charge_alloc(std::mem::size_of::<crate::policy::model::UnitOrigin>() + 16)
                .is_err()
            {
                return hooks;
            }
            clashed.insert(origin);
            continue;
        }
        hooks.by_origin.insert(
            origin,
            dev::ExactUnit {
                argv: full,
                words: full_words,
                paths,
            },
        );
    }
    hooks
}

/// Adds P2's canonical path `p` of operand spelling `s` to the call's
/// `Hooks::by_word`, once: a set per spelling, the key's and the path's
/// hashing charged before the lookup, and a copy (with its allocation) only
/// when the path or the key is new (round 11, finding 5: a scan of every
/// earlier path per insert was quadratic in the paths of one spelling).
fn by_word_insert(
    by_word: &mut HashMap<String, HashSet<std::path::PathBuf>>,
    s: &str,
    p: &std::path::Path,
    budget: &mut ComputeBudget,
) -> Result<(), Exhausted> {
    budget.charge((s.len() + p.as_os_str().len()) as u64 + 1)?;
    match by_word.get_mut(s) {
        Some(set) => {
            if !set.contains(p) {
                budget.charge_alloc(p.as_os_str().len() + 64)?;
                set.insert(p.to_path_buf());
            }
        }
        None => {
            budget.charge_alloc(s.len() + p.as_os_str().len() + 128)?;
            by_word.insert(s.to_string(), std::iter::once(p.to_path_buf()).collect());
        }
    }
    Ok(())
}

/// P2's glob expansion on the call's resolver and caps, for the best-effort
/// pass's globs that the exact model has no reading of (review 4, finding
/// 6): `dev`'s gate expanded those on disk (`expand_glob`) before
/// `in_trees`. The pattern is the absolute path `dev` resolved, read as an
/// unquoted glob; only established matches come back, never the literal
/// no-match fallback. Charged through P2 (§8).
struct P2Expand<'r> {
    resolver: &'r dyn PathResolver,
    caps: std::cell::RefCell<FsCaps>,
    /// The globs already expanded, by pattern: `dev` reads one word in
    /// several ways, and a repeat must not spend the caps again.
    globs: std::cell::RefCell<std::collections::HashMap<Vec<u8>, Vec<std::path::PathBuf>>>,
    home: &'r [u8],
}

impl dev::GlobExpand for P2Expand<'_> {
    fn matches(&self, pattern: &std::path::Path, m: &mut ComputeBudget) -> Vec<std::path::PathBuf> {
        use crate::policy::model::{ByteProvenance, Word};
        let raw = pattern.as_os_str().as_encoded_bytes();
        if m.charge(raw.len() as u64 + 1).is_err() || m.charge_alloc(2 * raw.len() + 64).is_err() {
            return vec![];
        }
        // A backslash before a glob-special character is the escape the
        // best-effort pass writes for a character that was quoted
        // (`dev::glob_reading`): that character is read literally (review
        // 5, findings 2 and 3); every other byte is unquoted.
        let mut word = Word::new();
        let mut i = 0;
        while i < raw.len() {
            let b = raw[i];
            if b == b'\\'
                && let Some(&next) = raw.get(i + 1)
                && matches!(next, b'*' | b'?' | b'[' | b']' | b'-' | b'!' | b'^' | b'\\')
            {
                word.push(next, ByteProvenance::Escaped);
                i += 2;
            } else {
                word.push(b, ByteProvenance::Unquoted);
                i += 1;
            }
        }
        let globbed = word.has_unquoted_glob();
        if globbed && let Some(found) = self.globs.borrow().get(raw) {
            let bytes: usize = found.iter().map(|p| p.as_os_str().len() + 32).sum();
            if m.charge(found.len() as u64 + 1).is_err() || m.charge_alloc(bytes).is_err() {
                return vec![];
            }
            return found.clone();
        }
        let mut caps = self.caps.borrow_mut();
        let Ok(exp) = crate::policy::v4::paths::expand_shell_glob(
            &word,
            b"/",
            self.home,
            PartId::WholeCall,
            AccessMode::Read,
            self.resolver,
            &mut caps,
            m,
        ) else {
            return vec![];
        };
        // M1-52 round 24 (Neon round 23, finding 2): only a glob's literal
        // fallback (no match: `spelled` unset) is dropped; a real match, or
        // a literal word's own path, stays whatever bytes its canonical
        // path holds (`$HOME/store[1]`)
        let mut out = vec![];
        for t in exp.exact_matches {
            if globbed && t.spelled.is_none() {
                continue;
            }
            let TargetResolution::Resolved { canonical, .. } = t.resolution else {
                continue;
            };
            if m.charge_alloc(canonical.len() + 32).is_err() {
                return vec![];
            }
            out.push(std::path::PathBuf::from(&*String::from_utf8_lossy(
                &canonical,
            )));
        }
        if globbed {
            let bytes: usize = out.iter().map(|p| p.as_os_str().len() + 32).sum();
            if m.charge_alloc(bytes + raw.len() + 64).is_ok() {
                self.globs.borrow_mut().insert(raw.to_vec(), out.clone());
            }
        }
        out
    }
}

/// The role P3's table gives the value attached to flag word `word` of
/// `tool` (`--name=value`, or the rest of a short cluster after its first
/// value-taking letter: `-ie.npmrc`), as P3 reads the word (review 4,
/// finding 4). `Ok(None)` when the word carries no value or the table has
/// no entry for it; `Err` once the budget is spent.
fn attached_value_role(
    tool: Option<&'static str>,
    word: &[u8],
    budget: &mut ComputeBudget,
) -> Result<Option<crate::policy::model::ValueRole>, ()> {
    use crate::policy::tools::FlagKind;
    let Some(spec) = tool.and_then(tools::lookup) else {
        return Ok(None);
    };
    let flags = spec.flags();
    // each letter or the name is looked up once in the table
    budget
        .charge((word.len().saturating_mul(flags.len() + 1)).max(1) as u64)
        .map_err(|_| ())?;
    let Ok(s) = std::str::from_utf8(word) else {
        return Ok(None);
    };
    if let Some(rest) = s.strip_prefix("--") {
        let Some((name, _)) = rest.split_once('=') else {
            return Ok(None);
        };
        return Ok(match tools::flag_long(flags, name).map(|f| f.kind) {
            Some(FlagKind::Value(r)) => Some(r),
            _ => None,
        });
    }
    let Some(rest) = s.strip_prefix('-') else {
        return Ok(None);
    };
    for (i, c) in rest.char_indices() {
        match tools::flag_short(flags, c).map(|f| f.kind) {
            Some(FlagKind::Value(r)) => {
                return Ok((i + c.len_utf8() < rest.len()).then_some(r));
            }
            Some(FlagKind::Bool | FlagKind::Optional) => {}
            None => return Ok(None),
        }
    }
    Ok(None)
}

use crate::policy::v4::tools::options;

/// Resolves the value of each `key=value` / `--flag=value` path operand of
/// the modeled units at the unit's working directory, as P2 recorded it
/// (`ResolvedCallPaths::unit_cwds`; §5, M1-52 B2), keeps its hits and
/// path doubts in `outcomes`, collects the values' canonical paths in
/// `value_paths` as `(unit, argv index, key kind, canonical)` for `dev`'s
/// checks, and the resolved value targets in `value_targets` for the rules'
/// path scopes and path globs (§7; round 2, finding 5). An unquoted glob
/// operand also gives the value of each of P2's established matches, split
/// at the match's first `=` as the shell spells it (round 11, finding 1).
///
/// The value is cut from its word with its provenance (§3), so a quoted `~`
/// right after `=` names an entry in the cwd, and `.`/`..` components are
/// followed as the filesystem resolves them. An unquoted `~` there is
/// outside the model (the lexer already marked the line Unread, §3 as
/// amended by D-176); it keeps the home reading so a hard-deny target is
/// still caught. A relative value of a unit whose cwd P2 doesn't know is
/// left alone: P2 already left the unit Unread. With `read`, only the units
/// it marks are looked at.
#[allow(clippy::too_many_arguments)]
fn resolve_kv_hard_deny_aliases<'a>(
    (units, read): (&'a [CommandUnit], Option<&[bool]>),
    effects: &[ToolEffects],
    unit_cwds: &'a [(UnitIndex, Vec<u8>, Vec<u8>)],
    unit_last_known_cwds: &'a [(UnitIndex, Vec<u8>, Vec<u8>)],
    globbed: (&'a [Target], &'a [Target]),
    start_cwd: &'a [u8],
    protected: &ProtectedSet,
    resolver: &dyn PathResolver,
    fs_caps: &mut FsCaps,
    budget: &mut ComputeBudget,
    outcomes: &mut Vec<PartResult>,
    multiply_linked_file: &mut bool,
    value_paths: &mut Vec<(UnitIndex, usize, dev::ValueKey, Vec<u8>)>,
    value_targets: &mut Vec<Target>,
) -> Result<(), Exhausted> {
    budget.charge(start_cwd.len().max(1) as u64)?;
    budget.charge((unit_cwds.len() + unit_last_known_cwds.len()) as u64 + 1)?;
    // One charged index of P2's cwds, built once, and one alias table for
    // the call (§8; M1-52 round 1, finding 7): no scan per operand. The
    // first record of a unit wins, as a linear `find` would. The same for
    // the last known cwds of units at an unknown one (D-206).
    budget.charge_alloc((unit_cwds.len() + unit_last_known_cwds.len()) * 48 + 128)?;
    let mut cwd_of: UnitCwdMap<'_> = std::collections::HashMap::with_capacity(unit_cwds.len());
    for (unit, c, w) in unit_cwds {
        cwd_of.entry(*unit).or_insert((c.as_slice(), w.as_slice()));
    }
    let mut last_known_of: UnitCwdMap<'_> =
        std::collections::HashMap::with_capacity(unit_last_known_cwds.len());
    for (unit, c, w) in unit_last_known_cwds {
        last_known_of
            .entry(*unit)
            .or_insert((c.as_slice(), w.as_slice()));
    }
    // P2's established glob matches of each operand, by (unit, argv
    // index), at the unit's cwd (`globbed.0`) or its last known one
    // (`globbed.1`): one charged index, built once (round 10, finding 2)
    let (at_cwd, at_last) = globbed;
    budget.charge((at_cwd.len() + at_last.len()) as u64 + 1)?;
    type Matches<'t> = Vec<(&'t Target, bool)>;
    let mut matches_of: std::collections::HashMap<(UnitIndex, usize), Matches<'_>> =
        std::collections::HashMap::new();
    for (n, t) in at_cwd.iter().chain(at_last).enumerate() {
        let TargetOrigin::ExpandedFrom {
            source: PartId::Operand { unit, argv_index },
            variant_only: false,
        } = &t.origin
        else {
            continue;
        };
        // an established match only (the no-match fallback has no
        // spelling: it is the word itself, read below as written)
        if t.spelled.is_none() {
            continue;
        }
        budget.charge_alloc(std::mem::size_of::<(&Target, bool)>() + 64)?;
        matches_of
            .entry((*unit, *argv_index))
            .or_default()
            .push((t, n >= at_cwd.len()));
    }
    let mut aliases = RootAliases::default();
    // The words whose attached values are read speculatively, after every
    // exact value of the call (M1-59 round 2, finding 6): the unit, the argv
    // index, and the spelling (the word itself, or one of P2's matches of
    // it, with the cwd it was expanded at).
    // (M1-59 round 3: small entries, the rare glob spellings kept apart,
    // so a long line of option clusters costs little of the budget)
    let mut speculative: Vec<Speculative> = Vec::new();
    let mut spellings: Vec<Spelling<'a>> = Vec::new();
    for (idx, u) in units.iter().enumerate() {
        if read.is_some_and(|read| !read[idx]) {
            continue;
        }
        let eff = effects.get(idx);
        // D-230: the unit's option reading, as P3 reads it (M1-59 round 2).
        // Below it is used only for a word that starts with `-` or for the
        // matches of a glob word: a unit with neither (`cat x`, listed by
        // D-233) is not read again (§8: no allocation for it)
        budget.charge(u.argv.len() as u64 + 1)?;
        let read = if u
            .argv
            .iter()
            .skip(1)
            .any(|w| w.literal_bytes().starts_with(b"-") || w.has_unquoted_glob())
        {
            options::read_words_of(&u.argv, budget)?
        } else {
            None
        };
        let tool_name = eff.and_then(|e| e.tool_name);
        // `of` opens for writing, and so does git's `--output` (M1-59 round
        // 2, finding 9), the program named in any case (round 3, finding 9:
        // D-231, `GIT` on a case-insensitive file system)
        let is_git = tool_name == Some("git")
            || u.argv.first().is_some_and(|c| {
                let c = c.literal_bytes();
                let base = c.rsplit(|&b| b == b'/').next().unwrap_or(c);
                base.eq_ignore_ascii_case(b"git")
            });
        for (argv_index, w) in u.argv.iter().enumerate().skip(1) {
            let role = eff
                .and_then(|e| e.roles.get(argv_index))
                .copied()
                .unwrap_or(OperandRole::Path);
            let path_role = matches!(
                role,
                OperandRole::Path
                    | OperandRole::DestinationRoot
                    | OperandRole::ProgramFile
                    | OperandRole::FlagValue(
                        crate::policy::model::ValueRole::Path
                            | crate::policy::model::ValueRole::DestinationRoot
                            | crate::policy::model::ValueRole::ProgramFile
                    )
            );
            let bytes = w.literal_bytes();
            // the `=` scan and the glob test each read the word once, charged
            // first (round 11, finding 5)
            budget.charge(2 * bytes.len() as u64 + 1)?;
            let globbed = w.has_unquoted_glob();
            let word_read = read.as_ref().and_then(|r| r.words.get(argv_index)).copied();
            let spec = word_read.and_then(|(_, s)| s);
            // M1-59 round 2 (D-230, findings 5 and 6): the value a listed
            // option holds inside this word (`-t<dir>`, `-cf<file>`,
            // `--output=<file>`) is read exactly, with the access its kind
            // says, and kept as a `key=value` value is (every record, its
            // target for the rules).
            let exact = match word_read {
                Some((
                    options::WordRead::Options {
                        attached: Some((at, v)),
                    },
                    _,
                )) => options::value_access(v).map(|a| (at, a)),
                _ => None,
            };
            if let Some((at, access)) = exact {
                exact_value(
                    u,
                    argv_index,
                    ValueSrc::Word(w),
                    at,
                    access,
                    ValueCwd::OfUnit((&cwd_of, &last_known_of), start_cwd),
                    &mut KvSink {
                        protected,
                        resolver,
                        fs_caps: &mut *fs_caps,
                        aliases: &mut aliases,
                        outcomes: &mut *outcomes,
                        multiply_linked_file: &mut *multiply_linked_file,
                        value_paths: &mut *value_paths,
                        value_targets: &mut *value_targets,
                    },
                    budget,
                )?;
            }
            if !path_role && role != OperandRole::Flag {
                continue;
            }
            if exact.is_none()
                && bytes.len() > 2
                && bytes[0] == b'-'
                && bytes[1] != b'-'
                && speculative_word(word_read, tool_name, bytes, budget)?
            {
                // M1 gate round 2, Neon finding 2: a short option's value
                // attached without `=` that no list reads (a tool without
                // one, an unlisted option): every place a value can start,
                // after the exact values (finding 6). Only a word that may
                // be a path or is a flag (M1-59 round 3, finding 11: a
                // `grep -e` pattern is not a path, D-210).
                push_vec_charged(
                    &mut speculative,
                    speculative_entry(idx, argv_index, None),
                    budget,
                )?;
            }
            let operand_access = eff
                .and_then(|e| e.operand_access.get(argv_index))
                .copied()
                .unwrap_or(AccessMode::ReadWrite);
            // any key but `of` and git's `--output` keeps the operand's access
            let access_of = |key: &[u8]| {
                if key == b"of" || (is_git && is_git_output_key(key)) {
                    AccessMode::Write
                } else {
                    operand_access
                }
            };
            if path_role
                && exact.is_none()
                && let Some(eq) = bytes.iter().position(|&b| b == b'=')
                && eq > 0
                && eq + 1 < bytes.len()
            {
                literal_kv(
                    u,
                    w,
                    argv_index,
                    eq,
                    access_of(&bytes[..eq]),
                    (&cwd_of, &last_known_of),
                    start_cwd,
                    &mut KvSink {
                        protected,
                        resolver,
                        fs_caps: &mut *fs_caps,
                        aliases: &mut aliases,
                        outcomes: &mut *outcomes,
                        multiply_linked_file: &mut *multiply_linked_file,
                        value_paths: &mut *value_paths,
                        value_targets: &mut *value_targets,
                    },
                    budget,
                )?;
            }
            // Round 10, finding 2, and round 11, findings 1 and 4 (§5 "Shell
            // globs"): the shell expands a globbed word whole, and the tool
            // then splits the expanded word at its first `=`, whatever the
            // pattern spelled: `dd of=dev*`, `dd of*`, `dd [o]f=devlink`, `dd
            // of=sub/../*` and `patch --output* a.patch` all can give a
            // value. So each of P2's established matches of an unquoted glob
            // operand, as the shell spells it in the argv (`Target::spelled`:
            // relative to the cwd it was expanded at, `.` and `..` kept),
            // is split at its first `=`; the key is the match's, and the
            // value is resolved literally at that cwd and kept as a literal
            // value is. The no-match fallback is the word itself, read above.
            // M1-59 round 2, findings 5 and 9: a flag word's matches too
            // (`git diff --output*`), and a match that is a short option
            // with an attached value (`cp -tslin*` matching `-tslink`) is
            // read as the word is: exactly under the tool's list, else
            // speculatively.
            if !globbed {
                continue;
            }
            let Some(ms) = matches_of.get(&(u.index, argv_index)) else {
                continue;
            };
            for &(t, last) in ms {
                let at = if last {
                    last_known_of.get(&u.index)
                } else {
                    cwd_of.get(&u.index)
                };
                let (Some(&(c, wc)), Some(spelled)) = (at, t.spelled.as_deref()) else {
                    continue;
                };
                budget.charge(spelled.len() as u64 + 1)?;
                if spelled.len() > 2 && spelled[0] == b'-' {
                    let read_match = match spec {
                        Some(s) => Some(options::read_token(s, spelled, &mut |_| {}, budget)?),
                        None => None,
                    };
                    if let Some(options::TokenRead::Options {
                        attached: Some((at, v)),
                        ..
                    }) = read_match
                        && let Some(access) = options::value_access(v)
                    {
                        exact_value(
                            u,
                            argv_index,
                            ValueSrc::Spelled(spelled),
                            at,
                            access,
                            ValueCwd::Fixed(c, wc, last),
                            &mut KvSink {
                                protected,
                                resolver,
                                fs_caps: &mut *fs_caps,
                                aliases: &mut aliases,
                                outcomes: &mut *outcomes,
                                multiply_linked_file: &mut *multiply_linked_file,
                                value_paths: &mut *value_paths,
                                value_targets: &mut *value_targets,
                            },
                            budget,
                        )?;
                        continue;
                    }
                    if spelled[1] != b'-'
                        && !matches!(read_match, Some(options::TokenRead::Options { .. }))
                        && (spec.is_some() || attached_may_be_path(tool_name, spelled, budget)?)
                    {
                        let at = spellings.len();
                        push_vec_charged(&mut spellings, (spelled, c, wc, last), budget)?;
                        push_vec_charged(
                            &mut speculative,
                            speculative_entry(idx, argv_index, Some(at)),
                            budget,
                        )?;
                    }
                }
                let Some(eq) = spelled.iter().position(|&b| b == b'=') else {
                    continue;
                };
                let (key, val) = (&spelled[..eq], &spelled[eq + 1..]);
                if key.is_empty() || val.is_empty() {
                    continue;
                }
                // the value's bytes and provenance, copied and filled, and
                // their allocation, charged first: a name the shell
                // produced, literal (no `~`, no glob)
                budget.charge(2 * val.len() as u64 + 1)?;
                budget.charge_alloc(val.len() * 2 + 64)?;
                let mut value = crate::policy::model::Word::derived(val.to_vec());
                value.set_tilde_literal(true);
                let target = resolve_word_target(
                    &value,
                    c,
                    wc,
                    &protected.home,
                    TargetOrigin::Operand {
                        unit: u.index,
                        argv_index,
                    },
                    access_of(key),
                    resolver,
                    fs_caps,
                    budget,
                )?;
                let mut sink = KvSink {
                    protected,
                    resolver,
                    fs_caps: &mut *fs_caps,
                    aliases: &mut aliases,
                    outcomes: &mut *outcomes,
                    multiply_linked_file: &mut *multiply_linked_file,
                    value_paths: &mut *value_paths,
                    value_targets: &mut *value_targets,
                };
                sink.record(
                    target,
                    last,
                    u.index,
                    argv_index,
                    dev::ValueKey::of_key(key),
                    budget,
                )?;
            }
        }
    }
    if speculative.is_empty() {
        return Ok(());
    }
    // M1-59 round 2, finding 6: the speculative readings run last, on their
    // own small budget and filesystem caps, carved out of the call's (at
    // most an eighth of what is left), so they never starve a check that
    // can find a HardDeny: every exact value above is read already, and
    // `dev`'s checks run on what is left. A hit they find stands (§8); once
    // their budget is spent, the word they were reading is Exhausted: the
    // line controls how much they cost, so it asks under FullAccess too
    // (§1 step 5, D-P003).
    // The call's budget is charged what the pass spent, after it (M1-59
    // round 3): never more than the cap, which is at most an eighth of what
    // is left, so the charge always fits.
    let units_cap = SPECULATIVE_UNITS.min(budget.remaining_units() / 8);
    let alloc_cap = SPECULATIVE_ALLOC.min(budget.remaining_alloc_bytes() / 8);
    let mut spec_budget = ComputeBudget::new(units_cap, alloc_cap);
    let mut spec_caps = FsCaps::new(
        SPECULATIVE_FS.0,
        SPECULATIVE_FS.1,
        SPECULATIVE_FS.2,
        SPECULATIVE_FS.3,
        SPECULATIVE_FS.4,
    );
    // The attached values already resolved, by cwd, access and text (one
    // charged cache for the pass): a repeat is not resolved again (M1 gate
    // round 2, finding 2).
    let mut seen_attached: AttachedSeen<'a> = std::collections::HashMap::new();
    let mut unfinished: Option<(UnitIndex, usize, ExhaustReason)> = None;
    for &(idx, argv_index, spelled) in &speculative {
        let (idx, argv_index) = (idx as usize, argv_index as usize);
        let spelled = spellings.get(spelled as usize).copied();
        let u = &units[idx];
        let access = effects
            .get(idx)
            .and_then(|e| e.operand_access.get(argv_index))
            .copied()
            .unwrap_or(AccessMode::ReadWrite);
        let (src, fixed) = match spelled {
            Some((s, c, wc, last)) => (ValueSrc::Spelled(s), Some((c, wc, last))),
            None => (ValueSrc::Word(&u.argv[argv_index]), None),
        };
        let done = attached_values(
            u,
            src,
            argv_index,
            access,
            (&cwd_of, &last_known_of),
            start_cwd,
            fixed,
            &mut seen_attached,
            &mut KvSink {
                protected,
                resolver,
                fs_caps: &mut spec_caps,
                aliases: &mut aliases,
                outcomes: &mut *outcomes,
                multiply_linked_file: &mut *multiply_linked_file,
                value_paths: &mut *value_paths,
                value_targets: &mut *value_targets,
            },
            &mut spec_budget,
        );
        if let Err(e) = done {
            unfinished = Some((u.index, argv_index, e.reason));
            break;
        }
        // the line's own words spent the pass's filesystem caps
        if spec_caps.padded() {
            unfinished = Some((u.index, argv_index, ExhaustReason::FilesystemCaps));
            break;
        }
    }
    budget.charge(units_cap - spec_budget.remaining_units())?;
    budget.charge_alloc(alloc_cap - spec_budget.remaining_alloc_bytes())?;
    if let Some((unit, argv_index, reason)) = unfinished {
        // the readings not made, on the call's budget
        push_charged(
            outcomes,
            PartResult {
                part: PartId::Operand { unit, argv_index },
                outcome: PartOutcome::Exhausted(reason),
            },
            budget,
        )?;
    }
    Ok(())
}

/// The speculative readings' budget and filesystem caps (entries read,
/// directory opens, stats, link reads, canonicalizations), at most: M1-59
/// round 2, finding 6. Running out asks in every setting, so an ordinary
/// `gcc` line with 26 options has to fit (about 620 KB and 1,300 stats).
const SPECULATIVE_UNITS: u64 = crate::policy::limits::COMPUTE_BUDGET_UNITS / 8;
const SPECULATIVE_ALLOC: usize = crate::policy::limits::COMPUTE_BUDGET_ALLOC_BYTES / 8;
const SPECULATIVE_FS: (usize, usize, usize, usize, usize) = (1_024, 256, 4_096, 512, 1_024);

/// A word read speculatively: its unit (by position), argv index, and the
/// spelling when it is one of P2's glob matches (with the cwd it was
/// expanded at: real, written, and whether it is the last known one).
/// As `(unit position, argv index, spelling index or u32::MAX)`.
type Speculative = (u32, u32, u32);

/// A glob match's spelling and the cwd it was expanded at.
type Spelling<'a> = (&'a [u8], &'a [u8], &'a [u8], bool);

/// A [`Speculative`] entry. A unit's position and an argv index fit in 32
/// bits: a command line is at most `MAX_BYTES` long.
fn speculative_entry(idx: usize, argv_index: usize, spelling: Option<usize>) -> Speculative {
    let small = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
    (
        small(idx),
        small(argv_index),
        spelling.map_or(u32::MAX, small),
    )
}

/// Where an attached value is cut from: the argv word (its provenance kept),
/// or a glob match's spelling (a name the shell produced: literal).
#[derive(Clone, Copy)]
enum ValueSrc<'a> {
    Word(&'a crate::policy::model::Word),
    Spelled(&'a [u8]),
}

impl<'a> ValueSrc<'a> {
    fn bytes(self) -> &'a [u8] {
        match self {
            Self::Word(w) => w.literal_bytes(),
            Self::Spelled(s) => s,
        }
    }

    /// The value from byte `from` on, as a word, charged first.
    fn value(
        self,
        from: usize,
        budget: &mut ComputeBudget,
    ) -> Result<crate::policy::model::Word, Exhausted> {
        match self {
            Self::Word(w) => crate::policy::v4::tools::slice_word_budgeted(w, from, budget),
            Self::Spelled(s) => {
                let val = &s[from..];
                budget.charge(2 * val.len() as u64 + 1)?;
                budget.charge_alloc(val.len() * 2 + 64)?;
                let mut value = crate::policy::model::Word::derived(val.to_vec());
                value.set_tilde_literal(true);
                Ok(value)
            }
        }
    }
}

/// Whether git's `key` is `--output` (or an abbreviation of at least
/// `--out`): M1-59 round 2, finding 9.
fn is_git_output_key(key: &[u8]) -> bool {
    key.strip_prefix(b"--")
        .is_some_and(|n| n.len() >= 3 && b"output".starts_with(n))
}

/// Whether short-option word `bytes` is read speculatively: a word of a
/// tool without a D-230 list that may carry a path ([`attached_may_be_path`]),
/// or a word a list can't read (an unlisted option, a `git` subcommand
/// without a list).
fn speculative_word(
    word_read: Option<(options::WordRead, Option<&'static tools::ModeledOptions>)>,
    tool: Option<&'static str>,
    bytes: &[u8],
    budget: &mut ComputeBudget,
) -> Result<bool, Exhausted> {
    match word_read {
        Some((options::WordRead::Unknown | options::WordRead::Unmodeled, _)) => Ok(true),
        Some(_) => Ok(false),
        None => attached_may_be_path(tool, bytes, budget),
    }
}

/// The cwd a value of unit `u` is resolved at, as `(real, written, at the
/// last known one)`: the unit's, else the start for an absolute value,
/// else its last known one (D-206); `None` when there is none.
fn word_cwd<'a>(
    u: &CommandUnit,
    val: &[u8],
    home_tilde: bool,
    cwds: (&UnitCwdMap<'a>, &UnitCwdMap<'a>),
    start_cwd: &'a [u8],
) -> Option<(&'a [u8], &'a [u8], bool)> {
    let (cwd_of, last_known_of) = cwds;
    match cwd_of.get(&u.index).copied() {
        Some((c, w)) => Some((c, w, false)),
        // an absolute value, or one read from the home (`--x=~/k`), needs
        // no cwd (M1-59 round 3, finding 5: as `literal_kv` reads it)
        None if val.starts_with(b"/") || home_tilde => Some((start_cwd, start_cwd, false)),
        None => last_known_of.get(&u.index).map(|&(c, w)| (c, w, true)),
    }
}

/// Where an exact value is resolved: at the cwd a glob match was expanded
/// at, or at its unit's ([`word_cwd`]).
enum ValueCwd<'m, 'a> {
    Fixed(&'a [u8], &'a [u8], bool),
    OfUnit((&'m UnitCwdMap<'a>, &'m UnitCwdMap<'a>), &'a [u8]),
}

/// Whether the value of word `w` from byte `at` on, right after its first
/// `=` (`--exclude-from=~/k`), starts with a `~` the shell expands: the
/// raw text decides, as [`literal_kv`] reads it (M1-59 round 3, finding 5).
fn value_home_tilde(w: &crate::policy::model::Word, at: usize) -> bool {
    use crate::policy::model::ByteProvenance;
    let bytes = w.literal_bytes();
    at > 0
        && bytes.iter().position(|&b| b == b'=') == Some(at - 1)
        && bytes.get(at) == Some(&b'~')
        && w.provenance().get(at - 1) == Some(&ByteProvenance::Unquoted)
        && w.provenance().get(at) == Some(&ByteProvenance::Unquoted)
        && w.eq_tilde()
}

/// One exact option value (M1-59 round 2, D-230): the value from byte `at`
/// of `src`, resolved at `cwd` with `access` and kept in `sink` with every
/// record, as a `key=value` value is ([`KvSink::record`]). A `~` right
/// after the word's first `=` is read as [`literal_kv`] reads it (round 3,
/// finding 5).
#[allow(clippy::too_many_arguments)]
fn exact_value(
    u: &CommandUnit,
    argv_index: usize,
    src: ValueSrc<'_>,
    at: usize,
    access: AccessMode,
    cwd: ValueCwd<'_, '_>,
    sink: &mut KvSink<'_>,
    budget: &mut ComputeBudget,
) -> Result<(), Exhausted> {
    if at >= src.bytes().len() {
        return Ok(());
    }
    let mut value = src.value(at, budget)?;
    let home_tilde = match src {
        ValueSrc::Word(w) => {
            let home = value_home_tilde(w, at);
            value.set_tilde_literal(!home);
            home
        }
        ValueSrc::Spelled(_) => false,
    };
    let found = match cwd {
        ValueCwd::Fixed(c, wc, last) => Some((c, wc, last)),
        ValueCwd::OfUnit(cwds, start) => word_cwd(u, &src.bytes()[at..], home_tilde, cwds, start),
    };
    let Some((c, wc, last)) = found else {
        return Ok(());
    };
    let target = resolve_word_target(
        &value,
        c,
        wc,
        &sink.protected.home,
        TargetOrigin::Operand {
            unit: u.index,
            argv_index,
        },
        access,
        sink.resolver,
        sink.fs_caps,
        budget,
    )?;
    sink.record(
        target,
        last,
        u.index,
        argv_index,
        dev::ValueKey::Flag,
        budget,
    )
}

/// Each unit's cwd as `(real, written)`, by unit
/// (`resolve_kv_hard_deny_aliases`).
type UnitCwdMap<'a> = std::collections::HashMap<UnitIndex, (&'a [u8], &'a [u8])>;

/// The value of the literal `key=value` operand `w` (argv word `argv_index`
/// of unit `u`, its first `=` at `eq`), resolved at the unit's cwd and kept
/// in `sink` (`resolve_kv_hard_deny_aliases`).
#[allow(clippy::too_many_arguments)]
fn literal_kv(
    u: &CommandUnit,
    w: &crate::policy::model::Word,
    argv_index: usize,
    eq: usize,
    access: AccessMode,
    cwds: (&UnitCwdMap<'_>, &UnitCwdMap<'_>),
    start_cwd: &[u8],
    sink: &mut KvSink<'_>,
    budget: &mut ComputeBudget,
) -> Result<(), Exhausted> {
    use crate::policy::model::ByteProvenance;
    let (cwd_of, last_known_of) = cwds;
    let bytes = w.literal_bytes();
    let key = &bytes[..eq];
    let val = &bytes[eq + 1..];
    // §3: the value with its own provenance. A `~` right after `=`
    // is literal unless it was written unquoted (then the home
    // reading, see above): never test the raw bytes.
    let mut value = crate::policy::v4::tools::slice_word_budgeted(w, eq + 1, budget)?;
    // The raw text decides (round 6, finding 2): the `=` written
    // unquoted and the `~` right after it in the raw text, not after
    // empty quotes (`of=''~/x`) or a quoted `=` (`'of='~/x`). The
    // first `=` being unquoted makes it the first unquoted one, the
    // one `Word::eq_tilde` speaks of.
    let home_tilde = val.first() == Some(&b'~')
        && w.provenance().get(eq) == Some(&ByteProvenance::Unquoted)
        && w.provenance().get(eq + 1) == Some(&ByteProvenance::Unquoted)
        && w.eq_tilde();
    value.set_tilde_literal(!home_tilde);
    // The working directory is P2's, recorded where it resolved
    // the unit (P5 round 4; review 3, finding 8; M1-52 B2). A unit
    // whose cwd P2 doesn't know (after `eval`, `source`, `.`, a `cd`
    // it can't follow) has none, and a relative value is then left
    // alone, as P2 leaves the unit Unread; but the shell may still
    // be in the last cwd P2 knew, so the value is also resolved
    // there, and only a hard-deny hit found there counts (D-206,
    // M1-52 round 8).
    let cwd = cwd_of.get(&u.index).copied();
    let mut at_last_known = false;
    let (cwd, written_cwd) = match cwd {
        Some(c) => c,
        None if val.starts_with(b"/") || value.starts_with_unquoted_tilde() => {
            (start_cwd, start_cwd)
        }
        None => match last_known_of.get(&u.index) {
            Some(&c) => {
                at_last_known = true;
                c
            }
            None => return Ok(()),
        },
    };
    let target = resolve_word_target(
        &value,
        cwd,
        written_cwd,
        &sink.protected.home,
        TargetOrigin::Operand {
            unit: u.index,
            argv_index,
        },
        access,
        sink.resolver,
        sink.fs_caps,
        budget,
    )?;
    sink.record(
        target,
        at_last_known,
        u.index,
        argv_index,
        dev::ValueKey::of_key(key),
        budget,
    )
}

/// Whether short-option word `word` of `tool` may carry a path attached
/// (M1 gate round 2, finding 2). A tool with an option table in P3
/// (`grep`, `rg`, `sed`, …) says it: only a value whose role is a path, a
/// destination or a program file (`grep -f.npmrc`, not `grep -e.npmrc`),
/// as `dev`'s hooks read the word. A tool without one (`cp`, `mv`, `tar`,
/// `du`, `sort`, an unknown tool) may take a value after any letter.
fn attached_may_be_path(
    tool: Option<&'static str>,
    word: &[u8],
    budget: &mut ComputeBudget,
) -> Result<bool, Exhausted> {
    use crate::policy::model::ValueRole;
    budget.charge(1)?;
    if tool
        .and_then(tools::lookup)
        .is_none_or(|s| s.flags().is_empty())
    {
        return Ok(true);
    }
    match attached_value_role(tool, word, budget) {
        Ok(r) => Ok(matches!(
            r,
            Some(ValueRole::Path | ValueRole::DestinationRoot | ValueRole::ProgramFile)
        )),
        // the budget ran out in the lookup: report it
        Err(()) => budget.charge(u64::MAX).map(|()| false),
    }
}

/// The most option letters an attached value may follow in one word, as
/// `dev`'s `raw_words_of` peels them (M1 gate round 2, finding 2).
const ATTACHED_MAX_LETTERS: usize = 64;

/// The longest attached value read speculatively: Linux's `PATH_MAX`
/// (4,096 bytes; Apple's is 1,024). A longer pathname fails with
/// `ENAMETOOLONG` before it names anything (M1-59 round 2, finding 6).
const ATTACHED_MAX_VALUE: usize = 4096;

/// M1 gate round 2, Neon finding 2: the values a short-option word `w`
/// (`-…`, not `--…`) may carry attached without `=`: `cp -t<dir>`,
/// `sort -o<file>`, `tar -cf<file>`, `du -X<file>`. Without the tool's
/// option arities (D-156), each place a value can start is read: after
/// each of the first 64 letters of the cluster, as long as every byte
/// before it is an option letter (ASCII alphanumeric), a leading `=` of
/// the value dropped, as `dev`'s `raw_words_of` peels a cluster. Each value
/// is resolved at the unit's cwd like a `key=value` value ([`literal_kv`],
/// a `~` in it literal, as the shell leaves it) with the word's access.
/// Only what can't come from an ordinary flag is kept: hard-deny hits, a
/// walk cap reached (doubt), and a device path for `dev`'s `disk-wipe`
/// check ([`KvSink::record_attached`]). A text already read at the same
/// cwd, for the same access, is not resolved again: its records stand for
/// both, and its device path, if any, is kept for this word too. The
/// cache's growth is charged first.
#[allow(clippy::too_many_arguments)]
fn attached_values<'u>(
    u: &CommandUnit,
    src: ValueSrc<'u>,
    argv_index: usize,
    access: AccessMode,
    cwds: (&UnitCwdMap<'u>, &UnitCwdMap<'u>),
    start_cwd: &'u [u8],
    fixed_cwd: Option<(&'u [u8], &'u [u8], bool)>,
    seen: &mut AttachedSeen<'u>,
    sink: &mut KvSink<'_>,
    budget: &mut ComputeBudget,
) -> Result<(), Exhausted> {
    let bytes = src.bytes();
    let last = bytes.len().min(ATTACHED_MAX_LETTERS + 1);
    for start in 2..=last {
        // the letters before `start` are `bytes[1..start]`
        if !bytes[start - 1].is_ascii_alphanumeric() {
            break;
        }
        let from = if bytes.get(start) == Some(&b'=') {
            start + 1
        } else {
            start
        };
        if from >= bytes.len() {
            continue;
        }
        let val = &bytes[from..];
        // A value longer than `PATH_MAX` names no file a tool can open
        // (`ENAMETOOLONG`): not read (M1-59 round 2, finding 6). The
        // values get shorter as the start moves on.
        if val.len() > ATTACHED_MAX_VALUE {
            continue;
        }
        let Some((cwd, written_cwd, at_last_known)) =
            fixed_cwd.or_else(|| word_cwd(u, val, false, cwds, start_cwd))
        else {
            return Ok(());
        };
        // the key's hashing and the cache's growth, charged first
        budget.charge((val.len() + cwd.len()) as u64 + 1)?;
        budget.charge_alloc(std::mem::size_of::<(AttachedKey<'_>, Option<Vec<u8>>)>() + 16)?;
        let key = (cwd, at_last_known, access, val);
        if let Some(device) = seen.get(&key) {
            if let Some(d) = device {
                budget.charge(d.len() as u64 + 1)?;
                budget.charge_alloc(d.len())?;
                let copy = d.clone();
                push_vec_charged(
                    sink.value_paths,
                    (u.index, argv_index, dev::ValueKey::Flag, copy),
                    budget,
                )?;
            }
            continue;
        }
        let value = src.value(from, budget)?;
        let target = resolve_word_target(
            &value,
            cwd,
            written_cwd,
            &sink.protected.home,
            TargetOrigin::Operand {
                unit: u.index,
                argv_index,
            },
            access,
            sink.resolver,
            sink.fs_caps,
            budget,
        )?;
        let device = sink.record_attached(target, at_last_known, u.index, argv_index, budget)?;
        seen.insert(key, device);
    }
    Ok(())
}

/// An attached value as [`attached_values`] resolves it: the cwd, whether
/// it is the last known one, the access, and the value's text.
type AttachedKey<'u> = (&'u [u8], bool, AccessMode, &'u [u8]);

/// The attached values already resolved in a call, with the device path
/// each gave, if any (`attached_values`).
type AttachedSeen<'u> = std::collections::HashMap<AttachedKey<'u>, Option<Vec<u8>>>;

/// Where `resolve_kv_hard_deny_aliases` keeps what one value's target gives.
struct KvSink<'a> {
    protected: &'a ProtectedSet,
    resolver: &'a dyn PathResolver,
    fs_caps: &'a mut FsCaps,
    aliases: &'a mut RootAliases,
    outcomes: &'a mut Vec<PartResult>,
    multiply_linked_file: &'a mut bool,
    value_paths: &'a mut Vec<(UnitIndex, usize, dev::ValueKey, Vec<u8>)>,
    value_targets: &'a mut Vec<Target>,
}

impl KvSink<'_> {
    /// Keeps one value's `target`, resolved at the unit's cwd or, when
    /// `at_last_known`, at its last known one (D-206), its canonical path
    /// by argv position and by the key it was read under (`key`; round 11,
    /// findings 1 and 4).
    fn record(
        &mut self,
        target: Target,
        at_last_known: bool,
        unit: UnitIndex,
        argv_index: usize,
        key: dev::ValueKey,
        budget: &mut ComputeBudget,
    ) -> Result<(), Exhausted> {
        if let TargetResolution::Resolved {
            canonical,
            multiply_linked,
            ..
        } = &target.resolution
        {
            // §1 step 4: a multiply-linked regular file named directly
            // (round 1, finding 5); not one found only at the last known
            // cwd (D-206)
            *self.multiply_linked_file |= *multiply_linked && !at_last_known;
            // the clone's copy and allocation, then the vector's growth,
            // each charged first (§8; M1-52 round 6, finding 4)
            budget.charge(canonical.len() as u64 + 1)?;
            budget.charge_alloc(canonical.len())?;
            let copy = canonical.clone();
            push_vec_charged(self.value_paths, (unit, argv_index, key, copy), budget)?;
        }
        let mut found: Vec<PartResult> = Vec::new();
        // A hit found before the budget ran out still stands (§8): the
        // records are kept even when the check or the scan below runs it
        // out, as `last_known_hits` keeps them (round 9, finding 5).
        let checked = push_target_records(
            &target,
            self.protected,
            self.resolver,
            self.fs_caps,
            budget,
            self.aliases,
            &mut found,
            true,
        );
        // the scan of `found`, charged first
        let scan = budget.charge(found.len() as u64 + 1);
        let complete = checked.is_ok() && scan.is_ok();
        let mut pushed = Ok(());
        // Hits and the path-resolution doubts are kept (§1, §2, §3
        // "Process-dependent paths", §5 "Names"; round 1, finding 5, and
        // round 2, finding 4 for unlisted name equivalences): a value like
        // `auto` in `--color=auto` names nothing, so it is Clear and none of
        // these fires on it. Once the budget ran out, the hard-deny hits
        // only.
        for pr in found {
            // at the last known cwd, the hard-deny hits only (D-206)
            let kept = if at_last_known || !complete {
                matches!(pr.outcome, PartOutcome::HardDenyHit(_))
            } else {
                matches!(
                    pr.outcome,
                    PartOutcome::HardDenyHit(_)
                        | PartOutcome::StoreHit(_)
                        | PartOutcome::Unread(
                            UnreadReason::ProcessDependentPath { .. }
                                | UnreadReason::UnresolvablePath { .. }
                                | UnreadReason::WalkCapReached(_)
                                | UnreadReason::UnlistedNameEquivalence { .. }
                        )
                )
            };
            if kept
                && let Err(err) = push_charged(
                    self.outcomes,
                    PartResult {
                        part: PartId::Operand { unit, argv_index },
                        outcome: pr.outcome,
                    },
                    budget,
                )
            {
                pushed = Err(err);
            }
        }
        checked.and(scan).and(pushed)?;
        // §7: "Path scopes are checked against §5's canonical targets": the
        // value's target too, so a path scope or path glob sees where
        // `--files0-from=link` or `of=/etc/hosts` really goes (round 2,
        // finding 5). Only resolved ones: a value that doesn't resolve (a
        // pattern such as `--include=*.rs`) names no target, and its real
        // doubts were kept above. One resolved only at the last known cwd
        // goes to `dev`'s hard-deny checks above (`value_paths`), never to
        // the rules (D-206).
        if !at_last_known && matches!(target.resolution, TargetResolution::Resolved { .. }) {
            push_vec_charged(self.value_targets, target, budget)?;
        }
        Ok(())
    }

    /// Keeps what one speculative attached value's `target`
    /// ([`attached_values`]) gives: its hard-deny hits, Store hits and path
    /// doubts (a process-dependent path, an unlisted name equivalence, a walk
    /// cap reached), a multiply-linked file, its target for the rules (M1-59
    /// round 2, finding 5), and its canonical path when it is under `/dev/`
    /// (for `dev`'s `disk-wipe` check, as a flag's value; also returned, for
    /// a repeat). At the last known cwd only the hard-deny hits (D-206). The
    /// value is one reading among several of the word, so a path that does
    /// not resolve is not a doubt, and only a device path goes to `dev`.
    fn record_attached(
        &mut self,
        target: Target,
        at_last_known: bool,
        unit: UnitIndex,
        argv_index: usize,
        budget: &mut ComputeBudget,
    ) -> Result<Option<Vec<u8>>, Exhausted> {
        let mut device = None;
        if let TargetResolution::Resolved {
            canonical,
            multiply_linked,
            ..
        } = &target.resolution
        {
            *self.multiply_linked_file |= *multiply_linked && !at_last_known;
            budget.charge(5)?;
            if canonical.len() > 5 && canonical[..5].eq_ignore_ascii_case(b"/dev/") {
                // two copies: the one kept here and the one returned
                budget.charge(2 * canonical.len() as u64 + 1)?;
                budget.charge_alloc(2 * canonical.len())?;
                device = Some(canonical.clone());
                push_vec_charged(
                    self.value_paths,
                    (unit, argv_index, dev::ValueKey::Flag, canonical.clone()),
                    budget,
                )?;
            }
        }
        let mut found: Vec<PartResult> = Vec::new();
        // a hit found before the budget ran out still stands (§8)
        let checked = push_target_records(
            &target,
            self.protected,
            self.resolver,
            self.fs_caps,
            budget,
            self.aliases,
            &mut found,
            false,
        );
        let scan = budget.charge(found.len() as u64 + 1);
        let complete = checked.is_ok() && scan.is_ok();
        let mut pushed = Ok(());
        for pr in found {
            let kept = match &pr.outcome {
                PartOutcome::HardDenyHit(_) => true,
                PartOutcome::StoreHit(_)
                | PartOutcome::Unread(
                    UnreadReason::WalkCapReached(_)
                    | UnreadReason::ProcessDependentPath { .. }
                    | UnreadReason::UnlistedNameEquivalence { .. },
                ) => !at_last_known && complete,
                _ => false,
            };
            if kept
                && let Err(err) = push_charged(
                    self.outcomes,
                    PartResult {
                        part: PartId::Operand { unit, argv_index },
                        outcome: pr.outcome,
                    },
                    budget,
                )
            {
                pushed = Err(err);
            }
        }
        checked.and(scan).and(pushed)?;
        // the value's target, for the rules' path scopes and path globs (§7)
        if !at_last_known && matches!(target.resolution, TargetResolution::Resolved { .. }) {
            push_vec_charged(self.value_targets, target, budget)?;
        }
        Ok(device)
    }
}

fn resolve_command_cwd_override(
    sub_cwd: &str,
    protected: &ProtectedSet,
    resolver: &dyn PathResolver,
    fs_caps: &mut FsCaps,
    budget: &mut ComputeBudget,
) -> Result<Result<Vec<u8>, UnreadReason>, Exhausted> {
    budget.charge(sub_cwd.len().max(1) as u64)?;
    // Expand leading `$HOME` / `${HOME}` / `$PWD` / `${PWD}` on cwd override
    // (e.g. `cwd: Some("$HOME/.ssh")` in `adversarial_gate.rs`).
    let expanded: Vec<u8> = if let Some(rest) = sub_cwd
        .strip_prefix("$HOME")
        .or_else(|| sub_cwd.strip_prefix("${HOME}"))
        && (rest.is_empty() || rest.starts_with('/'))
    {
        let len = protected.home.len() + rest.len();
        budget.charge(len.max(1) as u64)?;
        budget.charge_alloc(len)?;
        let mut v = Vec::with_capacity(len);
        v.extend_from_slice(&protected.home);
        v.extend_from_slice(rest.as_bytes());
        v
    } else if let Some(rest) = sub_cwd
        .strip_prefix("$PWD")
        .or_else(|| sub_cwd.strip_prefix("${PWD}"))
        && (rest.is_empty() || rest.starts_with('/'))
    {
        let len = protected.cwd.len() + rest.len();
        budget.charge(len.max(1) as u64)?;
        budget.charge_alloc(len)?;
        let mut v = Vec::with_capacity(len);
        v.extend_from_slice(&protected.cwd);
        v.extend_from_slice(rest.as_bytes());
        v
    } else {
        budget.charge_alloc(sub_cwd.len())?;
        sub_cwd.as_bytes().to_vec()
    };

    let target = resolve_literal(
        &expanded,
        &protected.cwd,
        &protected.home,
        TargetOrigin::ImplicitCwd { unit: None },
        AccessMode::Read,
        resolver,
        fs_caps,
        budget,
    )?;
    match target.resolution {
        TargetResolution::Resolved { canonical, .. } => Ok(Ok(canonical)),
        TargetResolution::Unread(r) => Ok(Err(r)),
    }
}

/// M1-67: the directory a command starts in, for a call that spent its budget
/// before that was settled: resolved on the hard-deny reserve `m` as
/// [`resolve_command_cwd_override`] does, with caps of its own. A `cwd` that
/// can't be resolved, or is longer than any command line Atrium reads, leaves
/// the thread's, as it does on a call within its budget.
fn start_on_reserve(
    cwd_override: Option<&str>,
    protected: &ProtectedSet,
    resolver: &dyn PathResolver,
    fs_caps: &mut FsCaps,
    m: &mut ComputeBudget,
) -> Vec<u8> {
    let Some(c) = cwd_override.filter(|c| c.len() <= limits::MAX_BYTES) else {
        return protected.cwd.clone();
    };
    let mut caps = FsCaps::with_default_limits();
    let start = resolve_command_cwd_override(c, protected, resolver, &mut caps, m);
    fs_caps.add_padding_of(&caps);
    match start {
        Ok(Ok(canon)) => canon,
        _ => protected.cwd.clone(),
    }
}

fn modeled_nested_shell_effects(unit: &CommandUnit, shell_name: &'static str) -> ToolEffects {
    let argc = unit.argv.len();
    let mut roles = Vec::with_capacity(argc);
    let operand_access = vec![AccessMode::Read; argc];
    for idx in 0..argc {
        if idx == 0 {
            roles.push(OperandRole::Command);
        } else if idx + 1 == argc {
            roles.push(OperandRole::Code);
        } else {
            roles.push(OperandRole::Flag);
        }
    }
    let redirect_writes = unit
        .redirects
        .iter()
        .any(ModelRedirect::writes_outside_dev_null);
    ToolEffects {
        tool_name: Some(shell_name),
        subcommand: None,
        roles,
        operand_access,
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
    }
}

#[allow(clippy::too_many_arguments)]
fn compute_command_home_readonly(
    line: &str,
    units: &[CommandUnit],
    effects: &[ToolEffects],
    targets: &[Target],
    rule_coverage: &RuleCoverage,
    protected: &ProtectedSet,
    root_rule: RootRule,
    budget: &mut ComputeBudget,
    outcomes: &mut Vec<PartResult>,
) -> bool {
    if units.is_empty() || effects.len() != units.len() || line.contains('\n') {
        return false;
    }
    let mut shared_opt = None;
    for (idx, u) in units.iter().enumerate() {
        if rule_coverage
            .per_unit
            .get(idx)
            .is_some_and(|c| c.allow_rule.is_some())
        {
            continue;
        }
        let eff = &effects[idx];
        if !eff.home_readonly_eligible {
            return false;
        }
        if eff.reads_recursively {
            let shared = match &shared_opt {
                Some(s) => s,
                None => match SharedSensitive::for_protected_budgeted(protected, budget) {
                    Ok(s) => shared_opt.insert(s),
                    Err(e) => {
                        record_exhausted(outcomes, PartId::Unit(u.index), e.reason);
                        return false;
                    }
                },
            };
            // Recursive read in Home requires at least one explicit root, and
            // every root must be strictly inside `home` and contain no
            // sensitive/protected/store path (`dev` `Home::root_ok`).
            let mut explicit_roots = 0usize;
            for t in targets {
                let is_this_unit_root = match &t.origin {
                    TargetOrigin::Operand { unit, argv_index } if *unit == u.index => {
                        eff.roles.get(*argv_index).is_some_and(|r| {
                            // a flag's path value names no tree (`rg -f`)
                            matches!(r, OperandRole::Path)
                        })
                    }
                    TargetOrigin::ImplicitCwd { unit: Some(unit) } if *unit == u.index => {
                        // Implicit cwd root on `rg`/`grep -r` asks in Home (`dev`
                        // `engine.rs:826`). A workspace thread's is its folder, or
                        // another root to check as any (S1).
                        if root_rule == RootRule::Home {
                            return false;
                        }
                        true
                    }
                    _ => false,
                };
                if !is_this_unit_root {
                    continue;
                }
                explicit_roots += 1;
                let TargetResolution::Resolved { canonical, .. } = &t.resolution else {
                    return false;
                };
                match recursive_root_ok(canonical, root_rule, protected, shared, budget) {
                    Ok(true) => {}
                    Ok(false) => return false,
                    Err(e) => {
                        record_exhausted(outcomes, PartId::Unit(u.index), e.reason);
                        return false;
                    }
                }
            }
            if explicit_roots == 0 {
                return false;
            }
        }
    }
    true
}

// ---------------------------------------------------------------------------
// 2. `ToolSubject::Paths`
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn evaluate_paths(
    input: &PolicyInput<'_>,
    paths: &[String],
    glob: Option<&str>,
    recursive: bool,
    rules: &[Rule],
    protected: &ProtectedSet,
    resolver: &dyn PathResolver,
    folds: FoldRules,
    fs_caps: &mut FsCaps,
    budget: &mut ComputeBudget,
    outcome: &mut CallOutcome,
) -> CallEvaluation {
    // Structural caps FIRST before any fallible charge (D-150).
    if paths.len() > limits::MAX_USES {
        outcome.parts.push(PartResult {
            part: PartId::WholeCall,
            outcome: PartOutcome::TooLarge(Cap::Uses),
        });
        return finalize_too_large(std::mem::take(outcome));
    }
    // the paths' total bytes, and the glob (§1 step 1, §8; M1-52 m1)
    if paths_too_large(paths) || glob.is_some_and(|g| g.len() > limits::MAX_BYTES) {
        outcome.parts.push(PartResult {
            part: PartId::WholeCall,
            outcome: PartOutcome::TooLarge(Cap::Bytes),
        });
        return finalize_too_large(std::mem::take(outcome));
    }

    let access = match input.check.kind {
        ToolKind::Read | ToolKind::Search => AccessMode::Read,
        _ => AccessMode::Write,
    };

    let mut targets: Vec<Target> = Vec::new();
    if !budget.is_exhausted() {
        match resolve_subject_paths(
            paths, glob, recursive, access, protected, resolver, fs_caps, budget,
        ) {
            Ok(resolved) => {
                outcome.multiply_linked_file |= resolved.multiply_linked_file;
                outcome.parts.extend(resolved.outcomes);
                targets = resolved.targets;
            }
            Err(e) => {
                record_exhausted(&mut outcome.parts, PartId::WholeCall, e.reason);
            }
        }
    }

    // Best-effort search-glob brace/escape/probe pass (§2, D-100).
    if let Some(g) = glob
        && !budget.is_exhausted()
        && let Err(e) = dev::check_search(
            paths,
            g,
            recursive,
            input.check.kind,
            protected,
            budget,
            &mut outcome.parts,
        )
    {
        record_exhausted(&mut outcome.parts, PartId::Filter { unit: None }, e.reason);
    }

    let empty_be = BestEffortRecord::default();
    let (rule_coverage, rules_exhausted) = {
        let rule_ctx = RuleEvalContext {
            check: input.check,
            preset: input.preset,
            thread_id: input.thread,
            workspace_id: input.workspace_id,
            units: &[],
            effects: &[],
            best_effort: &empty_be,
            targets: &targets,
            outcomes: &outcome.parts,
            folds: &folds,
        };
        evaluate_rules_reserving_deny(&rule_ctx, rules, budget)
    };
    if let Some(e) = rules_exhausted {
        record_exhausted(&mut outcome.parts, PartId::WholeCall, e.reason);
    }

    let home_readonly_all = match input.check.kind {
        ToolKind::Read => true,
        ToolKind::Search => {
            if !recursive {
                true
            } else {
                // A selector glob (`~/…`, `/…`, `../…`) is expanded from the
                // roots, and P2 returns only the entries it selects, not the
                // roots: Home's rule is still about the roots, as on `dev`
                // (`Home::root_ok`), so they are resolved here (P5 review 2,
                // finding 10). Escapes are P2's D-100 Unread.
                let has_root = targets.iter().any(|t| {
                    matches!(
                        t.origin,
                        TargetOrigin::SubjectPath { .. } | TargetOrigin::ImplicitCwd { unit: None }
                    )
                });
                let roots = if has_root {
                    None
                } else {
                    subject_roots(
                        paths,
                        protected,
                        resolver,
                        fs_caps,
                        budget,
                        &mut outcome.parts,
                    )
                };
                check_subject_recursive_roots_ok(
                    roots.as_deref().unwrap_or(&targets),
                    RootRule::of(input),
                    protected,
                    budget,
                    &mut outcome.parts,
                )
            }
        }
        _ => false,
    };

    let clear = clear_path_parts(
        input,
        paths,
        &targets,
        home_readonly_all,
        protected,
        resolver,
        fs_caps,
        budget,
        &mut outcome.parts,
    );
    let verdict = decide_recorded(
        outcome,
        &rule_coverage,
        input.preset,
        clear,
        fs_caps,
        budget,
    );
    let remember = if verdict == PolicyVerdict::Ask {
        let rule_ctx = RuleEvalContext {
            check: input.check,
            preset: input.preset,
            thread_id: input.thread,
            workspace_id: input.workspace_id,
            units: &[],
            effects: &[],
            best_effort: &empty_be,
            targets: &targets,
            outcomes: &outcome.parts,
            folds: &folds,
        };
        remember_matcher(&rule_ctx, outcome)
    } else {
        None
    };

    CallEvaluation {
        verdict,
        outcome: std::mem::take(outcome),
        remember_matcher: remember,
    }
}

/// The roots of a `Paths` subject (each path, or the cwd when none is given),
/// resolved for Home's root rule. `None` when one can't be resolved within
/// the budget (recorded), which leaves Home ineligible.
fn subject_roots(
    paths: &[String],
    protected: &ProtectedSet,
    resolver: &dyn PathResolver,
    fs_caps: &mut FsCaps,
    budget: &mut ComputeBudget,
    parts: &mut Vec<PartResult>,
) -> Option<Vec<Target>> {
    let mut out = Vec::new();
    let mut add =
        |raw: &[u8], origin: TargetOrigin, budget: &mut ComputeBudget| match resolve_literal(
            raw,
            &protected.cwd,
            &protected.home,
            origin,
            AccessMode::Read,
            resolver,
            fs_caps,
            budget,
        ) {
            Ok(t) => {
                out.push(t);
                true
            }
            Err(e) => {
                record_exhausted(parts, PartId::WholeCall, e.reason);
                false
            }
        };
    if budget
        .charge_alloc((paths.len() + 1) * std::mem::size_of::<Target>())
        .is_err()
    {
        return None;
    }
    if paths.is_empty() {
        if !add(
            &protected.cwd,
            TargetOrigin::ImplicitCwd { unit: None },
            budget,
        ) {
            return None;
        }
    } else {
        for (path_index, p) in paths.iter().enumerate() {
            if !add(
                p.as_bytes(),
                TargetOrigin::SubjectPath { path_index },
                budget,
            ) {
                return None;
            }
        }
    }
    Some(out)
}

fn check_subject_recursive_roots_ok(
    targets: &[Target],
    root_rule: RootRule,
    protected: &ProtectedSet,
    budget: &mut ComputeBudget,
    outcomes: &mut Vec<PartResult>,
) -> bool {
    let shared = match SharedSensitive::for_protected_budgeted(protected, budget) {
        Ok(s) => s,
        Err(e) => {
            record_exhausted(outcomes, PartId::WholeCall, e.reason);
            return false;
        }
    };
    let mut root_count = 0usize;
    for t in targets {
        if !matches!(
            t.origin,
            TargetOrigin::SubjectPath { .. } | TargetOrigin::ImplicitCwd { unit: None }
        ) {
            continue;
        }
        root_count += 1;
        let TargetResolution::Resolved { canonical, .. } = &t.resolution else {
            return false;
        };
        match recursive_root_ok(canonical, root_rule, protected, &shared, budget) {
            Ok(true) => {}
            Ok(false) => return false,
            Err(e) => {
                record_exhausted(outcomes, PartId::WholeCall, e.reason);
                return false;
            }
        }
    }
    root_count > 0
}

// ---------------------------------------------------------------------------
// 3. `ToolSubject::Fetch`
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn evaluate_fetch(
    input: &PolicyInput<'_>,
    url: &str,
    rules: &[Rule],
    protected: &ProtectedSet,
    resolver: &dyn PathResolver,
    folds: FoldRules,
    fs_caps: &mut FsCaps,
    budget: &mut ComputeBudget,
    outcome: &mut CallOutcome,
) -> CallEvaluation {
    if url.len() > limits::MAX_BYTES {
        outcome.parts.push(PartResult {
            part: PartId::WholeCall,
            outcome: PartOutcome::TooLarge(Cap::Bytes),
        });
        return finalize_too_large(std::mem::take(outcome));
    }
    let mut targets: Vec<Target> = Vec::new();
    // charged inside, before each pass (§8)
    let mut file_url = match file_url_paths(url, budget) {
        Ok(f) => f,
        Err(e) => {
            record_exhausted(&mut outcome.parts, PartId::WholeCall, e.reason);
            None
        }
    };
    if let Some(file_url) = &mut file_url {
        // a path a fetcher would read that Atrium can't decode is Unread
        // (D-225: it asks in every setting but FullAccess (D-P003)); its raw
        // spelling is still
        // checked below
        if let Some(raw) = file_url.undecodable.take() {
            outcome.parts.push(PartResult {
                part: PartId::SubjectPath { path_index: 0 },
                outcome: PartOutcome::Unread(UnreadReason::UnresolvablePath { path: raw }),
            });
        }
        if !budget.is_exhausted() {
            match resolve_subject_paths(
                &file_url.paths,
                None,
                false,
                AccessMode::Read,
                protected,
                resolver,
                fs_caps,
                budget,
            ) {
                Ok(resolved) => {
                    outcome.multiply_linked_file |= resolved.multiply_linked_file;
                    outcome.parts.extend(resolved.outcomes);
                    targets = resolved.targets;
                }
                Err(e) => record_exhausted(&mut outcome.parts, PartId::WholeCall, e.reason),
            }
        }
        // §2 best-effort: `dev`'s pseudo-use of a `file://` path (`deny.rs`).
        let strs: Vec<&str> = file_url.paths.iter().map(String::as_str).collect();
        if !budget.is_exhausted()
            && let Err(e) = dev::check_path_strings(
                &strs,
                input.check.kind,
                protected,
                budget,
                &mut outcome.parts,
            )
        {
            record_exhausted(&mut outcome.parts, PartId::WholeCall, e.reason);
        }
    }

    let empty_be = BestEffortRecord::default();
    let rule_ctx = RuleEvalContext {
        check: input.check,
        preset: input.preset,
        thread_id: input.thread,
        workspace_id: input.workspace_id,
        units: &[],
        effects: &[],
        best_effort: &empty_be,
        targets: &targets,
        outcomes: &outcome.parts,
        folds: &folds,
    };
    let (rule_coverage, rules_exhausted) = evaluate_rules_reserving_deny(&rule_ctx, rules, budget);
    if let Some(e) = rules_exhausted {
        record_exhausted(&mut outcome.parts, PartId::WholeCall, e.reason);
    }

    let clear = clear_parts(input, false);
    let verdict = decide_recorded(
        outcome,
        &rule_coverage,
        input.preset,
        clear,
        fs_caps,
        budget,
    );
    CallEvaluation {
        verdict,
        outcome: std::mem::take(outcome),
        remember_matcher: None,
    }
}

/// The paths a `file:` URL names, as a fetcher reads it (M1 gate round 2,
/// finding 8).
#[derive(Debug, PartialEq, Eq)]
struct FileUrlPaths {
    /// The path as written (without its query and fragment), then its
    /// percent-decoded form when that differs. Both are checked.
    paths: Vec<String>,
    /// The path as written, when it can't be decoded: a malformed `%`
    /// escape, `%00`, or decoded bytes that aren't UTF-8.
    undecodable: Option<Vec<u8>>,
}

/// Linear passes over a `file:` URL in [`file_url_paths`], at most: the
/// clean-up and scheme check, the `\` reading, the query cut and authority
/// search for each, then for each of up to six readings (three per
/// spelling) the copy, the `%` scan, the decode, the UTF-8 check and the
/// comparison.
const FILE_URL_PASSES: u64 = 40;
/// Copies of a `file:` URL [`file_url_paths`] holds at most: the cleaned
/// URL, its `\` reading, six readings, their six decoded forms and the
/// undecodable spelling.
const FILE_URL_COPIES: usize = 16;

/// Reads a `file:` URL the way URL parsers do (WHATWG): leading and
/// trailing spaces and control characters are trimmed and tabs and line
/// breaks removed; the scheme matches in any case; `?…` and `#…` are
/// dropped; and each path is percent-decoded (M1 gate round 2, finding 8).
/// Readings (`file_url_readings`) are taken from the URL as written and,
/// when it has a `\`, with each `\` read as `/` (WHATWG's special-scheme
/// separator; M1-60 round 2, finding 4). `Ok(None)` when `url` isn't a
/// `file:` URL. Every pass and copy is charged before it runs (§8).
fn file_url_paths(
    url: &str,
    budget: &mut ComputeBudget,
) -> Result<Option<FileUrlPaths>, Exhausted> {
    // trim, the control-character scan, and a possible cleaned copy
    budget.charge((url.len() as u64).saturating_mul(2).saturating_add(1))?;
    budget.charge_alloc(url.len())?;
    let trimmed = url.trim_matches(|c: char| c <= ' ');
    let cleaned: std::borrow::Cow<'_, str> = if trimmed.contains(['\t', '\n', '\r']) {
        trimmed.replace(['\t', '\n', '\r'], "").into()
    } else {
        trimmed.into()
    };
    // prefixes compared on bytes, so a multibyte character right after one
    // is never split (integrated review 1, finding 4); each prefix is ASCII,
    // so the slice after a match starts on a char boundary
    if !has_prefix_ignore_case(&cleaned, "file:") {
        return Ok(None);
    }
    budget.charge((cleaned.len() as u64).saturating_mul(FILE_URL_PASSES))?;
    budget.charge_alloc(cleaned.len().saturating_mul(FILE_URL_COPIES))?;
    let mut raw: Vec<String> = Vec::with_capacity(4);
    file_url_readings(&cleaned["file:".len()..], &mut raw);
    if cleaned.contains('\\') {
        let slashed = cleaned.replace('\\', "/");
        file_url_readings(&slashed["file:".len()..], &mut raw);
    }
    if raw.is_empty() {
        return Ok(None);
    }
    let mut paths = Vec::with_capacity(raw.len() * 2);
    let mut undecodable = None;
    for r in raw {
        match percent_decode(&r) {
            Some(d) if d != r => {
                paths.push(r);
                paths.push(d);
            }
            Some(_) => paths.push(r),
            None => {
                if undecodable.is_none() {
                    undecodable = Some(r.as_bytes().to_vec());
                }
                paths.push(r);
            }
        }
    }
    Ok(Some(FileUrlPaths { paths, undecodable }))
}

/// `s` starts with the ASCII `prefix`, in any case.
fn has_prefix_ignore_case(s: &str, prefix: &str) -> bool {
    s.as_bytes()
        .get(..prefix.len())
        .is_some_and(|b| b.eq_ignore_ascii_case(prefix.as_bytes()))
}

/// The paths one spelling of a `file:` URL names, `rest` being what follows
/// `file:`. The path ends at `?` or `#`.
/// - `file://` alone names no path: `""`, which P2 reads as Unread, as on
///   `883f5da`.
/// - `file:///p` and `file://localhost/p` (`localhost` in any case) name
///   `/p`; `file://localhost` names `""`, as on `883f5da`.
/// - `file://x/p`, any other first segment `x`: a host to WHATWG (`/p`, or
///   `/` without a path), and a path to `883f5da`'s reading (`x/p`, which
///   P2 resolves at the cwd, or under the home folder for `~/p`). Both are
///   checked, so neither is lost (M1-60 round 2, finding 1), and so is
///   `/x/p`, a reader that drops the host's slashes only (`file:/\x\p`
///   once `\` is read as `/`).
/// - `file:/p` names `/p`; `file:p` names `/p` (WHATWG) and `p`.
fn file_url_readings(rest: &str, out: &mut Vec<String>) {
    let rest = &rest[..rest.find(['?', '#']).unwrap_or(rest.len())];
    if let Some(after) = rest.strip_prefix("//") {
        if after.is_empty() || after.starts_with('/') {
            out.push(after.to_owned());
        } else if has_prefix_ignore_case(after, "localhost")
            && matches!(after.as_bytes().get("localhost".len()), None | Some(b'/'))
        {
            out.push(after["localhost".len()..].to_owned());
        } else {
            let host_path = &after[after.find('/').unwrap_or(after.len())..];
            out.push(if host_path.is_empty() { "/" } else { host_path }.to_owned());
            out.push(after.to_owned());
            out.push(format!("/{after}"));
        }
    } else if rest.starts_with('/') {
        out.push(rest.to_owned());
    } else if !rest.is_empty() {
        out.push(format!("/{rest}"));
        out.push(rest.to_owned());
    }
}

/// `%XX` escapes decoded; `None` on a malformed escape, `%00`, or bytes
/// that aren't UTF-8 once decoded.
fn percent_decode(s: &str) -> Option<String> {
    if !s.contains('%') {
        return Some(s.to_owned());
    }
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = |c: u8| (c as char).to_digit(16);
            let (Some(hi), Some(lo)) = (
                b.get(i + 1).copied().and_then(hex),
                b.get(i + 2).copied().and_then(hex),
            ) else {
                return None;
            };
            let v = (hi * 16 + lo) as u8;
            if v == 0 {
                return None;
            }
            out.push(v);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// Longest name, in Unicode scalar values, one path component can have on
/// a mainstream file system (D-232). "Not a path" makes a call more
/// permissive, so its limit is the most permissive count: ext4 and btrfs
/// count 255 bytes, HFS+ 255 UTF-16 units, APFS 255 characters, and each
/// of those is at least the character count.
const MCP_COMPONENT_CHARS: usize = 255;
/// Longest path the kernel takes (`PATH_MAX` on Linux, with its NUL;
/// macOS's is lower): a normalized value this long or longer is refused
/// (`ENAMETOOLONG`), whatever the cwd (D-232).
const MCP_PATH_MAX: usize = 4096;
/// Most distinct values tier 1 (path-shaped values outside `883f5da`'s
/// set) resolves. Each costs about one `lstat` per level of the folder up
/// to its first missing component; past the cap the call has an Unread part,
/// so it asks (D-226), except under FullAccess (D-P003).
const MCP_SHAPED_MAX: usize = 512;
/// Most distinct bare names (tier 2) an MCP call's input has resolved at
/// the session's folder (M1-60 round 3, finding 1). Each costs about one
/// `lstat` per level of the folder; at this cap even a folder 20 levels
/// deep spends well under `FS_MAX_STATS` (16,384). Past it the call has an
/// Unread part, so it asks (D-226), except under FullAccess (D-P003).
const MCP_BARE_NAMES_MAX: usize = 512;

/// How an MCP input string is resolved as a path, if at all (D-226; M1-60
/// round 5). Tier 0, `dev`'s `path_like` values (`883f5da`'s exact set),
/// is picked out first, in `evaluate_mcp`; this sorts the rest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum McpCandidate {
    /// Not a path: text (empty, or with a NUL or a line break; review 2,
    /// finding 5), a tier 0 value (already resolved), or a value no
    /// mainstream system opens ([`mcp_unopenable`]; D-232).
    No,
    /// Tier 1, path-shaped: a value with a `/`, or one that starts with
    /// `~` or `.`. A path may contain spaces (M1 gate round 2, finding 4).
    /// Resolved after tier 0 and before any bare name, up to
    /// `MCP_SHAPED_MAX`.
    Path,
    /// Tier 1 too: a `~` followed by text with a space before any `/`
    /// (`~5 minutes`, `~ a/…`). No shell or tool reads it as a home folder
    /// (`~user` names have no space), so it is resolved literally at the
    /// session's folder, as `./…`, never as an unsupported `~` form that
    /// would ask (M1-60 round 2, finding 3).
    Literal,
    /// Tier 2, a bare name, which an MCP file tool reads at the session's
    /// folder (M1-60 round 2, finding 2). Resolved after tier 1, up to
    /// `MCP_BARE_NAMES_MAX`.
    Bare,
}

/// Linear passes [`mcp_candidate`] makes over a string, at most: the text
/// check, `dev`'s `path_like` (three), the `~` head's `/` search and
/// whitespace scan ([`tilde_head`]), the `/` search, and
/// [`mcp_unopenable`]'s six (the `%` and `\` scan, the scheme scan, the
/// component pass, a character count and its own [`tilde_head`]).
const MCP_CANDIDATE_PASSES: u64 = 13;

/// The `~` head of an MCP value: the one definition both
/// [`mcp_candidate`] and [`mcp_unopenable`] read (M1-60 round 8).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TildeHead {
    /// No `~` head, or `~` alone or followed by `/` (a home folder).
    NoneOrHome,
    /// `~user`: a `~` followed by a head without whitespace before any
    /// `/`. A server may expand it, and expansion may shrink the value
    /// (`~systemd-coredump` → `/`); the resolver doesn't expand it, so it
    /// asks (`UnsupportedTildeForm`).
    User,
    /// `~` prose: whitespace before any `/` (`~5 minutes`, `~ a/…`). No
    /// shell or tool expands it (`~user` names have no space); it is read
    /// literally, as `./…`, and never shrinks.
    Prose,
}

/// [`TildeHead`] of `s`.
fn tilde_head(s: &str) -> TildeHead {
    let Some(after) = s.strip_prefix('~') else {
        return TildeHead::NoneOrHome;
    };
    if after.is_empty() || after.starts_with('/') {
        return TildeHead::NoneOrHome;
    }
    let head = &after[..after.find('/').unwrap_or(after.len())];
    if head.contains(char::is_whitespace) {
        TildeHead::Prose
    } else {
        TildeHead::User
    }
}

/// Whether a value starts with a URI scheme, `name:` (RFC 3986: a letter,
/// then letters, digits, `+`, `-` or `.`).
fn starts_with_uri_scheme(s: &str) -> bool {
    let mut chars = s.char_indices();
    if !chars.next().is_some_and(|(_, c)| c.is_ascii_alphabetic()) {
        return false;
    }
    for (_, c) in chars {
        if c == ':' {
            return true;
        }
        if !(c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')) {
            return false;
        }
    }
    false
}

/// Whether a value can't be a path any mainstream system opens, so it adds
/// no Unread (D-232; M1-60 round 6). It is measured as a path-normalizing
/// server would open it: repeated `/` collapsed and `.` components dropped.
/// It is not a path when the normalized value is `MCP_PATH_MAX` bytes or
/// more, or a component has more than `MCP_COMPONENT_CHARS` characters.
///
/// The rule doesn't apply, and the value keeps its resolution and Unread,
/// when the value has a `..` component, contains `%` or `\`, or starts
/// with a URI scheme (a server may decode or translate those before it
/// opens a file), or names macOS's `/.vol` (matched on the normalized
/// form, ASCII-case-insensitively). Decided on the value alone, never on a
/// resolved path.
///
/// Accepted risk (D-232): a file system that allows longer names (OpenZFS
/// `longname`, some FUSE or NFS mounts) could open a value this treats as
/// not a path. That needs a long-named folder or link to exist already,
/// which an earlier, checked write would have had to create.
fn mcp_unopenable(s: &str) -> bool {
    if s.contains(['%', '\\']) || starts_with_uri_scheme(s) {
        return false;
    }
    let absolute = s.starts_with('/');
    let mut normalized_len = usize::from(absolute);
    let mut first: Option<&str> = None;
    let mut long_component = false;
    for seg in s.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            return false;
        }
        if first.is_some() {
            normalized_len += 1;
        } else {
            first = Some(seg);
        }
        normalized_len += seg.len();
        // 255 bytes or fewer can't be more than 255 characters
        long_component |=
            seg.len() > MCP_COMPONENT_CHARS && seg.chars().count() > MCP_COMPONENT_CHARS;
    }
    // A `~user` head (a `~` followed by anything but `/` or the end) can
    // shrink when a server expands it (`~systemd-coredump` → `/`), so its
    // total length decides nothing; expansion never shortens a component,
    // so the component limit still applies (M1-60 round 7).
    let tilde_user = tilde_head(s) == TildeHead::User;
    let too_long = long_component || (normalized_len >= MCP_PATH_MAX && !tilde_user);
    if !too_long {
        return false;
    }
    let volfs = absolute && first.is_some_and(|f| f.eq_ignore_ascii_case(".vol"));
    !volfs
}

/// Which MCP input strings tiers 1 and 2 resolve ([`McpCandidate`]).
fn mcp_candidate(s: &str) -> McpCandidate {
    if s.is_empty() || s.contains(['\0', '\n', '\r']) || dev::path_like(s) || mcp_unopenable(s) {
        return McpCandidate::No;
    }
    if tilde_head(s) == TildeHead::Prose {
        return McpCandidate::Literal;
    }
    if s.starts_with(['~', '.']) || s.contains('/') {
        McpCandidate::Path
    } else {
        McpCandidate::Bare
    }
}

/// One `resolve_subject_paths` call over a tier of MCP values, its values
/// numbered from `first` so the tiers' parts stay distinct.
fn resolve_mcp_tier(
    values: &[String],
    first: usize,
    protected: &ProtectedSet,
    resolver: &dyn PathResolver,
    fs_caps: &mut FsCaps,
    budget: &mut ComputeBudget,
) -> Result<ResolvedCallPaths, Exhausted> {
    // An MCP tool may write what it names, and Atrium can't tell which
    // tools do: every path is checked for reads and writes, as an Unknown
    // subject's are (M1 gate round 2, finding 4: a write to Atrium's
    // service file or `~/.ssh/authorized_keys`).
    let mut resolved = resolve_subject_paths(
        values,
        None,
        false,
        AccessMode::ReadWrite,
        protected,
        resolver,
        fs_caps,
        budget,
    )?;
    if first > 0 {
        // the pass over the parts and targets, charged first (§8); on
        // exhaustion the parts keep their numbers, which only label them
        if budget
            .charge((resolved.outcomes.len() + resolved.targets.len() + 1) as u64)
            .is_ok()
        {
            for o in &mut resolved.outcomes {
                shift_subject_path(&mut o.part, first);
                if let PartOutcome::HardDenyHit(hit) | PartOutcome::StoreHit(hit) = &mut o.outcome {
                    shift_subject_path(&mut hit.part, first);
                }
            }
            for t in &mut resolved.targets {
                match &mut t.origin {
                    TargetOrigin::SubjectPath { path_index } => *path_index += first,
                    TargetOrigin::ExpandedFrom { source, .. }
                    | TargetOrigin::Traversed { source } => {
                        shift_subject_path(source, first);
                    }
                    _ => {}
                }
            }
        }
    }
    Ok(resolved)
}

/// [`resolve_mcp_tier`], with its parts, targets and any exhaustion
/// recorded on the call. Does nothing for no values or a spent budget.
#[allow(clippy::too_many_arguments)]
fn resolve_mcp_tier_into(
    values: &[String],
    first: usize,
    protected: &ProtectedSet,
    resolver: &dyn PathResolver,
    fs_caps: &mut FsCaps,
    budget: &mut ComputeBudget,
    outcome: &mut CallOutcome,
    targets: &mut Vec<Target>,
) {
    if values.is_empty() || budget.is_exhausted() {
        return;
    }
    match resolve_mcp_tier(values, first, protected, resolver, fs_caps, budget) {
        Ok(resolved) => {
            outcome.multiply_linked_file |= resolved.multiply_linked_file;
            outcome.parts.extend(resolved.outcomes);
            if targets.is_empty() {
                *targets = resolved.targets;
            } else {
                match budget.charge_alloc(resolved.targets.len() * std::mem::size_of::<Target>()) {
                    Ok(()) => targets.extend(resolved.targets),
                    Err(e) => record_exhausted(&mut outcome.parts, PartId::WholeCall, e.reason),
                }
            }
        }
        Err(e) => record_exhausted(&mut outcome.parts, PartId::WholeCall, e.reason),
    }
}

fn shift_subject_path(part: &mut PartId, first: usize) {
    if let PartId::SubjectPath { path_index } = part {
        *path_index += first;
    }
}

/// Most paths tier 0b ([`mcp_derived_paths`]) resolves: the paths `file:`
/// URIs name and the home folder forms expanded. Each costs about one
/// `lstat` per level of the folder up to its first missing component, as
/// a tier 1 value does; past the cap the call has an Unread part, so it asks
/// (D-225), except under FullAccess (D-P003).
const MCP_DERIVED_MAX: usize = 512;
/// Linear passes over one tier 0b value, at most: the NUL scan,
/// [`mcp_unopenable`]'s six, the [`home_var`] head check and
/// [`tilde_head`]'s two.
const MCP_DERIVED_VALUE_PASSES: u64 = 10;

/// A value's home folder head, as a server that expands `$HOME` the way a
/// shell does reads it (M1 gate round 3, finding 4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HomeVar<'a> {
    /// No `$HOME` or `${HOME}` head. `$HOMEDIR` and `${HOMEDIR}` name
    /// another variable.
    No,
    /// `$HOME` followed by the end or a character that can't continue a
    /// variable name, or `${HOME}`: the home folder, then `rest`.
    Expanded { rest: &'a str },
    /// `${HOME` followed by anything else (`${HOME:-…}`, `${HOME%/}`): a
    /// form Atrium doesn't expand, so the value is Unread.
    Unexpandable,
}

/// [`HomeVar`] of `s`.
fn home_var(s: &str) -> HomeVar<'_> {
    let name_char = |c: char| c.is_ascii_alphanumeric() || c == '_';
    if let Some(rest) = s.strip_prefix("${HOME") {
        return match rest.strip_prefix('}') {
            Some(rest) => HomeVar::Expanded { rest },
            None if rest.starts_with(name_char) => HomeVar::No,
            None => HomeVar::Unexpandable,
        };
    }
    match s.strip_prefix("$HOME") {
        Some(rest) if !rest.starts_with(name_char) => HomeVar::Expanded { rest },
        _ => HomeVar::No,
    }
}

/// How an MCP value's URI scheme head is read (D-236).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UriHead {
    /// No URI head: no `scheme:` followed by `/` (prose such as
    /// `note: see a/b`), and not `file:`.
    None,
    /// `file:`, with or without a `/` after it: decoded and checked
    /// ([`file_url_paths`]).
    File,
    /// `http:`, `https:`, `ws:` or `wss:` followed by `/`: network, so no
    /// path check.
    Network,
    /// Any other scheme followed by `/` (`vscode-file:`, `x-foo:`), or a
    /// scheme followed by another scheme head (`jar:file:…`): a server may
    /// map it to a local file Atrium can't name, so the call is Unread.
    Other,
}

/// [`UriHead`] of `s`, read as a URL parser reads it: after leading
/// spaces and control characters, with tabs and line breaks skipped
/// ([`file_url_paths`]'s clean-up). Schemes are RFC 3986's (a letter,
/// then letters, digits, `+`, `-` or `.`) and match in any case. One pass
/// at most, with no allocation.
fn uri_head(s: &str) -> UriHead {
    let mut chars = s
        .trim_start_matches(|c: char| c <= ' ')
        .chars()
        .filter(|c| !matches!(c, '\t' | '\n' | '\r'))
        .peekable();
    let mut schemes = 0usize;
    let mut first = UriHead::Other;
    loop {
        // one `scheme:`, its name kept (lowercased) only while it could be
        // one of the five named schemes
        if !chars.peek().is_some_and(char::is_ascii_alphabetic) {
            return UriHead::None;
        }
        let mut name = [0u8; 5];
        let mut len = 0usize;
        loop {
            match chars.next() {
                Some(':') => break,
                Some(c) if c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.') => {
                    if len < name.len() {
                        name[len] = c.to_ascii_lowercase() as u8;
                    }
                    len += 1;
                }
                _ => return UriHead::None,
            }
        }
        let kind = match name.get(..len) {
            Some(b"file") => UriHead::File,
            Some(b"http" | b"https" | b"ws" | b"wss") => UriHead::Network,
            _ => UriHead::Other,
        };
        if schemes == 0 {
            first = kind;
        }
        schemes += 1;
        if chars.peek() == Some(&'/') || kind == UriHead::File {
            return if schemes == 1 { first } else { UriHead::Other };
        }
        // a scheme not followed by `/`: a URI only if another scheme head
        // follows (`jar:file:…`)
    }
}

/// [`UriHead`] of a value's percent-decoded head (M1-63 round 3).
#[derive(Debug, Clone, PartialEq, Eq)]
enum EncodedHead {
    /// No `%` in the head, or the decoded head is no URI head.
    None,
    /// The decoded head is `file:`: the value with its head decoded, for
    /// [`file_url_paths`].
    File(String),
    /// The decoded head is a network scheme: no path check (D-236).
    Network,
    /// The decoded head is another scheme, or the head can't be decoded or
    /// decodes to more escapes while its raw form could be a scheme head:
    /// Unread (D-236).
    Other,
}

/// Linear passes [`encoded_uri_head`] makes over the head, at most: the
/// `/` search, the `%` scan, the decode, the UTF-8 check, the `%` scan of
/// the decoded head, [`uri_head`], and [`encoded_scheme_shape`].
const ENCODED_HEAD_PASSES: u64 = 8;

/// A server that percent-decodes a value before it dispatches on the
/// scheme reads `%66ile:` as `file:` (M1-63 round 3, finding 1). So a
/// value whose raw head has no URI head ([`uri_head`] is `None`) is read
/// again with its head (up to its first `/`) decoded once:
/// - a decoded `file:` head gives the value with that head decoded, which
///   is read and checked as a `file:` URI;
/// - a decoded network scheme gets no path check, and any other scheme is
///   Unread (D-236);
/// - a head that can't be decoded (a malformed escape, `%00`, not UTF-8)
///   or that decodes to more escapes is Unread only when its raw form
///   could be a scheme head ([`encoded_scheme_shape`]), so prose with `%`
///   (`100% done`) doesn't ask.
///
/// Only the head is decoded, so the work is bounded by its length; the
/// passes and copies are charged first (§8).
fn encoded_uri_head(s: &str, budget: &mut ComputeBudget) -> Result<EncodedHead, Exhausted> {
    let cut = s.find('/').unwrap_or(s.len());
    budget.charge(cut as u64 + 1)?;
    let (head, tail) = s.split_at(cut);
    if !head.contains('%') {
        return Ok(EncodedHead::None);
    }
    budget.charge((head.len() as u64).saturating_mul(ENCODED_HEAD_PASSES))?;
    // the decoded head, its probe and the shape check's copy
    budget.charge_alloc(head.len().saturating_mul(3) + 2)?;
    let decoded = percent_decode(head).filter(|d| !d.contains('%'));
    let Some(decoded) = decoded else {
        return Ok(if encoded_scheme_shape(head) {
            EncodedHead::Other
        } else {
            EncodedHead::None
        });
    };
    // the `/` that ended the head, if any, decides as it would raw
    let probe = if tail.is_empty() {
        decoded.clone()
    } else {
        format!("{decoded}/")
    };
    Ok(match uri_head(&probe) {
        UriHead::None => EncodedHead::None,
        UriHead::Network => EncodedHead::Network,
        UriHead::Other => EncodedHead::Other,
        UriHead::File => {
            budget.charge(s.len() as u64 + 1)?;
            budget.charge_alloc(decoded.len() + tail.len())?;
            EncodedHead::File(format!("{decoded}{tail}"))
        }
    })
}

/// Whether a raw head could be an encoded scheme head: after leading
/// spaces and control characters, with tabs and line breaks skipped, a
/// letter or a `%XX` escape, then letters, digits, `+`, `-`, `.` or `%XX`
/// escapes, up to a `:` (or its escape `%3A`). One pass.
fn encoded_scheme_shape(head: &str) -> bool {
    let b: Vec<u8> = head
        .trim_start_matches(|c: char| c <= ' ')
        .bytes()
        .filter(|c| !matches!(c, b'\t' | b'\n' | b'\r'))
        .collect();
    let mut i = 0;
    let mut first = true;
    while i < b.len() {
        let c = b[i];
        if c == b':' {
            return !first;
        }
        if c == b'%' {
            let (Some(hi), Some(lo)) = (b.get(i + 1), b.get(i + 2)) else {
                return false;
            };
            if !hi.is_ascii_hexdigit() || !lo.is_ascii_hexdigit() {
                return false;
            }
            if !first && hi == &b'3' && lo.eq_ignore_ascii_case(&b'a') {
                return true;
            }
            i += 3;
        } else if (first && c.is_ascii_alphabetic())
            || (!first && (c.is_ascii_alphanumeric() || matches!(c, b'+' | b'-' | b'.')))
        {
            i += 1;
        } else {
            return false;
        }
        first = false;
    }
    false
}

/// Tier 0b's values, and whether it stopped at `MCP_DERIVED_MAX`.
#[derive(Default)]
struct McpDerived {
    paths: Vec<String>,
    over_cap: bool,
}

impl McpDerived {
    /// Adds `value` unless it names no file a server opens: a NUL, or
    /// [`mcp_unopenable`] (D-232, measured on the value as opened). A `~`
    /// prose head is read literally, as `./…`, as tier 1 reads it
    /// ([`McpCandidate::Literal`]). Past the cap, marks the call over it
    /// instead. Charged first (§8).
    fn push(&mut self, value: String, budget: &mut ComputeBudget) -> Result<(), Exhausted> {
        budget.charge(
            (value.len().max(1) as u64)
                .saturating_mul(MCP_DERIVED_VALUE_PASSES)
                .saturating_add(1),
        )?;
        if value.is_empty() || value.contains('\0') || mcp_unopenable(&value) {
            return Ok(());
        }
        if self.paths.len() >= MCP_DERIVED_MAX {
            self.over_cap = true;
            return Ok(());
        }
        let value = if tilde_head(&value) == TildeHead::Prose {
            budget.charge_alloc(value.len() + 2)?;
            format!("./{value}")
        } else {
            value
        };
        budget.charge_alloc(std::mem::size_of::<String>())?;
        self.paths.push(value);
        Ok(())
    }

    /// Adds `value`'s home folder expansion ([`home_var`]), if it has one.
    /// A `${HOME…}` form Atrium doesn't expand, or a home folder that isn't
    /// UTF-8, is recorded in `unread` (the first one is enough to ask).
    fn push_home_expansion(
        &mut self,
        value: &str,
        home: &[u8],
        budget: &mut ComputeBudget,
        unread: &mut Option<Vec<u8>>,
    ) -> Result<(), Exhausted> {
        let rest = match home_var(value) {
            HomeVar::No => return Ok(()),
            HomeVar::Expanded { rest } => rest,
            HomeVar::Unexpandable => {
                if unread.is_none() {
                    budget.charge_alloc(value.len())?;
                    *unread = Some(value.as_bytes().to_vec());
                }
                return Ok(());
            }
        };
        let Ok(home) = std::str::from_utf8(home) else {
            if unread.is_none() {
                budget.charge_alloc(value.len())?;
                *unread = Some(value.as_bytes().to_vec());
            }
            return Ok(());
        };
        budget.charge((home.len() + rest.len()) as u64 + 1)?;
        budget.charge_alloc(home.len() + rest.len())?;
        self.push(format!("{home}{rest}"), budget)
    }
}

/// Tier 0b of an MCP call's values (M1 gate round 3, finding 4): the paths
/// a server opens once it reads a value as a `file:` URI or expands its
/// home folder head, which tiers 0 and 1 read only as written.
/// - A `file:` URI (after [`file_url_paths`]'s trimming): each raw,
///   percent-decoded and `\`-as-`/` reading, as for Fetch, and a reading's
///   `$HOME` head expanded. One Atrium can't decode is Unread
///   (`UnresolvablePath`), its raw spelling still checked.
/// - Another URI scheme head ([`uri_head`]; D-236): `http`, `https`, `ws`
///   and `wss` get no path check; any other scheme makes the call Unread.
/// - `$HOME…` and `${HOME}…` ([`home_var`]), with or without a space: the
///   home folder joined to the rest. P2 reads `$` literally, and `dev`
///   skipped a value with a space and never follows links. `${HOME…}`
///   forms Atrium doesn't expand are Unread.
/// - `~/…` with a space, a tier 1 path ([`mcp_candidate`]): moved here, so
///   `dev` checks it too and it comes before tier 1's other values.
///
/// Text (a NUL or a line break) is not a home folder form (review 2,
/// finding 5); a `file:` URI drops its tabs and line breaks as a URL
/// parser does. Each distinct value is read once, and values past
/// `MCP_DERIVED_MAX` paths make the call Unread. Charged first (§8).
fn mcp_derived_paths<'s>(
    strings: &[&'s str],
    home: &[u8],
    budget: &mut ComputeBudget,
    tier1_seen: &mut HashSet<&'s str>,
    parts: &mut Vec<PartResult>,
) -> McpDerived {
    let mut out = McpDerived::default();
    let mut seen: HashSet<&str> = HashSet::new();
    let mut unread: Option<Vec<u8>> = None;
    let mut step = |s: &'s str,
                    out: &mut McpDerived,
                    seen: &mut HashSet<&'s str>,
                    unread: &mut Option<Vec<u8>>,
                    budget: &mut ComputeBudget|
     -> Result<(), Exhausted> {
        // the head checks and the text scan
        budget.charge((s.len() as u64).saturating_mul(3).saturating_add(1))?;
        // a head with `%`, decoded once, classified too (round 3)
        let mut decoded_url: Option<String> = None;
        let head = match uri_head(s) {
            UriHead::None => match encoded_uri_head(s, budget)? {
                EncodedHead::None => UriHead::None,
                EncodedHead::File(url) => {
                    decoded_url = Some(url);
                    UriHead::File
                }
                EncodedHead::Network => UriHead::Network,
                EncodedHead::Other => UriHead::Other,
            },
            h => h,
        };
        let file_url = match head {
            UriHead::File => true,
            UriHead::None => false,
            // network: no path check (D-236)
            UriHead::Network => return Ok(()),
            // a scheme Atrium doesn't read: Unread (D-236), the first one
            // is enough to ask
            UriHead::Other => {
                if unread.is_none() {
                    budget.charge_alloc(s.len())?;
                    *unread = Some(s.as_bytes().to_vec());
                }
                return Ok(());
            }
        };
        if !file_url && s.contains(['\0', '\n', '\r']) {
            return Ok(());
        }
        let tilde = !file_url && s.starts_with("~/") && s.contains(char::is_whitespace);
        if !file_url && !tilde && home_var(s) == HomeVar::No {
            return Ok(());
        }
        // the set's hash and comparison, and its slot, charged first
        budget.charge(s.len() as u64 + 1)?;
        budget.charge_alloc(std::mem::size_of::<&str>() + std::mem::size_of::<u64>())?;
        if !seen.insert(s) {
            return Ok(());
        }
        if out.paths.len() >= MCP_DERIVED_MAX {
            out.over_cap = true;
            return Ok(());
        }
        if file_url {
            if let Some(f) = file_url_paths(decoded_url.as_deref().unwrap_or(s), budget)? {
                if let Some(raw) = f.undecodable
                    && unread.is_none()
                {
                    *unread = Some(raw);
                }
                for p in f.paths {
                    out.push_home_expansion(&p, home, budget, unread)?;
                    out.push(p, budget)?;
                }
            }
        } else if tilde {
            budget.charge((s.len() as u64).saturating_mul(MCP_CANDIDATE_PASSES))?;
            if mcp_candidate(s) == McpCandidate::Path {
                budget.charge(s.len() as u64 + 1)?;
                budget.charge_alloc(
                    s.len() + std::mem::size_of::<&str>() + std::mem::size_of::<u64>(),
                )?;
                tier1_seen.insert(s);
                out.push(s.to_owned(), budget)?;
            }
        } else {
            out.push_home_expansion(s, home, budget, unread)?;
        }
        Ok(())
    };
    for &s in strings {
        if budget.is_exhausted() || out.over_cap {
            break;
        }
        if let Err(e) = step(s, &mut out, &mut seen, &mut unread, budget) {
            record_exhausted(parts, PartId::WholeCall, e.reason);
            break;
        }
    }
    if let Some(raw) = unread {
        // a path a server would open that Atrium can't read is Unread
        // (D-225: it asks in every setting but FullAccess (D-P003))
        parts.push(PartResult {
            part: PartId::WholeCall,
            outcome: PartOutcome::Unread(UnreadReason::UnresolvablePath { path: raw }),
        });
    }
    out
}

// ---------------------------------------------------------------------------
// 4. `ToolSubject::Mcp`
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn evaluate_mcp(
    input: &PolicyInput<'_>,
    rules: &[Rule],
    protected: &ProtectedSet,
    resolver: &dyn PathResolver,
    folds: FoldRules,
    fs_caps: &mut FsCaps,
    budget: &mut ComputeBudget,
    outcome: &mut CallOutcome,
) -> CallEvaluation {
    // Structural caps FIRST (D-150).
    let strings = match collect_json_strings_capped(&input.check.input) {
        Ok(s) => s,
        Err(cap) => {
            outcome.parts.push(PartResult {
                part: PartId::WholeCall,
                outcome: PartOutcome::TooLarge(cap),
            });
            return finalize_too_large(std::mem::take(outcome));
        }
    };

    let mut targets: Vec<Target> = Vec::new();
    if !budget.is_exhausted() {
        // Three tiers, each resolved after the one before (D-226; M1-60
        // round 5), so a later tier never takes an earlier one's budget or
        // file-system caps, and an earlier tier's verdict always stands:
        // - tier 0: `dev`'s `path_like` values, `883f5da`'s exact candidate
        //   set in its order, then `dev`'s best-effort pass on them;
        // - tier 0b: the paths `file:` URIs name and the `$HOME`, `${HOME}`
        //   and `~/` forms (M1 gate round 3, finding 4), at most
        //   `MCP_DERIVED_MAX`, then `dev`'s pass on them; any other URI
        //   scheme but `http(s)`/`ws(s)` is Unread (D-236);
        // - tier 1: the other path-shaped values (a path may contain spaces;
        //   M1 gate round 2, finding 4), at most `MCP_SHAPED_MAX`;
        // - tier 2: bare names (M1-60 round 2, finding 2), at most
        //   `MCP_BARE_NAMES_MAX`.
        // Past a later tier's cap the call has an Unread part, which asks
        // except under FullAccess (D-P003); if the budget runs out there it is
        // Exhausted, which always asks.
        let mut tier0: Vec<String> = Vec::new();
        let mut alloc_err = None;
        for &s in &strings {
            // `dev` read only strings that look like one path (`deny.rs:296`;
            // review 2, finding 5): free text is not a path.
            if let Err(e) = budget.charge((s.len().max(1) as u64).saturating_mul(3)) {
                alloc_err = Some(e);
                break;
            }
            if dev::path_like(s) {
                if let Err(e) = budget
                    .charge(s.len() as u64)
                    .and_then(|()| budget.charge_alloc(s.len() + std::mem::size_of::<String>()))
                {
                    alloc_err = Some(e);
                    break;
                }
                tier0.push(s.to_owned());
            }
        }
        if let Some(e) = alloc_err {
            record_exhausted(&mut outcome.parts, PartId::WholeCall, e.reason);
        }
        resolve_mcp_tier_into(
            &tier0,
            0,
            protected,
            resolver,
            fs_caps,
            budget,
            outcome,
            &mut targets,
        );
        // §2 best-effort: `dev`'s pseudo-uses of the `path_like` strings.
        if !budget.is_exhausted()
            && !strings.is_empty()
            && let Err(e) = dev::check_path_strings(
                &strings,
                input.check.kind,
                protected,
                budget,
                &mut outcome.parts,
            )
        {
            record_exhausted(&mut outcome.parts, PartId::WholeCall, e.reason);
        }

        // Tier 0b, after tier 0's checks so it never takes their budget:
        // the paths `file:` URIs name and the home folder forms expanded
        // (M1 gate round 3, finding 4), resolved by P2 and then checked by
        // `dev`, which reads them whatever their spaces.
        let mut seen: HashSet<&str> = HashSet::new();
        let derived = if budget.is_exhausted() {
            McpDerived::default()
        } else {
            mcp_derived_paths(
                &strings,
                &protected.home,
                budget,
                &mut seen,
                &mut outcome.parts,
            )
        };
        resolve_mcp_tier_into(
            &derived.paths,
            tier0.len(),
            protected,
            resolver,
            fs_caps,
            budget,
            outcome,
            &mut targets,
        );
        if !budget.is_exhausted() && !derived.paths.is_empty() {
            let values: Result<Vec<&str>, Exhausted> = budget
                .charge_alloc(derived.paths.len() * std::mem::size_of::<&str>())
                .map(|()| derived.paths.iter().map(String::as_str).collect());
            if let Err(e) = values.and_then(|values| {
                dev::check_path_values(
                    &values,
                    input.check.kind,
                    protected,
                    budget,
                    &mut outcome.parts,
                )
            }) {
                record_exhausted(&mut outcome.parts, PartId::WholeCall, e.reason);
            }
        }
        let tier1_first = tier0.len() + derived.paths.len();

        // Tiers 1 and 2: each distinct value once (M1-60 round 3,
        // finding 1); the bare names' copies and lookups come after tier 1.
        let mut paths: Vec<String> = Vec::new();
        let mut bare: Vec<&str> = Vec::new();
        let mut shaped_over_cap = false;
        let mut alloc_err = None;
        for &s in &strings {
            if budget.is_exhausted() {
                break;
            }
            if let Err(e) =
                budget.charge((s.len().max(1) as u64).saturating_mul(MCP_CANDIDATE_PASSES))
            {
                alloc_err = Some(e);
                break;
            }
            let candidate = match mcp_candidate(s) {
                McpCandidate::No => continue,
                McpCandidate::Bare => {
                    if let Err(e) = budget.charge_alloc(std::mem::size_of::<&str>()) {
                        alloc_err = Some(e);
                        break;
                    }
                    bare.push(s);
                    continue;
                }
                c => c,
            };
            // the set's hash and comparison, and its slot, charged first
            if let Err(e) = budget.charge(s.len() as u64 + 1).and_then(|()| {
                budget.charge_alloc(std::mem::size_of::<&str>() + std::mem::size_of::<u64>())
            }) {
                alloc_err = Some(e);
                break;
            }
            if !seen.insert(s) {
                continue;
            }
            if paths.len() >= MCP_SHAPED_MAX {
                shaped_over_cap = true;
                continue;
            }
            if let Err(e) = budget
                .charge(s.len() as u64 + 2)
                .and_then(|()| budget.charge_alloc(s.len() + 2 + std::mem::size_of::<String>()))
            {
                alloc_err = Some(e);
                break;
            }
            paths.push(if candidate == McpCandidate::Literal {
                format!("./{s}")
            } else {
                s.to_owned()
            });
        }
        if let Some(e) = alloc_err {
            record_exhausted(&mut outcome.parts, PartId::WholeCall, e.reason);
        }
        resolve_mcp_tier_into(
            &paths,
            tier1_first,
            protected,
            resolver,
            fs_caps,
            budget,
            outcome,
            &mut targets,
        );
        // Tier 2: the bare names, deduplicated and capped, after tier 1.
        let mut names: Vec<String> = Vec::new();
        let mut over_cap = false;
        let mut alloc_err = None;
        if !budget.is_exhausted() {
            for &s in &bare {
                // the set's hash and comparison, and its slot, charged first
                if let Err(e) = budget.charge(s.len() as u64 + 1).and_then(|()| {
                    budget.charge_alloc(std::mem::size_of::<&str>() + std::mem::size_of::<u64>())
                }) {
                    alloc_err = Some(e);
                    break;
                }
                if !seen.insert(s) {
                    continue;
                }
                if names.len() >= MCP_BARE_NAMES_MAX {
                    over_cap = true;
                    break;
                }
                if let Err(e) = budget
                    .charge(s.len() as u64)
                    .and_then(|()| budget.charge_alloc(s.len() + std::mem::size_of::<String>()))
                {
                    alloc_err = Some(e);
                    break;
                }
                names.push(s.to_owned());
            }
        }
        if let Some(e) = alloc_err {
            record_exhausted(&mut outcome.parts, PartId::WholeCall, e.reason);
        }
        resolve_mcp_tier_into(
            &names,
            tier1_first + paths.len(),
            protected,
            resolver,
            fs_caps,
            budget,
            outcome,
            &mut targets,
        );
        if derived.over_cap || shaped_over_cap || over_cap {
            // more values than Atrium reads: the call asks (D-225), except
            // under FullAccess (D-P003)
            outcome.parts.push(PartResult {
                part: PartId::WholeCall,
                outcome: PartOutcome::Unread(UnreadReason::WalkCapReached(FsCap::Stats)),
            });
        }
    }

    let empty_be = BestEffortRecord::default();
    let rule_ctx = RuleEvalContext {
        check: input.check,
        preset: input.preset,
        thread_id: input.thread,
        workspace_id: input.workspace_id,
        units: &[],
        effects: &[],
        best_effort: &empty_be,
        targets: &targets,
        outcomes: &outcome.parts,
        folds: &folds,
    };
    let (rule_coverage, rules_exhausted) = evaluate_rules_reserving_deny(&rule_ctx, rules, budget);
    if let Some(e) = rules_exhausted {
        record_exhausted(&mut outcome.parts, PartId::WholeCall, e.reason);
    }

    let clear = clear_parts(input, false);
    let verdict = decide_recorded(
        outcome,
        &rule_coverage,
        input.preset,
        clear,
        fs_caps,
        budget,
    );
    CallEvaluation {
        verdict,
        outcome: std::mem::take(outcome),
        remember_matcher: None,
    }
}

// ---------------------------------------------------------------------------
// 5. `ToolSubject::None`
// ---------------------------------------------------------------------------

fn evaluate_none(
    input: &PolicyInput<'_>,
    rules: &[Rule],
    folds: FoldRules,
    budget: &mut ComputeBudget,
    mut outcome: CallOutcome,
) -> CallEvaluation {
    let empty_be = BestEffortRecord::default();
    let rule_ctx = RuleEvalContext {
        check: input.check,
        preset: input.preset,
        thread_id: input.thread,
        workspace_id: input.workspace_id,
        units: &[],
        effects: &[],
        best_effort: &empty_be,
        targets: &[],
        outcomes: &outcome.parts,
        folds: &folds,
    };
    let (rule_coverage, rules_exhausted) = evaluate_rules_reserving_deny(&rule_ctx, rules, budget);
    if let Some(e) = rules_exhausted {
        record_exhausted(&mut outcome.parts, PartId::WholeCall, e.reason);
    }

    ensure_exhausted_recorded(budget, &mut outcome.parts);
    // `ToolSubject::None` is allowed in every preset (including Careful),
    // unless a Deny rule or budget exhaustion applies (`dev` `engine.rs:840, 968`).
    let verdict = if let Some((reason, rule_id)) = &rule_coverage.deny {
        PolicyVerdict::Deny {
            reason: reason.clone(),
            rule: Some(rule_id.clone()),
        }
    } else if outcome
        .parts
        .iter()
        .any(|p| matches!(p.outcome, PartOutcome::Exhausted(_)))
    {
        PolicyVerdict::Ask
    } else {
        let rule = rule_coverage.unscoped_any_rule.clone().or_else(|| {
            rule_coverage
                .per_unit
                .first()
                .and_then(|u| u.allow_rule.clone())
        });
        PolicyVerdict::Allow { rule }
    };

    CallEvaluation {
        verdict,
        outcome,
        remember_matcher: None,
    }
}

// ---------------------------------------------------------------------------
// 6. `ToolSubject::Unknown` (§1: Exhausted → Ask everywhere, after HardDeny/Deny)
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn evaluate_unknown(
    input: &PolicyInput<'_>,
    rules: &[Rule],
    protected: &ProtectedSet,
    resolver: &dyn PathResolver,
    folds: FoldRules,
    fs_caps: &mut FsCaps,
    budget: &mut ComputeBudget,
    outcome: &mut CallOutcome,
) -> CallEvaluation {
    // Structural caps FIRST (D-150).
    let strings = match collect_json_strings_capped(&input.check.input) {
        Ok(s) => s,
        Err(cap) => {
            outcome.parts.push(PartResult {
                part: PartId::WholeCall,
                outcome: PartOutcome::TooLarge(cap),
            });
            return finalize_too_large(std::mem::take(outcome));
        }
    };

    // Best-effort lex + best-effort hard-deny pass on extracted strings.
    let mut best_effort = BestEffortRecord::default();
    if !budget.is_exhausted() && !strings.is_empty() {
        match lex_best_effort(&strings, budget) {
            Ok(be) => {
                best_effort = be;
                if let Err(e) = dev::check_command(
                    &best_effort.raw_texts,
                    &best_effort.units,
                    &protected.cwd,
                    input.check.kind,
                    protected,
                    &dev::Hooks::default(),
                    budget,
                    &mut outcome.parts,
                ) {
                    record_exhausted(&mut outcome.parts, PartId::WholeCall, e.reason);
                }
            }
            Err(PartOutcome::TooLarge(cap)) => {
                outcome.parts.push(PartResult {
                    part: PartId::WholeCall,
                    outcome: PartOutcome::TooLarge(cap),
                });
                return finalize_too_large(std::mem::take(outcome));
            }
            Err(other) => {
                record_part_preserving(
                    &mut outcome.parts,
                    PartResult {
                        part: PartId::WholeCall,
                        outcome: other,
                    },
                    budget,
                );
            }
        }
    }
    // M1-67, as for a command line, wherever the budget ran out: before this
    // call, in P1's lexer or in the pass
    if budget.is_exhausted() && !strings.is_empty() {
        dev::check_on_reserve(
            &strings,
            &best_effort.units,
            &protected.cwd,
            input.check.kind,
            protected,
            &dev::Hooks::default(),
            &mut budget.take_hard_deny_reserve(),
            &mut outcome.parts,
        );
    }

    // Also resolve single-token strings and best-effort operands via `resolver`
    // so symlinked credential paths inside Unknown payloads are caught too.
    let mut targets: Vec<Target> = Vec::new();
    if !budget.is_exhausted() {
        let mut candidates: Vec<String> = Vec::new();
        let mut seen: HashSet<&str> = HashSet::new();
        let mut alloc_err = None;
        for &s in &strings {
            if !s.is_empty()
                && !s.contains('\0')
                && candidates.len() < limits::MAX_USES
                && seen.insert(s)
            {
                if let Err(e) = budget.charge(s.len() as u64).and_then(|()| {
                    budget.charge_alloc(
                        s.len() + std::mem::size_of::<String>() + std::mem::size_of::<&str>(),
                    )
                }) {
                    alloc_err = Some(e);
                    break;
                }
                candidates.push(s.to_owned());
            }
        }
        if alloc_err.is_none() {
            'outer: for u in &best_effort.units {
                for w in u.effective_argv.iter().skip(1) {
                    if !w.is_empty()
                        && !w.contains('\0')
                        && candidates.len() < limits::MAX_USES
                        && seen.insert(w.as_str())
                    {
                        if let Err(e) = budget.charge(w.len() as u64).and_then(|()| {
                            budget.charge_alloc(
                                w.len()
                                    + std::mem::size_of::<String>()
                                    + std::mem::size_of::<&str>(),
                            )
                        }) {
                            alloc_err = Some(e);
                            break 'outer;
                        }
                        candidates.push(w.clone());
                    }
                }
            }
        }
        if let Some(e) = alloc_err {
            record_exhausted(&mut outcome.parts, PartId::WholeCall, e.reason);
        }
        if !candidates.is_empty() && !budget.is_exhausted() {
            match resolve_subject_paths(
                &candidates,
                None,
                false,
                AccessMode::ReadWrite,
                protected,
                resolver,
                fs_caps,
                budget,
            ) {
                Ok(resolved) => {
                    outcome.multiply_linked_file |= resolved.multiply_linked_file;
                    outcome.parts.extend(resolved.outcomes);
                    targets = resolved.targets;
                }
                Err(e) => record_exhausted(&mut outcome.parts, PartId::WholeCall, e.reason),
            }
        }
    }

    // §1: `ToolSubject::Unknown` is ALWAYS `Exhausted(UnknownSubject)`.
    outcome.parts.push(PartResult {
        part: PartId::WholeCall,
        outcome: PartOutcome::Exhausted(ExhaustReason::UnknownSubject),
    });

    let rule_ctx = RuleEvalContext {
        check: input.check,
        preset: input.preset,
        thread_id: input.thread,
        workspace_id: input.workspace_id,
        units: &[],
        effects: &[],
        best_effort: &best_effort,
        targets: &targets,
        outcomes: &outcome.parts,
        folds: &folds,
    };
    // The subject is already Exhausted (Ask in every setting), so an extra
    // exhaustion of the rules' run changes nothing.
    let (rule_coverage, _) = evaluate_rules_reserving_deny(&rule_ctx, rules, budget);

    let verdict = decide(outcome, &rule_coverage, input.preset, false);
    CallEvaluation {
        verdict,
        outcome: std::mem::take(outcome),
        remember_matcher: None,
    }
}

// ---------------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------------

/// Rules for a call whose budget may run out (§1 step 3 comes before step 5,
/// §8 "unless a higher step of §1 already decided"; P5 review 1, finding 9).
///
/// The rules run on the call's budget. If it is spent, or runs out during
/// the run, they run again on a reserved budget of their own, sized like a
/// call's, and only that run's winning Deny is kept: an Exhausted part asks
/// in every setting (step 5), so Allow coverage would never be used. The
/// rules see the units and best-effort units found before exhaustion; a
/// unit never lexed can't match. Returns the exhaustion of the call's
/// budget, if this run caused it, for the caller to record.
fn evaluate_rules_reserving_deny(
    ctx: &RuleEvalContext<'_>,
    rules: &[Rule],
    budget: &mut ComputeBudget,
) -> (RuleCoverage, Option<Exhausted>) {
    evaluate_rules_reserving_deny_covering(ctx, rules, AllowRules::Cover, budget)
}

/// [`evaluate_rules_reserving_deny`], with Allow coverage chosen by `allow`
/// (`AllowRules::None` for a call that changes directory, D-218; M1 gate
/// round 2, finding 5).
fn evaluate_rules_reserving_deny_covering(
    ctx: &RuleEvalContext<'_>,
    rules: &[Rule],
    allow: AllowRules,
    budget: &mut ComputeBudget,
) -> (RuleCoverage, Option<Exhausted>) {
    let mut caused = None;
    if !budget.is_exhausted() {
        match evaluate_rules_covering(ctx, rules, allow, budget) {
            Ok(cov) => return (cov, None),
            Err(e) => caused = Some(e),
        }
    }
    // capacity set aside from the call's own budget at its start, not fresh
    // budgets (integrated review 1, finding 3)
    let (mut reserve, mut second) = budget.take_deny_reserve();
    let deny = deny_past_exhaustion_covering(ctx, rules, allow, &mut reserve, &mut second);
    (
        RuleCoverage {
            deny,
            ..RuleCoverage::default()
        },
        caused,
    )
}

/// The winning Deny past the call's exhaustion (review 2, finding 8): every
/// rule on `reserve`, with `dev`'s precedence; if that run itself exhausts
/// (P3's `evaluate_rules` keeps no partial coverage on `Err`), each Deny rule
/// alone, in order, on `second`, and the first that matches is kept. That
/// last reading skips a higher-ranked Allow's suppression, the stricter
/// reading: the call is Exhausted, so without the Deny it asks anyway (§1
/// step 3 before step 5). A Deny found is never dropped; a rule not reached
/// before `second` runs out can't match, so exhaustion creates no Deny.
fn deny_past_exhaustion(
    ctx: &RuleEvalContext<'_>,
    rules: &[Rule],
    reserve: &mut ComputeBudget,
    second: &mut ComputeBudget,
) -> Option<(String, atrium_protocol::policy::RuleId)> {
    deny_past_exhaustion_covering(ctx, rules, AllowRules::Cover, reserve, second)
}

/// [`deny_past_exhaustion`], with Allow coverage on `reserve` chosen by
/// `allow` (`AllowRules::None` for a call that changes directory, D-218).
fn deny_past_exhaustion_covering(
    ctx: &RuleEvalContext<'_>,
    rules: &[Rule],
    allow: AllowRules,
    reserve: &mut ComputeBudget,
    second: &mut ComputeBudget,
) -> Option<(String, atrium_protocol::policy::RuleId)> {
    use atrium_protocol::policy::{RuleDecision, RuleScope};
    if let Ok(cov) = evaluate_rules_covering(ctx, rules, allow, reserve) {
        return cov.deny;
    }
    // `dev`'s precedence among Deny rules: thread over Home over global (§1
    // step 3; P5 round 4, review 3 finding 7), in storage order within a
    // rank. `evaluate_rules` decides whether a thread rule is this thread's.
    let rank = |r: &Rule| match r.scope {
        RuleScope::Thread { .. } => 0,
        RuleScope::Home | RuleScope::Workspace { .. } => 1,
        RuleScope::Global => 2,
    };
    for want in 0..3 {
        for r in rules {
            if second.is_exhausted() {
                return None;
            }
            if r.decision != RuleDecision::Deny || rank(r) != want {
                continue;
            }
            if let Ok(cov) = evaluate_rules(ctx, std::slice::from_ref(r), second)
                && cov.deny.is_some()
            {
                return cov.deny;
            }
        }
    }
    None
}

/// Which roots a recursive read may have and still be a plain read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RootRule {
    /// Home's (`dev` `Home::root_ok`): named, and strictly inside `home`.
    Home,
    /// A workspace thread's (S1): also the working directory, or a folder
    /// outside `home` that doesn't hold it.
    Workspace,
}

impl RootRule {
    fn of(input: &PolicyInput<'_>) -> Self {
        if input.folder.is_some() {
            Self::Workspace
        } else {
            Self::Home
        }
    }
}

/// Whether a recursive search of `canonical` is a plain read under `rule`.
/// Under either, the root is neither `home` nor a folder that holds it, and
/// doesn't equal or contain any protected/store path.
fn recursive_root_ok(
    canonical: &[u8],
    rule: RootRule,
    protected: &ProtectedSet,
    shared: &SharedSensitive,
    budget: &mut ComputeBudget,
) -> Result<bool, Exhausted> {
    let folded = fold_path_listed(canonical, protected.folds, budget)?;
    let home = shared.home_folded();
    let rest = under_bytes(&folded, home);
    match rest {
        Some(b"") => return Ok(false),
        Some(_) => {}
        None if rule == RootRule::Home || under_bytes(home, &folded).is_some() => {
            return Ok(false);
        }
        None => {}
    }

    // Must not equal or contain any Atrium data/protected path.
    for d in shared.data_folded() {
        if under_bytes(d, &folded).is_some() {
            return Ok(false);
        }
    }
    for d in &protected.atrium_protected_paths {
        let df = fold_path_listed(d, protected.folds, budget)?;
        if under_bytes(&df, &folded).is_some() {
            return Ok(false);
        }
    }

    // Every credential file/tree and store is inside `home`.
    let Some(rest) = rest else {
        return Ok(true);
    };

    // Must not equal or contain any credential file/tree, `.ssh`, browser root, or store.
    // Since `folded = home + "/" + rest` with non-empty `rest`, checking whether
    // `home + "/" + rel` lies at or below `folded` is identical to
    // `under_bytes(rel, rest).is_some()` — zero heap allocation.
    budget.charge(
        (CRED_FILES.len()
            + CRED_TREES.len()
            + BROWSER_ROOTS.len()
            + ASK_FILES.len()
            + ASK_TREES.len()
            + ASK_NAME_PREFIXES.len()
            + 2) as u64,
    )?;
    if under_bytes(b".ssh", rest).is_some() {
        return Ok(false);
    }
    for &rel in CRED_FILES
        .iter()
        .chain(CRED_TREES.iter())
        .chain(BROWSER_ROOTS.iter())
    {
        if under_bytes(rel.as_bytes(), rest).is_some() {
            return Ok(false);
        }
    }
    for &(rel, _) in ASK_FILES.iter().chain(ASK_TREES.iter()) {
        if under_bytes(rel.as_bytes(), rest).is_some() {
            return Ok(false);
        }
    }
    for &(dir, _, _) in ASK_NAME_PREFIXES {
        if under_bytes(dir.as_bytes(), rest).is_some() {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Returns `true` if a file tool's paths together exceed `MAX_BYTES` (§1
/// step 1, §8; M1-52 m1): a structural cap, checked before any compute
/// charge (D-150). Stops counting once over the limit.
pub(crate) fn paths_too_large(paths: &[String]) -> bool {
    let mut total = 0usize;
    for p in paths {
        total = total.saturating_add(p.len());
        if total > limits::MAX_BYTES {
            return true;
        }
    }
    false
}

/// Extracts strings (including object keys, matching `dev` `strings_of`) from
/// a JSON payload (`Mcp`/`Unknown`) while enforcing structural caps
/// (`MAX_USES` string count, `MAX_BYTES` total string bytes) BEFORE any
/// compute charge (D-150).
/// Returns `true` if a JSON tool payload (`Mcp` / `Unknown`) exceeds the
/// structural caps (`MAX_USES`, `MAX_BYTES`) before any compute charge (D-150).
pub(crate) fn json_input_too_large(v: &Value) -> bool {
    collect_json_strings_capped(v).is_err()
}

fn collect_json_strings_capped(v: &Value) -> Result<Vec<&str>, Cap> {
    let mut out: Vec<&str> = Vec::new();
    let mut total_bytes: usize = 0;
    let mut nodes: usize = 0;
    let max_nodes = limits::MAX_USES.saturating_mul(4);
    let mut stack: Vec<&Value> = vec![v];
    while let Some(cur) = stack.pop() {
        nodes += 1;
        if nodes > max_nodes {
            return Err(Cap::Uses);
        }
        match cur {
            Value::String(s) => {
                if out.len() >= limits::MAX_USES {
                    return Err(Cap::Uses);
                }
                total_bytes = total_bytes.saturating_add(s.len());
                if total_bytes > limits::MAX_BYTES {
                    return Err(Cap::Bytes);
                }
                out.push(s.as_str());
            }
            Value::Array(arr) => {
                if arr.len() > limits::MAX_USES.saturating_mul(2) {
                    return Err(Cap::Uses);
                }
                for item in arr.iter().rev() {
                    stack.push(item);
                }
            }
            Value::Object(map) => {
                if map.len() > limits::MAX_USES.saturating_mul(2) {
                    return Err(Cap::Uses);
                }
                for (k, val) in map {
                    if out.len() >= limits::MAX_USES {
                        return Err(Cap::Uses);
                    }
                    total_bytes = total_bytes.saturating_add(k.len());
                    if total_bytes > limits::MAX_BYTES {
                        return Err(Cap::Bytes);
                    }
                    out.push(k.as_str());
                    stack.push(val);
                }
            }
            Value::Null | Value::Bool(_) | Value::Number(_) => {}
        }
    }
    Ok(out)
}

fn push_vec_charged<T>(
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
        budget.charge(vec.len().max(1) as u64)?;
        budget.charge_alloc(add_elems.saturating_mul(std::mem::size_of::<T>()))?;
        vec.reserve_exact(new_cap - vec.len());
    }
    vec.push(item);
    Ok(())
}

fn record_part_preserving(
    parts: &mut Vec<PartResult>,
    item: PartResult,
    budget: &mut ComputeBudget,
) {
    if let Err(e) = push_charged(parts, item, budget) {
        record_exhausted(parts, PartId::WholeCall, e.reason);
    }
}

fn ensure_exhausted_recorded(budget: &ComputeBudget, parts: &mut Vec<PartResult>) {
    if budget.is_exhausted() {
        record_exhausted(
            parts,
            PartId::WholeCall,
            budget
                .exhausted_reason()
                .unwrap_or(ExhaustReason::ComputeBudget),
        );
    }
}

fn record_exhausted(parts: &mut Vec<PartResult>, part: PartId, reason: ExhaustReason) {
    if !parts
        .iter()
        .any(|r| matches!(r.outcome, PartOutcome::Exhausted(_)))
    {
        parts.push(PartResult {
            part,
            outcome: PartOutcome::Exhausted(reason),
        });
    }
}

/// The command's uses for `MAX_USES` (§1 step 1, §8): operand words and
/// redirects with a file target, as on `dev`. Descriptor duplications and
/// closes (`2>&1`, `>&-`) name no file and don't count (integrated review 2,
/// finding 3).
fn command_uses(units: &[CommandUnit]) -> usize {
    units
        .iter()
        .map(|u| {
            u.argv.len().saturating_sub(1)
                + u.redirects.iter().filter(|r| r.target().is_some()).count()
        })
        .fold(0usize, usize::saturating_add)
}

fn finalize_too_large(outcome: CallOutcome) -> CallEvaluation {
    let rule_coverage = RuleCoverage::default();
    let verdict = decide(&outcome, &rule_coverage, Preset::Home, false);
    CallEvaluation {
        verdict,
        outcome,
        remember_matcher: None,
    }
}

/// The winning Deny for a command whose reading ran out of budget before
/// P1 finished (§1 step 3 before step 5, §8): the line is read and its
/// units classified on the first half of the call's Deny reserve, and
/// `deny_past_exhaustion` runs on the second. A rule not reached before
/// either half runs out can't match, so exhaustion creates no Deny; the
/// call stays Exhausted otherwise (Ask everywhere, §2).
fn deny_after_parse_exhaustion(
    input: &PolicyInput<'_>,
    rules: &[Rule],
    line: &str,
    folds: FoldRules,
    budget: &mut ComputeBudget,
    outcome: CallOutcome,
) -> CallEvaluation {
    let (mut read, mut second) = budget.take_deny_reserve();
    let mut outcome = outcome;
    // §1 step 1 beats step 5: a cap the line exceeds on this second read is
    // TooLarge, never Exhausted (integrated review 2, finding 2).
    let parsed = match crate::policy::v4::units::build_units(line, &folds, &mut read) {
        Ok(p) if command_uses(&p.units) > limits::MAX_USES => {
            outcome.parts.push(PartResult {
                part: PartId::WholeCall,
                outcome: PartOutcome::TooLarge(Cap::Uses),
            });
            return finalize_too_large(outcome);
        }
        Ok(p) => Some(p),
        Err(PartOutcome::TooLarge(cap)) => {
            outcome.parts.push(PartResult {
                part: PartId::WholeCall,
                outcome: PartOutcome::TooLarge(cap),
            });
            return finalize_too_large(outcome);
        }
        Err(_) => None,
    };
    let (units, best_effort) = parsed.map_or_else(Default::default, |p| (p.units, p.best_effort));
    let effects: Option<Vec<ToolEffects>> = units
        .iter()
        .map(|u| classify_unit(u, &folds, &mut read).ok())
        .collect();
    // the rules see the units only with every unit's effects
    let (units, effects) = match effects {
        Some(e) => (units, e),
        None => (vec![], vec![]),
    };
    let rule_ctx = RuleEvalContext {
        check: input.check,
        preset: input.preset,
        thread_id: input.thread,
        workspace_id: input.workspace_id,
        units: &units,
        effects: &effects,
        best_effort: &best_effort,
        targets: &[],
        outcomes: &outcome.parts,
        folds: &folds,
    };
    let deny = deny_past_exhaustion(&rule_ctx, rules, &mut read, &mut second);
    let rule_coverage = RuleCoverage {
        deny,
        ..RuleCoverage::default()
    };
    let verdict = decide(&outcome, &rule_coverage, input.preset, false);
    CallEvaluation {
        verdict,
        outcome,
        remember_matcher: None,
    }
}

#[allow(clippy::too_many_arguments)]
fn finalize_exhausted_or_ask(
    input: &PolicyInput<'_>,
    rules: &[Rule],
    folds: FoldRules,
    units: &[CommandUnit],
    effects: &[ToolEffects],
    targets: &[Target],
    best_effort: &BestEffortRecord,
    budget: &mut ComputeBudget,
    outcome: CallOutcome,
    home_readonly_all: bool,
) -> CallEvaluation {
    let rule_ctx = RuleEvalContext {
        check: input.check,
        preset: input.preset,
        thread_id: input.thread,
        workspace_id: input.workspace_id,
        units,
        effects,
        best_effort,
        targets,
        outcomes: &outcome.parts,
        folds: &folds,
    };
    // The outcome already holds an Exhausted part, so a further exhaustion
    // in the rules' run changes nothing.
    let (rule_coverage, _) = evaluate_rules_reserving_deny(&rule_ctx, rules, budget);
    // Nothing here ran the best-effort pass or the directory-change checks,
    // so no setting allows it, FullAccess included (D-P003 keeps both first).
    let verdict = match decide(&outcome, &rule_coverage, input.preset, home_readonly_all) {
        PolicyVerdict::Allow { .. } => PolicyVerdict::Ask,
        verdict => verdict,
    };
    CallEvaluation {
        verdict,
        outcome,
        remember_matcher: None,
    }
}
