//! Command-line target resolution (`resolve_command_targets`) and file-tool /
//! search-tool subject path resolution (`resolve_subject_paths`) (contract §5, §8).

use std::borrow::Cow;
use std::collections::HashMap;

use crate::policy::limits;
use crate::policy::model::{
    AccessMode, ByteProvenance, Cap, CodeExecution, CommandUnit, ComputeBudget,
    DerivedDestinations, ExhaustReason, Exhausted, FileType, FilterDialect, FoldRules, FsCap,
    FsCaps, FsIoError, Hit, HitMatch, HitSource, ModelRedirect, OperandRole, PartId, PartOutcome,
    PartResult, PipelineId, ProtectedSet, ResolveError, ResolvedCallPaths, SearchFilter, Separator,
    Target, TargetOrigin, TargetResolution, ToolEffects, UnitIndex, UnreadReason, ValueRole, Word,
    WrapperKind,
};
use crate::policy::v4::lex::fold_command_word;
use crate::policy::v4::paths::PathResolver;
use crate::policy::v4::paths::glob::expand_shell_glob_written;
use crate::policy::v4::paths::recursive::{
    check_filter_on_root, check_recursive_root_impl, check_root_holds_protected,
    check_tree_root_impl, filter_name_hits, names_over_probes, walk_filters_alone,
};
use crate::policy::v4::tools::{
    SearchDoubt, read_search_in_doubt, unknown_runner_options, vec_push_budgeted,
};

/// The tool a recursive unit names when it reads whole trees rather than
/// searching them: P3 gives every search a filter dialect, and the tree
/// readers (`tar`, `zip -r`, `cp -r`, `rsync`, `diff -r`, `git diff
/// --no-index`) none (M1 gate round 2, Neon findings 1 and 3).
fn tree_reader_of(e: &ToolEffects) -> Option<&'static str> {
    (e.reads_recursively && e.filter_dialect.is_none())
        .then(|| e.tool_name.unwrap_or("tree reader"))
}
use crate::policy::v4::paths::resolve::{
    join_bytes, resolve_literal_impl, resolve_word_literal, word_entry_path, word_spelling,
};
use crate::policy::v4::paths::sensitive::{
    ChargedRecord, RootAliases, SharedSensitive, extend_charged, fold_listed_component,
    fold_path_listed, lexical_spelling, origin_to_part, other_spellings, push_charged,
    push_target_records, under_bytes,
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
/// literally `set`, P1 removed no wrapper, no word comes right after or
/// inside a dropped parenthesis, and `set_sets_state` reads it as setting
/// nothing.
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
                !u.argv.iter().any(|w| w.after_paren() || w.in_subshell())
            }
            && !set_sets_state(&u.argv, 0, budget)?;
        out.push(harmless);
    }
    Ok(out)
}

/// D-P011: the hard-deny hits of a search's word that the model reads as no
/// path (a flag, a flag's value, the pattern): the word itself (its glob's
/// matches when unquoted), the value of a `--name=value`, and each tail of a
/// short cluster (`-fFILE`), since the model's flag tables may be wrong about
/// where a file starts. They are tagged [`HitSource::SearchWord`], which
/// FullAccess skips; nothing else about the word counts. The checks spend
/// filesystem caps of their own, so they never pad the call.
#[allow(clippy::too_many_arguments)]
fn search_word_hits(
    word: &Word,
    part: &PartId,
    origin: &TargetOrigin,
    (cwd, written): (&[u8], &[u8]),
    words: &mut SearchWords,
    (protected, resolver): (&ProtectedSet, &dyn PathResolver),
    aliases: &mut RootAliases,
    budget: &mut ComputeBudget,
    found: &mut Vec<PartResult>,
) -> Result<(), Exhausted> {
    let raw = word.literal_bytes();
    budget.charge(raw.len() as u64 + 1)?;
    let mut targets: Vec<Target> = Vec::new();
    if word.has_unquoted_glob() {
        // each glob word once per cwd in a call (finding 1)
        // the lookup allocates nothing; a new key's memory (a keyed hash
        // and its table slot) is charged before it is kept (round 10,
        // finding 3)
        budget.charge((cwd.len() + 2 * raw.len()) as u64 + 1)?;
        let key = std::hash::BuildHasher::hash_one(&words.hasher, (0u8, cwd, word));
        if words.seen.contains(&key) {
            return Ok(());
        }
        budget.charge_alloc(SEARCH_SLOT)?;
        words.seen.insert(key);
        let (exp, _) = expand_shell_glob_written(
            word,
            cwd,
            written,
            &protected.home,
            part.clone(),
            AccessMode::Read,
            resolver,
            &mut words.caps,
            budget,
        )?;
        // a `**` match the shell may make is checked too, as a match
        // (finding 3; P2 never counts a variant as a hit)
        targets = exp.exact_matches;
        let mut variants = exp.variant_only_matches;
        for v in &mut variants {
            v.origin = origin.clone();
        }
        extend_charged(&mut targets, variants, budget)?;
    } else {
        // the word, then the places a flag table could be wrong about: a
        // `--name=value`'s value, and a value attached after each of the
        // first 64 option letters of a short cluster, as `attached_values`
        // reads them (finding 1). A tail's `~` is no tilde to the shell
        // (`--regexp=~/x`), so it is read from the cwd.
        // at most 66 candidates, borrowed from the word: each charged as
        // it is kept
        let slot = std::mem::size_of::<(&[u8], bool)>();
        let mut candidates: Vec<(&[u8], bool)> = Vec::new();
        budget.charge_alloc(slot)?;
        candidates.push((raw, true));
        if let Some(rest) = raw.strip_prefix(b"--") {
            if let Some(eq) = rest.iter().position(|&b| b == b'=') {
                budget.charge_alloc(slot)?;
                candidates.push((&rest[eq + 1..], false));
            }
        } else if raw.starts_with(b"-") {
            let last = raw.len().min(SEARCH_MAX_LETTERS + 1);
            for start in 2..=last {
                if !raw[start - 1].is_ascii_alphanumeric() {
                    break;
                }
                let from = if raw.get(start) == Some(&b'=') {
                    start + 1
                } else {
                    start
                };
                if from < raw.len() {
                    budget.charge_alloc(slot)?;
                    candidates.push((&raw[from..], false));
                }
            }
        }
        for (cand, whole) in candidates {
            // a longer pathname, or a longer first name, fails with
            // `ENAMETOOLONG` before it names anything
            let first = cand.split(|&b| b == b'/').next().unwrap_or(&[]);
            if cand.is_empty() || cand.len() > SEARCH_MAX_PATH || first.len() > SEARCH_MAX_NAME {
                continue;
            }
            let tilde = whole && word.starts_with_unquoted_tilde();
            // each (cwd, text, tilde) once in a call (finding 2)
            budget.charge((cwd.len() + cand.len()) as u64 + 1)?;
            let key = std::hash::BuildHasher::hash_one(&words.hasher, (1u8, cwd, cand, tilde));
            if words.seen.contains(&key) {
                continue;
            }
            budget.charge_alloc(SEARCH_SLOT)?;
            words.seen.insert(key);
            // a relative word whose first name isn't in the cwd names no
            // path: one `lstat`, no resolution (§8, linear in the line)
            if !tilde && !first_name_exists(cand, cwd, resolver, &mut words.caps, budget)? {
                continue;
            }
            let t = if whole {
                resolve_word_literal(
                    word,
                    cwd,
                    &protected.home,
                    origin.clone(),
                    AccessMode::Read,
                    resolver,
                    &mut words.caps,
                    budget,
                )?
            } else {
                let mut rel: Vec<u8> = Vec::new();
                budget.charge_alloc(cand.len() + 2)?;
                if cand.starts_with(b"~") {
                    rel.extend_from_slice(b"./");
                }
                rel.extend_from_slice(cand);
                resolve_literal_impl(
                    &rel,
                    cwd,
                    &protected.home,
                    origin.clone(),
                    AccessMode::Read,
                    resolver,
                    &mut words.caps,
                    budget,
                )?
            };
            push_charged(&mut targets, t, budget)?;
        }
    }
    for t in &targets {
        push_target_records(
            t,
            protected,
            resolver,
            &mut words.caps,
            budget,
            aliases,
            found,
            false,
        )?;
    }
    Ok(())
}

/// D-P011's check over a call: what it looked at, what it may still spend,
/// and what it found. One for the words read as no path, which spends a
/// share of the call's budget, and one for the words that became paths
/// through a doubt ([`InDoubt`]).
struct SearchWords {
    /// What the check already looked at in this call, each once: a glob
    /// word by cwd, and a text by cwd and by whether it is read as a `~`
    /// (M2S1-06 round 9, finding 2). Kept as hashes keyed for the call, so
    /// a key's memory doesn't grow with the line (round 10, finding 3).
    seen: std::collections::HashSet<u64>,
    hasher: std::hash::RandomState,
    /// What is left of the check's budget for the call (units, bytes).
    left: (u64, usize),
    /// The check's records (its hard-deny hits), charged to its own budget;
    /// they join the call's at the end of P2 (round 12).
    outcomes: Vec<PartResult>,
    /// The first word the check ran out on, and why.
    exhausted: Option<(PartId, ExhaustReason)>,
    /// The check's filesystem caps, one set for the call (round 9, finding
    /// 1).
    caps: FsCaps,
}

impl SearchWords {
    fn new(left: (u64, usize), caps: FsCaps) -> Self {
        Self {
            seen: std::collections::HashSet::new(),
            hasher: std::hash::RandomState::new(),
            left,
            outcomes: Vec::new(),
            exhausted: None,
            caps,
        }
    }

    /// Checks one word on at most `most` of what is left, and gives back
    /// what that spent.
    fn check(
        &mut self,
        word: &Word,
        (unit, argv_index): (UnitIndex, usize),
        cwd: (&[u8], &[u8]),
        most: (u64, usize),
        on: (&ProtectedSet, &dyn PathResolver),
        aliases: &mut RootAliases,
    ) -> (u64, usize) {
        let part = PartId::Operand { unit, argv_index };
        let origin = TargetOrigin::Operand { unit, argv_index };
        let (units_cap, alloc_cap) = (self.left.0.min(most.0), self.left.1.min(most.1));
        let mut sub = ComputeBudget::new(units_cap, alloc_cap);
        let mut found: Vec<PartResult> = Vec::new();
        let done = search_word_hits(
            word, &part, &origin, cwd, self, on, aliases, &mut sub, &mut found,
        );
        found.retain(|r| matches!(r.outcome, PartOutcome::HardDenyHit(_)));
        for r in &mut found {
            r.part = part.clone();
            if let PartOutcome::HardDenyHit(hit) = &mut r.outcome {
                hit.source = HitSource::SearchWord;
                hit.part = part.clone();
            }
        }
        // on the share: a hard-deny hit is kept even when it is spent
        let recorded = extend_charged(&mut self.outcomes, found, &mut sub);
        let spent = (
            units_cap - sub.remaining_units(),
            alloc_cap - sub.remaining_alloc_bytes(),
        );
        self.left = (units_cap - spent.0, alloc_cap - spent.1);
        let reason = match (done, recorded) {
            (Err(e), _) | (_, Err(e)) => Some(e.reason),
            _ => self.caps.padded().then_some(ExhaustReason::FilesystemCaps),
        };
        if let Some(reason) = reason {
            self.exhausted.get_or_insert((part, reason));
        }
        spent
    }
}

/// D-P011's most option letters a value may follow in a short cluster, as
/// `attached_values` reads them (M2S1-06 round 9, finding 1).
const SEARCH_MAX_LETTERS: usize = 64;
/// Linux's `PATH_MAX`: a longer pathname names nothing.
const SEARCH_MAX_PATH: usize = 4096;
/// `NAME_MAX`: a longer name names nothing.
const SEARCH_MAX_NAME: usize = 255;
/// D-P011's compute for the call, at most (an eighth of the call's, as the
/// speculative pass's): it is carved out of what is left and charged back,
/// so the check never exhausts the call (round 9, finding 1).
const SEARCH_UNITS: u64 = limits::COMPUTE_BUDGET_UNITS / 8;
const SEARCH_ALLOC: usize = limits::COMPUTE_BUDGET_ALLOC_BYTES / 8;
/// A dedupe table's memory per kept key: the hash and its slot.
const SEARCH_SLOT: usize = 32;

/// Runs D-P011's check on one word. The check has one budget for the
/// call, carved once out of the call's (at most an eighth of it, as the
/// speculative pass's), and each word's share is at most an eighth of what
/// the call has left at that word (round 11). Its records go to a list of
/// its own, charged to that share, and join the call's at the end of P2
/// (round 12), so the check spends nothing of the call's beyond its share
/// and never exhausts the call. When it runs out of its budget or its caps,
/// the word is Exhausted (the call asks, in every setting: the line controls
/// the cost, D-P003) and no later search word is checked; a hit found before
/// that still stands (§8; round 10).
fn check_search_word(
    word: &Word,
    unit: UnitIndex,
    argv_index: usize,
    cwd: (&[u8], &[u8]),
    ctx: &mut ExecCtx<'_>,
) {
    let most = (
        ctx.budget.remaining_units() / 8,
        ctx.budget.remaining_alloc_bytes() / 8,
    );
    let (units_spent, alloc_spent) = ctx.search.check(
        word,
        (unit, argv_index),
        cwd,
        most,
        (ctx.protected, ctx.resolver),
        ctx.aliases,
    );
    // at most an eighth of what is left: these always fit
    let charged = ctx
        .budget
        .charge(units_spent)
        .and_then(|()| ctx.budget.charge_alloc(alloc_spent));
    debug_assert!(charged.is_ok(), "D-P011's share fits the call's budget");
}

/// What the searches of a call that have an unknown option, or one out of
/// its place, may do beside what their effects say ([`SearchDoubt`]),
/// checked for hard denies only (issue 122). It runs after the call's own
/// checks and doesn't repeat them, on one extra budget as large as the
/// call's: without it, the options that became paths would spend what finds
/// a hard deny, and ordinary searches would newly ask. When the call may be
/// read twice ([`is_second_reading`]), each reading has half of it. Each
/// stage has a share, so none starves the next: a quarter for the protected
/// names, an eighth for D-P011's words, a quarter for the paths, and what is
/// left for the walks of the filters.
///
/// A stage that runs out makes the call Exhausted, as the same filter does
/// without the option (D-P003); what it found before still stands.
struct InDoubt<'a> {
    protected: &'a ProtectedSet,
    resolver: &'a dyn PathResolver,
    left: ComputeBudget,
    /// The call's caps, for a fresh set in each stage.
    caps: &'a FsCaps,
    aliases: RootAliases,
    /// Hard denies, each (id, source) once: enough for every verdict, and a
    /// long line's can't spend the budget of the checks after P2.
    hits: Vec<PartResult>,
    exhausted: Option<ExhaustReason>,
}

/// What a stage of [`InDoubt`] works with.
struct Stage<'a> {
    protected: &'a ProtectedSet,
    resolver: &'a dyn PathResolver,
    budget: ComputeBudget,
    caps: FsCaps,
    aliases: &'a mut RootAliases,
    found: Vec<PartResult>,
}

impl InDoubt<'_> {
    /// Runs one stage on at most `most` of what is left. A stage has no way
    /// to spend more: it only sees its own budget.
    fn stage(
        &mut self,
        most: (u64, usize),
        run: impl FnOnce(&mut Stage<'_>) -> Result<(), Exhausted>,
    ) {
        let units = most.0.min(self.left.remaining_units());
        let alloc = most.1.min(self.left.remaining_alloc_bytes());
        let mut stage = Stage {
            protected: self.protected,
            resolver: self.resolver,
            budget: ComputeBudget::new(units, alloc),
            caps: self.caps.fresh(),
            aliases: &mut self.aliases,
            found: Vec::new(),
        };
        let done = run(&mut stage);
        let Stage {
            budget,
            caps,
            found,
            ..
        } = stage;
        let ran_out = done.err().map(|e| e.reason).or(budget.exhausted_reason());
        let padded = || caps.padded().then_some(ExhaustReason::FilesystemCaps);
        self.exhausted = self.exhausted.or(ran_out).or_else(padded);
        self.spend(units - budget.remaining_units());
        self.spend_alloc(alloc - budget.remaining_alloc_bytes());
        self.keep(found);
    }

    /// Takes off what a share spent: never more than is left.
    fn spend(&mut self, units: u64) {
        let _ = self.left.charge(units.min(self.left.remaining_units()));
    }

    fn spend_alloc(&mut self, bytes: usize) {
        let most = self.left.remaining_alloc_bytes();
        let _ = self.left.charge_alloc(bytes.min(most));
    }

    fn keep(&mut self, found: Vec<PartResult>) {
        for r in found {
            let PartOutcome::HardDenyHit(hit) = &r.outcome else {
                continue;
            };
            let same = |k: &PartResult| {
                matches!(&k.outcome, PartOutcome::HardDenyHit(h)
                    if (h.hard_deny_id, h.source) == (hit.hard_deny_id, hit.source))
            };
            if !self.hits.iter().any(same) {
                self.hits.push(r);
            }
        }
    }
}

impl ChargedRecord for Cow<'_, Target> {}

/// A search in doubt, with where it runs and what it may read.
struct DoubtedSearch<'a> {
    unit: &'a CommandUnit,
    eff: &'a ToolEffects,
    doubt: SearchDoubt,
    /// The cwd (real, written) its relative words are looked up in: its own
    /// when `known`, else the last one the model knew (D-206).
    cwd: Option<(&'a [u8], &'a [u8])>,
    known: bool,
    /// What it may read, each path once: what its words name and, for a
    /// tree search, the cwd.
    roots: Vec<Cow<'a, Target>>,
}

impl DoubtedSearch<'_> {
    fn role(&self, i: usize) -> OperandRole {
        let role = self.eff.roles.get(i).copied();
        role.unwrap_or(OperandRole::Path)
    }

    /// The trees the filters its effects leave out may narrow: those it
    /// names and, when it may name none, the cwd.
    fn searched(&self) -> impl Iterator<Item = &Target> {
        let none = self.doubt.may_name_no_tree;
        let trees = self.roots.iter().map(AsRef::as_ref);
        trees.filter(move |root| self.doubt.recursive && (none || !is_cwd(root)))
    }

    /// Whether some reading makes more of `root` than the effects, so the
    /// call's own check of it isn't enough: it follows more links, reads
    /// the tree below it, or walks a cwd that was only looked at (D-P010).
    fn reads_more(&self, root: &Target) -> bool {
        let (eff, doubt) = (self.eff, &self.doubt);
        doubt.recursive != eff.reads_recursively
            || doubt.links != eff.links
            || (is_cwd(root)
                && doubt.may_name_no_tree
                && !eff.cwd_read_too
                && (1..self.unit.argv.len()).any(|i| is_recursive_root_role(self.role(i))))
    }
}

/// [`InDoubt`]'s checks on the call's searches, after the call's own pass,
/// which left what it resolved in `out`. `finished` is false when that pass
/// ran out: the options that became paths cost it far more than as options,
/// so the paths it didn't get to are looked at here. `read` marks the units
/// it read. `half`: the call may be read twice ([`is_second_reading`]), so
/// half of the extra budget is the other reading's. Gives the hard denies
/// found, and why a stage ran out, if one did.
#[allow(clippy::too_many_arguments)]
fn searches_in_doubt(
    (units, effects, read): (&[CommandUnit], &[ToolEffects], &[bool]),
    start: &[u8],
    half: bool,
    finished: bool,
    protected: &ProtectedSet,
    resolver: &dyn PathResolver,
    caps: &FsCaps,
    out: &ResolvedCallPaths,
) -> (Vec<PartResult>, Option<ExhaustReason>) {
    let doubtful: Vec<(&CommandUnit, &ToolEffects)> = units
        .iter()
        .zip(effects)
        .zip(read)
        .filter(|((_, e), read)| **read && e.search_words && !e.unread.is_empty())
        .map(|(search, _)| search)
        .collect();
    if doubtful.is_empty() {
        return (Vec::new(), None);
    }
    let readings = if half { 2 } else { 1 };
    let units = limits::COMPUTE_BUDGET_UNITS / readings;
    let alloc = limits::COMPUTE_BUDGET_ALLOC_BYTES / readings as usize;
    #[cfg(test)]
    EXTRA_BUDGETS.with_borrow_mut(|given| given.push(units));
    let (quarter, eighth) = ((units / 4, alloc / 4), (units / 8, alloc / 8));
    let mut run = InDoubt {
        protected,
        resolver,
        left: ComputeBudget::new(units, alloc),
        caps,
        aliases: RootAliases::default(),
        hits: Vec::new(),
        exhausted: None,
    };
    let mut searches: Vec<DoubtedSearch<'_>> = Vec::new();
    // 1. The names a filter selects, on every tree, before any walk: a big
    //    tree named first can't hide them.
    run.stage(quarter, |s| {
        read_doubts(&doubtful, out, &mut s.budget, &mut searches)?;
        if searches.is_empty() {
            return Ok(());
        }
        let shared = SharedSensitive::for_protected_budgeted(s.protected, &mut s.budget)?;
        let probes = shared.hard_deny_probes(&mut s.budget)?;
        if finished {
            expanded_roots(out, &mut searches, &mut s.budget)?;
        }
        let mut ways = Ways {
            probes: &probes,
            cwd: None,
            names: Vec::new(),
        };
        for search in &mut searches {
            doubt_roots(search, !finished, start, &mut ways, s)?;
        }
        for search in &searches {
            filter_names(search, &probes, s)?;
        }
        for search in &searches {
            tail_path_hits(search, start, &mut ways, s)?;
        }
        Ok(())
    });
    // 2. D-P011's words, 3. the paths, 4. the walks of the filters: plain
    //    names on every tree, then patterns, which may select a whole one.
    run.stage(eighth, |s| doubt_words(&searches, start, s));
    run.stage(quarter, |s| doubt_path_hits(&searches, finished, s));
    run.stage((u64::MAX, usize::MAX), |s| {
        for kind in 0..2 {
            for search in &searches {
                let filters = &search.doubt.filters[kind];
                for root in search.searched().filter(|_| !filters.is_empty()) {
                    walk_filters_alone(
                        root,
                        filters,
                        s.protected,
                        s.resolver,
                        &mut s.caps,
                        &mut s.budget,
                        s.aliases,
                        &mut s.found,
                    )?;
                    s.budget.charge(0)?;
                }
            }
        }
        Ok(())
    });
    (run.hits, run.exhausted)
}

/// Whether a walk stopped at a cap that all the walks of a call share. The
/// words of a long line that name nothing spend those too, before the tree
/// that is searched. (A tree with too many entries stops at its own.)
fn walk_ran_short(r: &PartResult) -> bool {
    matches!(
        r.outcome,
        PartOutcome::Unread(UnreadReason::WalkCapReached(
            FsCap::DirOpens | FsCap::Stats | FsCap::LinkReads | FsCap::Canonicalizations
        ))
    )
}

/// Reads the words of each search again, and where P2 ran it.
fn read_doubts<'a>(
    doubtful: &[(&'a CommandUnit, &'a ToolEffects)],
    out: &'a ResolvedCallPaths,
    budget: &mut ComputeBudget,
    searches: &mut Vec<DoubtedSearch<'a>>,
) -> Result<(), Exhausted> {
    let last_known = &out.unit_last_known_cwds;
    for &(unit, eff) in doubtful {
        budget.charge((out.unit_cwds.len() + last_known.len()) as u64 + 1)?;
        let of_unit = |(u, c, w): &'a (UnitIndex, Vec<u8>, Vec<u8>)| {
            (*u == unit.index).then_some((c.as_slice(), w.as_slice()))
        };
        let own = out.unit_cwds.iter().find_map(of_unit);
        let cwd = own.or_else(|| last_known.iter().find_map(of_unit));
        let Some(doubt) = read_search_in_doubt(unit, eff, budget)? else {
            continue;
        };
        budget.charge_alloc(std::mem::size_of::<DoubtedSearch<'_>>() * 2 + 64)?;
        searches.push(DoubtedSearch {
            unit,
            eff,
            doubt,
            known: own.is_some(),
            cwd,
            roots: Vec::new(),
        });
    }
    Ok(())
}

/// D-P011's check on the words that became paths.
fn doubt_words(
    searches: &[DoubtedSearch<'_>],
    start: &[u8],
    s: &mut Stage<'_>,
) -> Result<(), Exhausted> {
    // no share of its own: a word may spend what the stage has left
    let mut words = SearchWords::new((u64::MAX, usize::MAX), s.caps.clone());
    for search in searches {
        // a word with any other role is checked by `check_search_word`,
        // which doesn't reach the values behind an unknown letter
        let doubt = &search.doubt;
        let whole = (doubt.words.iter()).filter(|&&i| is_path_role(search.role(i)));
        let tails = doubt.tails.iter().filter(|t| !t.path);
        for (i, from) in whole
            .map(|&i| (i, 0))
            .chain(tails.map(|t| (t.word, t.from)))
        {
            let mut word = &search.unit.argv[i];
            let tail;
            if from > 0 {
                let Some(cut) = tail_word(word, from, &mut s.budget)? else {
                    continue;
                };
                tail = cut;
                word = &tail;
            }
            let cwd = match search.cwd {
                Some(here) if search.known => here,
                _ if is_absolute_or_tilde(word) => (start, start),
                // the unit is Unread already, as for `check_search_word`
                _ => continue,
            };
            let most = (s.budget.remaining_units(), s.budget.remaining_alloc_bytes());
            let on = (s.protected, s.resolver);
            let (units, alloc) =
                words.check(word, (search.unit.index, i), cwd, most, on, s.aliases);
            s.found.append(&mut words.outcomes);
            s.budget.charge(units)?;
            s.budget.charge_alloc(alloc)?;
            if let Some((_, reason)) = words.exhausted {
                return Err(Exhausted { reason });
            }
        }
    }
    Ok(())
}

// The extra budget each reading of this thread's calls had for its searches
// in doubt: a call never has more than one in all.
#[cfg(test)]
thread_local! {
    pub(crate) static EXTRA_BUDGETS: std::cell::RefCell<Vec<u64>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// What P2 expanded the glob words of the searches to.
fn expanded_roots<'a>(
    out: &'a ResolvedCallPaths,
    searches: &mut [DoubtedSearch<'a>],
    budget: &mut ComputeBudget,
) -> Result<(), Exhausted> {
    let targets = out.targets.iter().chain(&out.last_known_targets);
    budget.charge((out.targets.len() + out.last_known_targets.len() + searches.len()) as u64)?;
    budget.charge_alloc(searches.len() * 48 + 48)?;
    let of_unit: HashMap<UnitIndex, usize> = searches
        .iter()
        .enumerate()
        .map(|(n, s)| (s.unit.index, n))
        .collect();
    for t in targets {
        let (TargetOrigin::Operand { unit, argv_index }
        | TargetOrigin::ExpandedFrom {
            source: PartId::Operand { unit, argv_index },
            variant_only: false,
        }) = &t.origin
        else {
            continue;
        };
        let Some(&n) = of_unit.get(unit) else {
            continue;
        };
        let word = &searches[n].unit.argv[*argv_index];
        budget.charge(word.len() as u64 + 1)?;
        if word.has_unquoted_glob()
            && is_recursive_root_role(searches[n].role(*argv_index))
            && matches!(t.resolution, TargetResolution::Resolved { .. })
        {
            push_charged(&mut searches[n].roots, Cow::Borrowed(t), budget)?;
        }
    }
    Ok(())
}

/// Adds to the roots of a search what its words name (its glob words only
/// with `globs`: P2 may have expanded them) and, for a tree search, the cwd
/// (D-P010); then keeps each path once. The roots found before the budget is
/// spent stay.
fn doubt_roots<'a>(
    search: &mut DoubtedSearch<'a>,
    globs: bool,
    start: &'a [u8],
    ways: &mut Ways<'a, '_>,
    s: &mut Stage<'_>,
) -> Result<(), Exhausted> {
    let unit = search.unit.index;
    let named: Vec<usize> = (1..search.unit.argv.len())
        .filter(|&i| is_recursive_root_role(search.role(i)))
        .collect();
    s.budget.charge(search.unit.argv.len() as u64 + 1)?;
    s.budget.charge_alloc(named.len() * 8)?;
    let from = search.cwd.unwrap_or((start, start));
    let trees = search.doubt.recursive && search.cwd.is_some();
    let cwd = trees.then_some(None);
    for subject in named.iter().map(|&i| Some(i)).chain(cwd) {
        let word = subject.map(|i| &search.unit.argv[i]);
        if let Some(w) = word {
            s.budget.charge(2 * w.len() as u64 + 1)?;
            let anywhere = is_absolute_or_tilde(w);
            if !anywhere && search.cwd.is_none() || !globs && w.has_unquoted_glob() {
                continue;
            }
            // most words of a long line are options and their values, which
            // name nothing here: one `lstat` each, so they can't spend the
            // budget before the tree that is searched
            if !anywhere && !w.has_unquoted_glob() && !may_name(w, from.0, ways, s)? {
                continue;
            }
        }
        let (part, origin) = match subject {
            Some(argv_index) => (
                PartId::Operand { unit, argv_index },
                TargetOrigin::Operand { unit, argv_index },
            ),
            None => (
                PartId::Unit(unit),
                TargetOrigin::ImplicitCwd { unit: Some(unit) },
            ),
        };
        let (targets, _) = subject_targets(
            word,
            from,
            &part,
            origin,
            AccessMode::Read,
            &s.protected.home,
            s.resolver,
            &mut s.caps,
            &mut s.budget,
        )?;
        for root in targets {
            if matches!(root.resolution, TargetResolution::Resolved { .. }) {
                push_charged(&mut search.roots, Cow::Owned(root), &mut s.budget)?;
            }
        }
    }

    let mut len = 0;
    let mut seen = std::collections::HashSet::new();
    let fresh: Vec<bool> = search
        .roots
        .iter()
        .map(|root| {
            let canonical = match &root.resolution {
                TargetResolution::Resolved { canonical, .. } => canonical.as_slice(),
                TargetResolution::Unread(_) => &[],
            };
            len += canonical.len() + root.written.as_ref().map_or(0, Vec::len);
            seen.insert((canonical, root.written.as_deref(), is_cwd(root)))
        })
        .collect();
    s.budget.charge(len as u64 + 1)?;
    s.budget.charge_alloc(fresh.len() * 64)?;
    let mut fresh = fresh.into_iter();
    search.roots.retain(|_| fresh.next() == Some(true));
    Ok(())
}

/// The most characters in a file's name. Linux counts bytes; macOS (APFS)
/// UTF-16 units, after composing the name: `あ` × 255 is one.
const NAME_MAX: usize = 255;
/// The most bytes in a name macOS looks up, in any spelling.
const NAME_MAX_BYTES: usize = 3 * NAME_MAX;

/// Whether `name` is too long for a file's name on any system. Between the
/// two limits only an ASCII name is for sure: `e` and an accent, 200 times,
/// are 400 units and find the file `é` × 200. Those are looked up.
pub(super) fn longer_than_a_name(
    name: &[u8],
    budget: &mut ComputeBudget,
) -> Result<bool, Exhausted> {
    if name.len() <= NAME_MAX || name.len() > NAME_MAX_BYTES {
        return Ok(name.len() > NAME_MAX_BYTES);
    }
    budget.charge(name.len() as u64)?;
    Ok(name.is_ascii())
}

/// The names in a folder on the way to a protected name: none in most. Kept
/// for the last folder asked about, since folding its path for every word of
/// a long line would cost more than the look at the disk does.
struct Ways<'c, 'p> {
    probes: &'p [(Vec<u8>, &'static str)],
    cwd: Option<&'c [u8]>,
    names: Vec<&'p [u8]>,
}

impl<'c, 'p> Ways<'c, 'p> {
    fn of(&mut self, cwd: &'c [u8], s: &mut Stage<'_>) -> Result<&[&'p [u8]], Exhausted> {
        s.budget.charge(cwd.len() as u64 + 1)?;
        if self.cwd != Some(cwd) {
            let folded = fold_path_listed(cwd, s.protected.folds, &mut s.budget)?;
            s.budget.charge(self.probes.len() as u64)?;
            self.names.clear();
            let below = (self.probes.iter()).filter_map(|(p, _)| under_bytes(p, &folded));
            for name in below.filter_map(|rest| rest.split(|&b| b == b'/').next()) {
                vec_push_budgeted(&mut self.names, name, &mut s.budget)?;
            }
            self.cwd = Some(cwd);
        }
        Ok(&self.names)
    }
}

/// Whether the relative path `word` may name something in `cwd`: its first
/// name is there, or is on the way to a protected name that isn't there yet.
fn may_name<'a>(
    word: &Word,
    cwd: &'a [u8],
    ways: &mut Ways<'a, '_>,
    s: &mut Stage<'_>,
) -> Result<bool, Exhausted> {
    let bytes = word.literal_bytes();
    let first = bytes.split(|&b| b == b'/').next().unwrap_or(&[]);
    if longer_than_a_name(first, &mut s.budget)? {
        return Ok(false);
    }
    match look_up_first_name(bytes, cwd, s.resolver, &mut s.caps, &mut s.budget)? {
        // the system refuses a name this long ("File name too long"), so it
        // can't look the whole path up either; no protected name has one
        Err(ResolveError::NotFound | ResolveError::Io(FsIoError::Other))
            if first.len() > NAME_MAX =>
        {
            return Ok(false);
        }
        Err(ResolveError::NotFound) => {}
        _ => return Ok(true),
    }
    let ways = ways.of(cwd, s)?;
    s.budget.charge(ways.len() as u64)?;
    let folded = fold_listed_component(first, s.protected.folds, &mut s.budget)?;
    Ok(ways.contains(&folded.as_slice()))
}

/// The value of a [`Tail`](crate::policy::v4::tools::Tail) as a word of its
/// own, its `~` a plain byte: `None` when it names nothing, being longer than
/// a pathname, or in a word the shell reads as a glob.
fn tail_word(
    word: &Word,
    from: usize,
    budget: &mut ComputeBudget,
) -> Result<Option<Word>, Exhausted> {
    // a word far over a path's length has many such ends: they cost nothing
    budget.charge(1)?;
    if word.len() - from > SEARCH_MAX_PATH {
        return Ok(None);
    }
    budget.charge(word.len() as u64)?;
    if word.has_unquoted_glob() {
        return Ok(None);
    }
    crate::policy::v4::tools::slice_word_budgeted(word, from, budget).map(Some)
}

/// The hard denies of the paths attached to an option behind an unknown
/// letter (`rg -kf<path>`): files the search reads.
fn tail_path_hits<'a>(
    search: &DoubtedSearch<'a>,
    start: &'a [u8],
    ways: &mut Ways<'a, '_>,
    s: &mut Stage<'_>,
) -> Result<(), Exhausted> {
    for tail in search.doubt.tails.iter().filter(|t| t.path) {
        let Some(word) = tail_word(&search.unit.argv[tail.word], tail.from, &mut s.budget)? else {
            continue;
        };
        let anywhere = is_absolute_or_tilde(&word).then_some((start, start));
        let Some((cwd, written)) = anywhere.or(search.cwd) else {
            continue;
        };
        if !may_name(&word, cwd, ways, s)? {
            continue;
        }
        let target = crate::policy::v4::paths::resolve_word_target(
            &word,
            cwd,
            written,
            &s.protected.home,
            TargetOrigin::Operand {
                unit: search.unit.index,
                argv_index: tail.word,
            },
            AccessMode::Read,
            s.resolver,
            &mut s.caps,
            &mut s.budget,
        )?;
        push_target_records(
            &target,
            s.protected,
            s.resolver,
            &mut s.caps,
            &mut s.budget,
            s.aliases,
            &mut s.found,
            false,
        )?;
    }
    Ok(())
}

/// The hard denies the filters of a search in doubt select by name alone.
fn filter_names(
    search: &DoubtedSearch<'_>,
    probes: &[(Vec<u8>, &'static str)],
    s: &mut Stage<'_>,
) -> Result<(), Exhausted> {
    if search.doubt.filters.iter().all(Vec::is_empty) {
        return Ok(());
    }
    let mut names: Vec<Vec<u8>> = Vec::new();
    for root in search.searched() {
        names_over_probes(
            root,
            probes,
            s.protected,
            s.resolver,
            &mut s.caps,
            &mut s.budget,
            s.aliases,
            &mut names,
        )?;
    }
    for filter in search.doubt.filters.iter().flatten() {
        filter_name_hits(
            filter,
            &names,
            probes,
            s.protected.folds,
            &mut s.budget,
            &mut s.found,
        )?;
    }
    Ok(())
}

/// The hard denies of the paths the searches in doubt name and the trees
/// they read, with the recursion and links any reading gives them and the
/// filters that are sure to be their own. A path the call's own pass checked
/// as well is left out.
fn doubt_path_hits(
    searches: &[DoubtedSearch<'_>],
    finished: bool,
    s: &mut Stage<'_>,
) -> Result<(), Exhausted> {
    for search in searches {
        let doubt = &search.doubt;
        for root in search.roots.iter().map(AsRef::as_ref) {
            s.budget.charge(search.unit.argv.len() as u64 + 1)?;
            if finished && !search.reads_more(root) {
                continue;
            }
            if !doubt.recursive {
                push_target_records(
                    root,
                    s.protected,
                    s.resolver,
                    &mut s.caps,
                    &mut s.budget,
                    s.aliases,
                    &mut s.found,
                    false,
                )?;
                continue;
            }
            let tree = if is_cwd(root) && !doubt.may_name_no_tree {
                // D-P010: the search names a tree, so no walk
                check_root_holds_protected(
                    root,
                    doubt.links,
                    &search.eff.filters,
                    s.protected,
                    s.resolver,
                    &mut s.caps,
                    &mut s.budget,
                    s.aliases,
                )?
            } else {
                check_tree_root_impl(
                    root,
                    doubt.links,
                    &search.eff.filters,
                    None,
                    s.protected,
                    s.resolver,
                    &mut s.caps,
                    &mut s.budget,
                    s.aliases,
                )?
            };
            extend_charged(&mut s.found, tree.outcomes, &mut s.budget)?;
            s.budget.charge(0)?;
        }
    }
    Ok(())
}

/// Whether `root` was taken for the cwd, not for a word's path.
fn is_cwd(root: &Target) -> bool {
    matches!(root.origin, TargetOrigin::ImplicitCwd { .. })
}

/// Whether the first name of the relative path `cand` is in `cwd` (or may
/// be): one `lstat`, no resolution (§8, linear in the line). True for an
/// absolute path.
fn first_name_exists(
    cand: &[u8],
    cwd: &[u8],
    resolver: &dyn PathResolver,
    caps: &mut FsCaps,
    budget: &mut ComputeBudget,
) -> Result<bool, Exhausted> {
    let found = look_up_first_name(cand, cwd, resolver, caps, budget)?;
    Ok(!matches!(found, Err(ResolveError::NotFound)))
}

/// What that `lstat` says; `Ok` where none is needed.
fn look_up_first_name(
    cand: &[u8],
    cwd: &[u8],
    resolver: &dyn PathResolver,
    caps: &mut FsCaps,
    budget: &mut ComputeBudget,
) -> Result<Result<(), ResolveError>, Exhausted> {
    let first = cand.split(|&b| b == b'/').next().unwrap_or(&[]);
    if first.is_empty() || first == b"." || first == b".." {
        return Ok(Ok(()));
    }
    budget.charge_alloc(cwd.len() + first.len() + 1)?;
    let probe = join_bytes(cwd, first);
    Ok(resolver.lstat(&probe, caps, budget).map(|_| ()))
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

/// A word that names a tree the unit reads. A flag's path value never does:
/// `rg -f`/`grep -f` name a pattern file, and the tree is still the cwd
/// (M2S1-06 round 4, finding 2).
fn is_recursive_root_role(role: OperandRole) -> bool {
    matches!(role, OperandRole::Path)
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
    /// definition (`f()`, `f ( )`) may hide there, so every unit sets
    /// state in `may_change_cwd` and no `cd` is followed (M1-52 round 3,
    /// finding 4); under D-204 nothing there makes the cwd unknown (round
    /// 7).
    p1_parens: bool,
    /// An earlier unit of the line, in any scope, may have set shell state
    /// that can redirect a `cd` (`CDPATH`, zsh's `options[autocd]` or
    /// `functions[cd]`…): from then on no `cd` is followed, as §3 makes a
    /// `~` Unread after an earlier unit that may set `HOME` (M1-52 round 4).
    /// Once set it stays set; a child scope's setting reaching its parent
    /// only fails closed.
    state_set: bool,
    /// The functions the line defined so far with the `function` keyword,
    /// for D-205's function-call mover (`FunctionDefs`; M1-52 round 7).
    functions: FunctionDefs,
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
    /// The cwds D-P010's hard-deny-only check already looked at in this
    /// call: each is checked once.
    hits_checked_cwds: Vec<Vec<u8>>,
    /// D-P011's check on the words the model reads as no path. Once it runs
    /// out of its budget or caps, the rest of the line's search words are
    /// not checked, and the call asks.
    search: SearchWords,
    visited: &'a mut [bool],
    out: &'a mut ResolvedCallPaths,
    stopped_too_large: bool,
    exhausted_err: Option<(PartId, Exhausted)>,
}

/// D-206 (Pedro, amending D-201; M1-52 round 8): when the cwd is unknown,
/// the shell may still be in the last folder the model knew (`last`, real
/// and written). A relative part (`subject`, or the cwd itself for a
/// recursive reader's implicit root when `None`) is also resolved there:
/// a hard-deny hit found there stands in every setting, and nothing else
/// found there changes the outcome (a store hit, an Unread reason), so the
/// part stays `Unread(UnknownCwd)` as before. A literal operand's or a
/// redirect's target resolved there, and a glob operand's established
/// matches there (D-207, round 9), go to `last_known_targets`, for `dev`'s
/// hard-deny checks only (`rm -rf victim/dir` behind a link, `rm -rf
/// vic*/dir`, `> devlink`; `command_hooks`). This
/// can block a line whose `cd` really moved, when the old folder holds a
/// protected target of the same name: that errs toward blocking, which
/// D-206 accepts. Every step is charged before it runs (§8); a hit found
/// before the budget runs out is kept.
#[allow(clippy::too_many_arguments)]
fn last_known_hits(
    subject: Option<&Word>,
    last: (&[u8], &[u8]),
    part: &PartId,
    origin: TargetOrigin,
    access: AccessMode,
    recursive: Option<&ToolEffects>,
    ctx: &mut ExecCtx<'_>,
) -> Result<(), Exhausted> {
    let mut found: Vec<PartResult> = Vec::new();
    let checked = last_known_checks(
        subject, last, part, origin, access, recursive, &mut found, ctx,
    );
    // only the hard-deny hits found there count; the scan is charged first,
    // and a hit is kept even when its slot runs the budget out
    let scan = ctx.budget.charge(found.len() as u64 + 1);
    let mut kept = Ok(());
    for pr in found {
        if matches!(pr.outcome, PartOutcome::HardDenyHit(_))
            && let Err(err) = push_charged(&mut ctx.out.outcomes, pr, ctx.budget)
        {
            kept = Err(err);
        }
    }
    checked.and(scan).and(kept)
}

/// What `subject` names from `cwd` (real and written): a glob's established
/// matches, the word's own path, or the cwd itself when there is no word.
/// The flag is whether the word was a glob.
#[allow(clippy::too_many_arguments)]
fn subject_targets(
    subject: Option<&Word>,
    (cwd, written_cwd): (&[u8], &[u8]),
    part: &PartId,
    origin: TargetOrigin,
    access: AccessMode,
    home: &[u8],
    resolver: &dyn PathResolver,
    caps: &mut FsCaps,
    budget: &mut ComputeBudget,
) -> Result<(Vec<Target>, bool), Exhausted> {
    let Some(word) = subject else {
        // the copy of the written cwd below: its bytes and its allocation
        // (round 9, finding 5)
        budget.charge(written_cwd.len() as u64 + 1)?;
        budget.charge_alloc(written_cwd.len() + std::mem::size_of::<Target>())?;
        let mut t = resolve_literal_impl(
            cwd,
            cwd,
            home,
            origin,
            AccessMode::Read,
            resolver,
            caps,
            budget,
        )?;
        t.written = Some(written_cwd.to_vec());
        return Ok((vec![t], false));
    };
    // the glob test reads the word: charged first (round 9, finding 5)
    budget.charge(word.len() as u64 + 1)?;
    if word.has_unquoted_glob() {
        let (exp, _) = expand_shell_glob_written(
            word,
            cwd,
            written_cwd,
            home,
            part.clone(),
            access,
            resolver,
            caps,
            budget,
        )?;
        return Ok((exp.exact_matches, true));
    }
    let written = word_spelling(word, written_cwd, home, budget)?;
    let mut t = resolve_word_literal(word, cwd, home, origin, access, resolver, caps, budget)?;
    t.written = written;
    budget.charge_alloc(std::mem::size_of::<Target>())?;
    Ok((vec![t], false))
}

/// The resolution and checks of `last_known_hits`, every record into
/// `found`.
#[allow(clippy::too_many_arguments)]
fn last_known_checks(
    subject: Option<&Word>,
    last: (&[u8], &[u8]),
    part: &PartId,
    origin: TargetOrigin,
    access: AccessMode,
    recursive: Option<&ToolEffects>,
    found: &mut Vec<PartResult>,
    ctx: &mut ExecCtx<'_>,
) -> Result<(), Exhausted> {
    // What goes to `last_known_targets`, for `dev`'s hard-deny checks: an
    // operand's target, a glob operand's established matches, and a
    // redirect target (D-207, round 9 findings 1 and 2: `rm -rf vic*/dir`,
    // `shred dev*`, `> devlink`).
    let (operand, redirect) = (
        matches!(origin, TargetOrigin::Operand { .. }),
        matches!(origin, TargetOrigin::Redirect { .. }),
    );
    let (checked, globbed) = subject_targets(
        subject,
        last,
        part,
        origin,
        access,
        &ctx.protected.home,
        ctx.resolver,
        ctx.caps,
        ctx.budget,
    )?;
    let for_dev = subject.is_some() && (operand || (redirect && !globbed));
    for t in checked {
        match recursive {
            Some(e) => {
                let rec = check_tree_root_impl(
                    &t,
                    e.links,
                    &e.filters,
                    tree_reader_of(e),
                    ctx.protected,
                    ctx.resolver,
                    ctx.caps,
                    ctx.budget,
                    ctx.aliases,
                )?;
                extend_charged(found, rec.outcomes, ctx.budget)?;
            }
            None => push_checked(
                &t,
                ctx.protected,
                ctx.resolver,
                ctx.caps,
                ctx.budget,
                ctx.aliases,
                found,
            )?,
        }
        // a walk that ran the budget out returns what it found: stop here
        ctx.budget.charge(0)?;
        if for_dev && matches!(t.resolution, TargetResolution::Resolved { .. }) {
            push_charged(&mut ctx.out.last_known_targets, t, ctx.budget)?;
        }
    }
    Ok(())
}

/// Executes a sibling sequence of command units with its own lexically-scoped
/// `cwd_state` (so nested-shell `cd` never leaks back into the parent scope,
/// while child units inherit the exact cwd their parent unit had when it ran,
/// and child writers still propagate into `earlier_writer`; §5).
/// `earlier_cd_writer` follows the same rules over `cd_subtree_writers`,
/// and only the `cd` follow check reads it (round 6, finding 3).
///
/// `initial_last_known` is, when `initial_cwd` is unknown, the last cwd the
/// model knew (D-206): a child scope inherits its parent's. In this scope it
/// becomes the cwd before the first unit that made the cwd unknown. `None`
/// when the call had no cwd: then nothing is resolved there.
///
/// `before_cd`: this is the call's second reading ([`is_second_reading`])
/// and no `cd` is followed yet on the way here, so the first one read the
/// units where they are. Each shell has its own: a `cd` in it moves the
/// commands behind it and their children, not the shell around it.
#[allow(clippy::too_many_arguments)]
fn exec_unit_sequence(
    indices: &[usize],
    mut before_cd: bool,
    initial_cwd: CwdState,
    initial_last_known: Option<(Vec<u8>, Vec<u8>)>,
    inherited_pipeline_taint: Option<UnitIndex>,
    earlier_writer: &mut Option<UnitIndex>,
    earlier_cd_writer: &mut Option<UnitIndex>,
    ctx: &mut ExecCtx<'_>,
) {
    let mut cwd_state = initial_cwd;
    // D-206 (amending D-201; M1-52 round 8): the shell may still be in the
    // last folder the model knew, so a relative part of a unit at an
    // unknown cwd is also resolved there (`last_known_hits`).
    let mut last_known = match cwd_state {
        CwdState::Known(..) => None,
        CwdState::Unknown => initial_last_known,
    };
    let mut active_pipeline: Option<PipelineId> = None;
    let mut active_pipeline_writer: Option<UnitIndex> = None;
    let mut active_pipeline_cd_writer: Option<UnitIndex> = None;
    // The unit just before is a `cd` the model followed: it knows that `cd`
    // ran and succeeded (§5, D-201; M1-52 B3).
    let mut prev_cd_succeeded = false;

    for (pos, &idx) in indices.iter().enumerate() {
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
        // the unit's own words and redirects are left out (issue 122); its
        // children, its `cd` and its writes still count
        let skip = before_cd;
        let (argv, redirects) = if skip {
            (&[][..], &[][..])
        } else {
            (&unit.argv[..], &unit.redirects[..])
        };
        // The cwd this unit runs in, for checks that resolve part of one of
        // its words later (`key=value` values; §5, M1-52 B2). Charged first.
        if let CwdState::Known(c, w) = &cwd_state
            && !skip
        {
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
        // At an unknown cwd, the last one the model knew, for the same later
        // checks (D-206). Charged first.
        if matches!(cwd_state, CwdState::Unknown)
            && !skip
            && let Some((c, w)) = &last_known
        {
            let bytes = c.len() + w.len() + std::mem::size_of::<(UnitIndex, Vec<u8>, Vec<u8>)>();
            if let Err(err) = ctx
                .budget
                .charge(bytes as u64)
                .and_then(|()| ctx.budget.charge_alloc(bytes))
            {
                ctx.exhausted_err = Some((PartId::WholeCall, err));
                return;
            }
            ctx.out
                .unit_last_known_cwds
                .push((unit.index, c.clone(), w.clone()));
        }

        // `mv`'s trigger is a directory SOURCE (annex: `WhenSourceIsDir`). With
        // the table's all-`Path` operands, the last path operand is the
        // destination, unless a `-t` / `--target-directory` form names it,
        // in which case every path operand may be a source (round-3 finding 8).
        let mv_destination = mv_destination_operand(unit, eff);
        // the glob operands of this unit expanded so far (round 10
        // verification)
        let mut seen_globs: std::collections::HashSet<(&Word, OperandRole, AccessMode, bool)> =
            std::collections::HashSet::new();

        // Resolve operands according to ToolEffects roles & access modes.
        for (argv_index, word) in argv.iter().enumerate() {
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
                // D-P011: a search's word the model reads as no path is
                // still checked for hard denies
                if eff.is_some_and(|e| e.search_words)
                    && argv_index > 0
                    && role != OperandRole::Command
                {
                    let cwd = match &cwd_state {
                        CwdState::Known(c, w) => Some((c.as_slice(), w.as_slice())),
                        CwdState::Unknown if is_absolute_or_tilde(word) => {
                            Some((ctx.start_cwd, ctx.start_cwd))
                        }
                        // the unit is Unread already
                        CwdState::Unknown => None,
                    };
                    if let Some(cwd) = cwd
                        && ctx.search.exhausted.is_none()
                    {
                        check_search_word(word, unit.index, argv_index, cwd, ctx);
                    }
                }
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

            // Set before the cwd match: a relative recursive root at an
            // unknown cwd is still an explicit root, so no implicit-root walk
            // of the last known cwd runs for this unit (round 9, finding 3).
            let is_rec_root =
                eff.is_some_and(|e| e.reads_recursively) && is_recursive_root_role(role);
            if is_rec_root {
                saw_explicit_recursive_root = true;
            }

            // A glob operand identical to an earlier one of this unit (the
            // same word, bytes and quoting, role, access and destination
            // reading; the cwd is the unit's) expands to the same matches
            // with the same records: it is expanded once, and the repeat
            // adds nothing (round 10 verification: `shred a* a* …` made
            // 350 × 10 match targets, about 7 MB). The first's records
            // stand for both, so no hit is lost. The word's hashing and the
            // set's growth are charged first. The glob test scans the word
            // once, charged before it runs, and its answer is reused below
            // (round 11, finding 5).
            if let Err(err) = ctx.budget.charge(word.len() as u64 + 1) {
                ctx.exhausted_err = Some((PartId::WholeCall, err));
                return;
            }
            let globbed = word.has_unquoted_glob();
            if globbed {
                if let Err(err) = ctx
                    .budget
                    .charge(2 * word.len() as u64 + 1)
                    .and_then(|()| ctx.budget.charge_alloc(64))
                {
                    ctx.exhausted_err = Some((PartId::WholeCall, err));
                    return;
                }
                let key = (word, role, access, Some(argv_index) == mv_destination);
                if !seen_globs.insert(key) {
                    continue;
                }
            }

            let (cur_cwd, cur_written): (&[u8], &[u8]) = match &cwd_state {
                CwdState::Known(c, w) => (c.as_slice(), w.as_slice()),
                CwdState::Unknown => {
                    if !is_absolute_or_tilde(word) {
                        // D-206: a hard-deny hit at the last known cwd
                        if let Some((lc, lw)) = &last_known {
                            let rec_root = eff.filter(|_| is_rec_root);
                            if let Err(err) = last_known_hits(
                                Some(word),
                                (lc, lw),
                                &part,
                                origin.clone(),
                                access,
                                rec_root,
                                ctx,
                            ) {
                                ctx.exhausted_err = Some((part, err));
                                return;
                            }
                        }
                        let unread_t = Target {
                            origin,
                            access,
                            resolution: TargetResolution::Unread(UnreadReason::UnknownCwd),
                            written: None,
                            spelled: None,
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

            if globbed {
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
                        match check_tree_root_impl(
                            &target,
                            e.links,
                            &e.filters,
                            tree_reader_of(e),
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
                    match check_tree_root_impl(
                        &target,
                        e.links,
                        &e.filters,
                        tree_reader_of(e),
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

        // M1 gate round 3, Neon finding 2: the names `cp`/`install` write
        // into a folder, and the targets of `ln -s`, read against the link's
        // folder. At an unknown cwd the unit is already Unread.
        if let CwdState::Known(cur, cur_written) = &cwd_state
            && !skip
            && let Err(err) = derived_names(unit, eff, cur, cur_written, ctx)
        {
            ctx.exhausted_err = Some((PartId::Unit(unit.index), err));
            return;
        }

        // Implicit cwd root for recursive readers with no explicit path operand
        // (e.g. `rg pat`, `grep -r pat`, `find`), or with a word Atrium
        // couldn't place. A search that names a tree has its cwd checked for
        // hard denies only, with no walk (D-P010): a cwd that is protected
        // or holds a protected path (S8) is HardDeny, so a word wrongly
        // taken for a tree never hides it, and nothing else counts.
        let cwd_in_full = !saw_explicit_recursive_root || eff.is_some_and(|e| e.cwd_read_too);
        let cwd_hits_only = !cwd_in_full && eff.is_some_and(|e| e.searches_cwd);
        if let Some(e) = eff
            && !skip
            && e.reads_recursively
            && (cwd_in_full || cwd_hits_only)
        {
            let implicit_part = PartId::Unit(unit.index);
            // D-P010's check makes the cwd no target of the unit
            if !cwd_hits_only
                && let Err(err) =
                    push_charged(&mut unit_target_parts, implicit_part.clone(), ctx.budget)
            {
                ctx.exhausted_err = Some((PartId::WholeCall, err));
                return;
            }
            match &cwd_state {
                // checked once per cwd in a call
                CwdState::Known(cur, _)
                    if cwd_hits_only && {
                        let checked = &ctx.hits_checked_cwds;
                        match ctx.budget.charge(checked.len() as u64 + 1) {
                            Ok(()) => checked.iter().any(|c| c == cur),
                            Err(err) => {
                                ctx.exhausted_err = Some((implicit_part.clone(), err));
                                return;
                            }
                        }
                    } => {}
                CwdState::Known(cur, cur_written) => {
                    // D-P010's check spends caps of its own: a big cwd can't
                    // pad the call or use up the caps of the trees named,
                    // and its cap hits don't count
                    let mut own_caps = ctx.caps.fresh();
                    let caps: &mut FsCaps = if cwd_hits_only {
                        if let Err(err) = ctx.budget.charge_alloc(cur.len()).and_then(|()| {
                            push_charged(&mut ctx.hits_checked_cwds, cur.clone(), ctx.budget)
                        }) {
                            ctx.exhausted_err = Some((implicit_part, err));
                            return;
                        }
                        &mut own_caps
                    } else {
                        &mut *ctx.caps
                    };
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
                        caps,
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
                    if !cwd_hits_only {
                        record_multiply_linked(&target, &mut ctx.out.multiply_linked_file);
                    }
                    let checked = if cwd_hits_only {
                        check_root_holds_protected(
                            &target,
                            e.links,
                            &e.filters,
                            ctx.protected,
                            ctx.resolver,
                            caps,
                            ctx.budget,
                            ctx.aliases,
                        )
                    } else {
                        check_tree_root_impl(
                            &target,
                            e.links,
                            &e.filters,
                            tree_reader_of(e),
                            ctx.protected,
                            ctx.resolver,
                            caps,
                            ctx.budget,
                            ctx.aliases,
                        )
                    };
                    match checked {
                        Ok(rec) if cwd_hits_only => {
                            let mut hits = rec.outcomes;
                            hits.retain(|r| {
                                matches!(
                                    r.outcome,
                                    PartOutcome::HardDenyHit(_) | PartOutcome::Exhausted(_)
                                )
                            });
                            let _ = extend_charged(&mut ctx.out.outcomes, hits, ctx.budget);
                            if ctx.budget.is_exhausted() {
                                ensure_exhausted_recorded(ctx.out, implicit_part, ctx.budget);
                                return;
                            }
                        }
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
                // an unknown cwd: the unit is Unread already, and the last
                // known one would be walked (D-206), so no check of it here
                CwdState::Unknown if cwd_hits_only => {}
                CwdState::Unknown => {
                    // D-206: a hard-deny hit under the last known cwd
                    if let Some((lc, lw)) = &last_known
                        && let Err(err) = last_known_hits(
                            None,
                            (lc, lw),
                            &implicit_part,
                            TargetOrigin::ImplicitCwd {
                                unit: Some(unit.index),
                            },
                            AccessMode::Read,
                            Some(e),
                            ctx,
                        )
                    {
                        ctx.exhausted_err = Some((implicit_part, err));
                        return;
                    }
                    if let Err(err) = push_charged(
                        &mut ctx.out.targets,
                        Target {
                            origin: TargetOrigin::ImplicitCwd {
                                unit: Some(unit.index),
                            },
                            access: AccessMode::Read,
                            resolution: TargetResolution::Unread(UnreadReason::UnknownCwd),
                            written: None,
                            spelled: None,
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
        for (redirect_index, redir) in redirects.iter().enumerate() {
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
                        // D-206: a hard-deny hit at the last known cwd
                        if let Some((lc, lw)) = &last_known
                            && let Err(err) = last_known_hits(
                                Some(target_word),
                                (lc, lw),
                                &part,
                                origin.clone(),
                                access,
                                None,
                                ctx,
                            )
                        {
                            ctx.exhausted_err = Some((part, err));
                            return;
                        }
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
                                spelled: None,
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
            // the children inherit the last known cwd too (D-206), charged
            let child_last_known = match (&cwd_state, &last_known) {
                (CwdState::Unknown, Some((c, w))) => {
                    // the copy: its bytes and its allocation (round 9,
                    // finding 5)
                    if let Err(err) = ctx
                        .budget
                        .charge((c.len() + w.len()) as u64 + 1)
                        .and_then(|()| ctx.budget.charge_alloc(c.len() + w.len()))
                    {
                        ctx.exhausted_err = Some((PartId::WholeCall, err));
                        return;
                    }
                    Some((c.clone(), w.clone()))
                }
                _ => None,
            };
            let mut child_earlier_writer = *earlier_writer;
            let mut child_earlier_cd_writer = *earlier_cd_writer;
            exec_unit_sequence(
                children,
                before_cd,
                child_entry_cwd,
                child_last_known,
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
        // shell's cwd (`may_change_cwd`: D-205's closed list, round 7)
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
            &mut ctx.functions,
            &mut sets_state,
            ctx.budget,
        );
        let state_set_before = ctx.state_set;
        ctx.state_set |= sets_state;
        // A stage of a pipeline but the last runs in a subshell in `sh`,
        // `bash` (`lastpipe` too) and `zsh`: it can't move this shell's cwd,
        // which stays as it was (M1-52 round 8, finding 7.3). The last stage
        // may run in this shell (zsh).
        let non_last_stage = unit.pipeline_id.is_some()
            && indices
                .get(pos + 1)
                .is_some_and(|&n| ctx.units[n].pipeline_id == unit.pipeline_id);
        match moves {
            Err(err) => {
                ctx.exhausted_err = Some((PartId::Unit(unit.index), err));
                return;
            }
            Ok(false) => {}
            Ok(true) if non_last_stage => {}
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
                let next = if may_follow {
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
                // The first unit that makes the cwd unknown: the cwd before
                // it is the last known one for the rest of the scope (D-206)
                let prev = std::mem::replace(&mut cwd_state, next);
                if let CwdState::Known(c, w) = prev
                    && matches!(cwd_state, CwdState::Unknown)
                {
                    last_known = Some((c, w));
                }
                prev_cd_succeeded = matches!(cwd_state, CwdState::Known(..));
                before_cd &= !prev_cd_succeeded;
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

/// Whether this is the second reading of a call (issue 122), which follows a
/// `cd` past an option `git`, `sed` or `find` doesn't list
/// (`unknown_option`). P1 leaves every such line Unread, so the first one,
/// `dev`'s, has `p1_unread`. The second only reads the commands behind the
/// first `cd` it follows, and its caller only keeps what adds a deny.
fn is_second_reading(p1_unread: bool, unknown_option: bool) -> bool {
    unknown_option && !p1_unread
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
    // the look for a harmless `set` scans `harmless_set`: charged first (§8;
    // M1-52 round 7, finding 5)
    budget.charge(harmless_set.len() as u64 + 1)?;
    let cd_subtree_writers: Option<Vec<Option<UnitIndex>>> = if harmless_set.iter().any(|&h| h) {
        budget.charge(units.len() as u64 + 1)?;
        // three vectors of one entry per unit: `memo`, `visiting` and the
        // collected writers (round 7, finding 5)
        budget.charge_alloc(units.len().saturating_mul(
            std::mem::size_of::<Option<Option<UnitIndex>>>()
                + 1
                + std::mem::size_of::<Option<UnitIndex>>(),
        ))?;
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
    let search_caps = caps.fresh();
    let search_left = (
        SEARCH_UNITS.min(budget.remaining_units() / 8),
        SEARCH_ALLOC.min(budget.remaining_alloc_bytes() / 8),
    );
    budget.charge(effects.len() as u64 + 1)?;
    let unknown_option = effects.iter().any(|e| unknown_runner_options(e) > 0);
    let second = is_second_reading(p1_unread, unknown_option);
    let mut ctx = ExecCtx {
        units,
        effects,
        p1_unread,
        p1_parens,
        state_set: false,
        functions: FunctionDefs::default(),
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
        hits_checked_cwds: Vec::new(),
        search: SearchWords::new(search_left, search_caps),
        visited: &mut visited,
        out: &mut out,
        stopped_too_large: false,
        exhausted_err: None,
    };

    exec_unit_sequence(
        &top_level,
        second,
        CwdState::Known(start_cwd.to_vec(), start_cwd.to_vec()),
        None,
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
                second,
                CwdState::Unknown,
                // detached units: no cwd the model knew for them
                None,
                None,
                &mut earlier_writer,
                &mut earlier_cd_writer,
                &mut ctx,
            );
        }
    }

    let exhausted_err = ctx.exhausted_err.take();
    // D-P011's records, already charged to its share (round 12), then those
    // of the searches in doubt (issue 122): a line already too large is
    // denied anyway
    let search_outcomes = std::mem::take(&mut ctx.search.outcomes);
    let search_exhausted = ctx.search.exhausted.take();
    let too_large = ctx.stopped_too_large;
    let (in_doubt, doubt_exhausted) = if too_large {
        (Vec::new(), None)
    } else {
        let finished = exhausted_err.is_none()
            && !budget.is_exhausted()
            && !caps.padded()
            && !out.outcomes.iter().any(walk_ran_short);
        // a second reading read only what it has a cwd for
        let mut read = visited;
        if second {
            read.fill(false);
            for (unit, ..) in out.unit_cwds.iter().chain(&out.unit_last_known_cwds) {
                read[unit.0] = true;
            }
        }
        // a second reading may follow a first one that stopped at a `cd`
        let half = second || unknown_option && !out.unit_last_known_cwds.is_empty();
        searches_in_doubt(
            (units, effects, &read),
            start_cwd,
            half,
            finished,
            protected,
            resolver,
            caps,
            &out,
        )
    };
    let search_exhausted =
        search_exhausted.or(doubt_exhausted.map(|reason| (PartId::WholeCall, reason)));
    out.outcomes.reserve_exact(
        search_outcomes.len() + usize::from(search_exhausted.is_some()) + in_doubt.len(),
    );
    out.outcomes.extend(search_outcomes);
    out.outcomes.extend(in_doubt);
    if let Some((part, reason)) = search_exhausted {
        out.outcomes.push(PartResult {
            part,
            outcome: PartOutcome::Exhausted(reason),
        });
    }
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
/// `--target-directory`, `=`-joined or not, or any abbreviation of it
/// (`--t`, `--target=dir`: GNU `getopt_long` takes unique prefixes, and
/// `t` begins no other `mv` option; M1-59 round 2, finding 8).
fn is_target_directory_long(b: &[u8]) -> bool {
    let Some(rest) = b.strip_prefix(b"--") else {
        return false;
    };
    let name = rest.split(|&c| c == b'=').next().unwrap_or(rest);
    !name.is_empty() && b"target-directory".starts_with(name)
}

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
        } else if is_target_directory_long(b)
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

/// A folder [`derived_names`] writes into: its bytes, and whether its word
/// holds an unquoted glob.
type Folder = (Vec<u8>, bool);

/// The tools whose written names [`derived_names`] reads.
#[derive(Clone, Copy, PartialEq, Eq)]
enum NameDeriver {
    /// `cp` and `install`: each source into a folder is written as
    /// `<dest>/<basename(src)>`.
    Copy,
    /// `ln -s`: each relative target is read against the link's folder.
    Link,
}

/// A path operand's bytes as a path to join onto: a leading `~` the shell
/// does not expand (quoted, or inside a word) is a name in the cwd.
fn joinable(
    raw: &[u8],
    tilde_expands: bool,
    budget: &mut ComputeBudget,
) -> Result<Vec<u8>, Exhausted> {
    budget.charge(raw.len() as u64 + 3)?;
    budget.charge_alloc(raw.len() + 2)?;
    let mut out = Vec::with_capacity(raw.len() + 2);
    if raw.starts_with(b"~") && !tilde_expands {
        out.extend_from_slice(b"./");
    }
    out.extend_from_slice(raw);
    Ok(out)
}

/// `dir/name`, charged first.
fn joined(dir: &[u8], name: &[u8], budget: &mut ComputeBudget) -> Result<Vec<u8>, Exhausted> {
    budget.charge((dir.len() + name.len()) as u64 + 2)?;
    budget.charge_alloc(dir.len() + name.len() + 1)?;
    let mut out = Vec::with_capacity(dir.len() + name.len() + 1);
    out.extend_from_slice(dir);
    if !out.ends_with(b"/") {
        out.push(b'/');
    }
    out.extend_from_slice(name);
    Ok(out)
}

/// The last component of `p` (trailing `/`s dropped), or `None` when it
/// names no file of its own (`.`, `..`, `/`, empty).
fn base_name(p: &[u8]) -> Option<&[u8]> {
    let mut end = p.len();
    while end > 0 && p[end - 1] == b'/' {
        end -= 1;
    }
    let t = &p[..end];
    let name = t.rsplit(|&b| b == b'/').next().unwrap_or(t);
    (!name.is_empty() && name != b"." && name != b"..").then_some(name)
}

/// The folder holding `p` (`dirname`): `.` when `p` has no `/`.
fn dir_name(p: &[u8]) -> &[u8] {
    let mut end = p.len();
    while end > 1 && p[end - 1] == b'/' {
        end -= 1;
    }
    match p[..end].iter().rposition(|&b| b == b'/') {
        Some(0) => b"/",
        Some(i) => &p[..i],
        None => b".",
    }
}

/// Whether the path `raw` (at `cwd`) is a folder, following its links
/// (`lstat` with `no_follow`), or can't be told (a read error): `None`
/// when it is not one.
fn is_dir_or_unknown(
    raw: &[u8],
    cwd: &[u8],
    no_follow: bool,
    ctx: &mut ExecCtx<'_>,
) -> Result<bool, Exhausted> {
    // with `no_follow`, the entry itself, under its folder's real path
    let name = base_name(raw).filter(|_| no_follow);
    let t = resolve_literal_impl(
        if name.is_some() { dir_name(raw) } else { raw },
        cwd,
        &ctx.protected.home,
        TargetOrigin::ImplicitCwd { unit: None },
        AccessMode::Read,
        ctx.resolver,
        ctx.caps,
        ctx.budget,
    )?;
    let TargetResolution::Resolved { canonical, .. } = &t.resolution else {
        return Ok(true);
    };
    let md = if let Some(name) = name {
        let path = joined(canonical, name, ctx.budget)?;
        ctx.resolver.lstat(&path, ctx.caps, ctx.budget)
    } else {
        ctx.resolver.stat(canonical, ctx.caps, ctx.budget)
    };
    match md {
        Ok(md) => Ok(md.file_type == FileType::Dir),
        Err(ResolveError::NotFound) => Ok(false),
        Err(ResolveError::Io(_) | ResolveError::CapReached(_)) => Ok(true),
        Err(ResolveError::Exhausted(e)) => Err(e),
    }
}

/// M1 gate round 3, Neon finding 2: the paths `cp`, `install` and `ln`
/// name from their operands, not as written.
///
/// - `cp`/`install`/`ln` (symbolic or hard) into a folder (`-t`, more than
///   two operands, a last operand that ends in `/` or is a folder, or can't
///   be told; for `ln` with one operand and no `-T`, the cwd: M1-62 round
///   2, finding 2) writes `<dest>/<basename(src)>` for each source:
///   resolved as a Write, so a link there to a protected file or a device
///   is a hit (`dev` reads the device through the destination word's
///   resolutions). A glob, or a source without a name of its own, makes the
///   unit `Unread(DerivedDestinations)`. `cp -r` is already that;
///   `install -d` writes no file.
/// - `ln -s`'s relative targets are read against the link's folder (the
///   `-t` folder, the last operand when it is a folder, else its parent),
///   checked as `ReadWrite` (a link to a protected path is a hit, §5), next
///   to their reading at the cwd. A glob in a target or the link makes the
///   unit `Unread(DerivedDestinations)`; `-r` is Unread in P3.
///
/// A unit whose options can't be read is Unread in P3 and left as it is.
fn derived_names(
    unit: &CommandUnit,
    eff: Option<&ToolEffects>,
    cwd: &[u8],
    cwd_written: &[u8],
    ctx: &mut ExecCtx<'_>,
) -> Result<(), Exhausted> {
    use crate::policy::tools::OptValue;
    use crate::policy::v4::tools::options::{self, WordRead};
    let Some(first) = unit.argv.first() else {
        return Ok(());
    };
    let w0 = first.literal_bytes();
    ctx.budget.charge(w0.len() as u64 + 1)?;
    let base = w0.rsplit(|&b| b == b'/').next().unwrap_or(w0);
    let deriver = if base.eq_ignore_ascii_case(b"cp") || base.eq_ignore_ascii_case(b"install") {
        NameDeriver::Copy
    } else if base.eq_ignore_ascii_case(b"ln") {
        NameDeriver::Link
    } else {
        return Ok(());
    };
    // `cp -r`: already `Unread(DerivedDestinations)`
    if eff.is_some_and(|e| e.derived_destinations != DerivedDestinations::None) {
        return Ok(());
    }
    let Some(read) = options::read_words_of(&unit.argv, ctx.budget)? else {
        return Ok(());
    };
    if read.unknown.is_some() || read.unsupported.is_some() || read.base_dir.is_some() {
        return Ok(());
    }
    ctx.budget.charge(read.seen.len() as u64 * 8 + 1)?;
    if deriver == NameDeriver::Copy
        && read.has_any(&["-d", "--directory"])
        && !base.eq_ignore_ascii_case(b"cp")
    {
        return Ok(());
    }
    let symbolic = read.has_any(&["-s", "--symbolic"]);
    let no_target = read.has_any(&["-T", "--no-target-directory"]);
    let no_follow = read.has_any(&["-n", "-h", "--no-dereference"]);

    // the operands, and the `-t` folders (whole words, or attached values)
    ctx.budget.charge(read.words.len() as u64 + 1)?;
    ctx.budget
        .charge_alloc(read.words.len() * std::mem::size_of::<(usize, Folder)>())?;
    let mut operands: Vec<usize> = Vec::new();
    let mut targets: Vec<Folder> = Vec::new();
    for (j, (w, _)) in read.words.iter().enumerate() {
        let word = &unit.argv[j];
        match w {
            WordRead::Operand => operands.push(j),
            WordRead::Value(OptValue::Dest) => {
                let raw = joinable(
                    word.literal_bytes(),
                    word.starts_with_unquoted_tilde(),
                    ctx.budget,
                )?;
                targets.push((raw, word.has_unquoted_glob()));
            }
            WordRead::Options {
                attached: Some((at, OptValue::Dest)),
            } => {
                let b = word.literal_bytes();
                let raw = joinable(&b[(*at).min(b.len())..], false, ctx.budget)?;
                targets.push((raw, word.has_unquoted_glob()));
            }
            _ => {}
        }
    }

    // the folders, the sources, and whether a name is made in the folder
    let (dirs, sources, into): (Vec<Folder>, &[usize], bool) = if !targets.is_empty() {
        (targets, &operands[..], true)
    } else if deriver == NameDeriver::Link && operands.len() == 1 && !no_target {
        // `ln t`, `ln -s t`: the link is `./basename(t)` in the cwd (M1-62
        // round 2, finding 2), where a relative `t` is already read
        ctx.budget.charge_alloc(1)?;
        (vec![(b".".to_vec(), false)], &operands[..], true)
    } else if operands.len() < 2 {
        return Ok(());
    } else {
        let (last, rest) = operands.split_last().expect("two operands or more");
        let lw = &unit.argv[*last];
        let raw = joinable(
            lw.literal_bytes(),
            lw.starts_with_unquoted_tilde(),
            ctx.budget,
        )?;
        let glob = lw.has_unquoted_glob();
        let into = !no_target
            && (rest.len() > 1
                || raw.ends_with(b"/")
                || glob
                || is_dir_or_unknown(&raw, cwd, no_follow && deriver == NameDeriver::Link, ctx)?);
        match (into, deriver) {
            (true, _) => (vec![(raw, glob)], rest, true),
            // `cp a b`, `install a b`, `ln a b`: `b` is the file written,
            // read above
            (false, NameDeriver::Copy) => return Ok(()),
            (false, NameDeriver::Link) if !symbolic => return Ok(()),
            (false, NameDeriver::Link) => {
                let parent = dir_name(&raw).to_vec();
                ctx.budget.charge_alloc(parent.len())?;
                (vec![(parent, glob)], rest, false)
            }
        }
    };

    // Each name is the source word's target (a whole word, whose resolutions
    // `dev` reads by position: `cp -tdir src` has its folder inside a flag
    // word). Into a folder, `cp`, `install` and `ln` (symbolic or hard)
    // write `<folder>/<basename(source)>` (M1-62 round 2, finding 2: GNU
    // `ln` names the link after its target); `ln -s` also links to a
    // relative target read against the link's folder.
    let mut unread = false;
    for (dir, dir_glob) in &dirs {
        for &s in sources {
            let sw = &unit.argv[s];
            let sb = sw.literal_bytes();
            ctx.budget.charge(sb.len() as u64 + 1)?;
            if *dir_glob || sw.has_unquoted_glob() {
                unread = true;
                continue;
            }
            let mut names: Vec<(Vec<u8>, AccessMode)> = Vec::new();
            if into {
                let Some(name) = base_name(sb) else {
                    unread = true;
                    continue;
                };
                ctx.budget
                    .charge_alloc(std::mem::size_of::<(Vec<u8>, AccessMode)>() * 2)?;
                names.push((joined(dir, name, ctx.budget)?, AccessMode::Write));
            }
            // an absolute target (or `~/…`) reads the same anywhere, and at
            // the cwd a relative one is already read as written
            if deriver == NameDeriver::Link
                && symbolic
                && !sb.starts_with(b"/")
                && !sw.starts_with_unquoted_tilde()
                && dir.as_slice() != b"."
            {
                ctx.budget
                    .charge_alloc(std::mem::size_of::<(Vec<u8>, AccessMode)>() * 2)?;
                names.push((joined(dir, sb, ctx.budget)?, AccessMode::ReadWrite));
            }
            for (path, access) in names {
                if !push_derived_name(unit, s, &path, access, cwd, cwd_written, ctx)? {
                    return Ok(());
                }
            }
        }
    }
    if unread {
        let tool = if deriver == NameDeriver::Link {
            "ln"
        } else {
            "cp"
        };
        ctx.budget.charge_alloc(tool.len())?;
        push_charged(
            &mut ctx.out.outcomes,
            PartResult {
                part: PartId::Unit(unit.index),
                outcome: PartOutcome::Unread(UnreadReason::DerivedDestinations {
                    tool: tool.to_string(),
                }),
            },
            ctx.budget,
        )?;
    }
    Ok(())
}

/// Resolves and checks one name [`derived_names`] derived for source word
/// `s`; `false` once the call is too large (the caller stops).
fn push_derived_name(
    unit: &CommandUnit,
    s: usize,
    path: &[u8],
    access: AccessMode,
    cwd: &[u8],
    cwd_written: &[u8],
    ctx: &mut ExecCtx<'_>,
) -> Result<bool, Exhausted> {
    if ctx.out.targets.len() >= limits::MAX_PATHS {
        push_charged(
            &mut ctx.out.outcomes,
            PartResult {
                part: PartId::WholeCall,
                outcome: PartOutcome::TooLarge(Cap::Paths),
            },
            ctx.budget,
        )?;
        ctx.stopped_too_large = true;
        return Ok(false);
    }
    let origin = TargetOrigin::Operand {
        unit: unit.index,
        argv_index: s,
    };
    let mut target = resolve_literal_impl(
        path,
        cwd,
        &ctx.protected.home,
        origin,
        access,
        ctx.resolver,
        ctx.caps,
        ctx.budget,
    )?;
    target.written = lexical_spelling(path, cwd_written, &ctx.protected.home, ctx.budget)?;
    record_multiply_linked(&target, &mut ctx.out.multiply_linked_file);
    push_checked(
        &target,
        ctx.protected,
        ctx.resolver,
        ctx.caps,
        ctx.budget,
        ctx.aliases,
        &mut ctx.out.outcomes,
    )?;
    push_charged(&mut ctx.out.targets, target, ctx.budget)?;
    Ok(true)
}

/// D-205's closed list (folded, CR-19): within the model, the cwd becomes
/// unknown only after a unit whose command word is one of these (a `cd`
/// the model doesn't follow; `eval`, `source`, `.`), or a call to a
/// function defined earlier in the line (`FunctionDefs`). Every other
/// command keeps the cwd known; a state command only sets `sets_state`
/// (M1-52 round 7).
const MOVERS: &[&str] = &["cd", "chdir", "pushd", "popd", "eval", "source", "."];

/// The words of `MOVERS` that change no state but the cwd and the
/// directory stack, which the model tracks itself (§5): a followed `cd`
/// keeps a later `cd` followable (`cd sub && cd deep`).
const CD_FAMILY: &[&str] = &["cd", "chdir", "pushd", "popd"];

/// `set` option letters that set nothing that can redirect a `cd`, in bash
/// and zsh alike (`-e` errexit, `-u` nounset, `-x` xtrace, `-v` verbose);
/// `o` takes the next word as an option name (round 4, finding 3).
const SET_SAFE_LETTERS: &[u8] = b"euxv";

/// `set -o` names that are safe for the same reason, folded (ASCII
/// lowercase, `_` and `-` dropped, so zsh's `ERR_EXIT` is `errexit`).
const SET_SAFE_NAMES: &[&str] = &["errexit", "nounset", "pipefail", "xtrace", "verbose"];

/// The longest `SET_SAFE_NAMES` entry's length (`pipefail`):
/// `set_name_is_safe` folds a name into a buffer this long.
const SET_NAME_MAX: usize = 8;

const _: () = {
    let mut k = 0;
    while k < SET_SAFE_NAMES.len() {
        assert!(SET_SAFE_NAMES[k].len() <= SET_NAME_MAX);
        k += 1;
    }
};

/// Whether a `set -o` name is one of `SET_SAFE_NAMES`, folded in one pass
/// into a fixed buffer with no allocation (round 5, finding 5): a folded
/// name longer than the longest safe one is no safe one. The caller charged
/// the bytes.
fn set_name_is_safe(b: &[u8]) -> bool {
    let mut buf = [0u8; SET_NAME_MAX];
    let mut len = 0usize;
    for &raw in b {
        if raw == b'_' || raw == b'-' {
            continue;
        }
        if len == SET_NAME_MAX {
            return false;
        }
        buf[len] = raw.to_ascii_lowercase();
        len += 1;
    }
    SET_SAFE_NAMES.iter().any(|n| n.as_bytes() == &buf[..len])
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

/// The functions a line defines with the `function` keyword, by name as
/// written, with the `-c` scope (`CommandUnit::parent_unit`) that defines
/// them (`record_function`): a later unit of the same scope whose command
/// word is one calls it, and the call may move the cwd (D-205). A
/// definition seen only through dropped parentheses (`f() { cd sub; }`) is
/// outside the model (D-204), so it defines nothing here and its call keeps
/// the cwd known. Empty when the line defines none: then no call moves.
///
/// A set per scope, so a lookup costs one hash of the word, not one
/// comparison per recorded function (§8: linear in the line; M1-52 round 8,
/// finding 8). Each scope's set carries the bytes of the names it holds, for
/// the rehash its own growth runs: a growth rehashes that scope's names
/// only, so a new scope's first name costs nothing for the names of other
/// scopes (round 9, finding 4).
#[derive(Debug, Default)]
pub(super) struct FunctionDefs {
    by_scope: HashMap<Option<UnitIndex>, (std::collections::HashSet<Vec<u8>>, usize)>,
}

impl FunctionDefs {
    /// Whether `name` is a function recorded in `scope`. The caller charged
    /// the hash of `name` and its comparison (`name.len() + 1`).
    fn contains(&self, scope: Option<UnitIndex>, name: &[u8]) -> bool {
        self.by_scope
            .get(&scope)
            .is_some_and(|(set, _)| set.contains(name))
    }
}

/// Whether `unit` may move this shell's cwd (§5: `cd` and "any other `cd`";
/// D-201), so the cwd is unknown after it unless it is a `cd` the model
/// follows. D-205 (M1-52 round 7) closes the list: true only when the
/// command word (`command_word_moves`) is a word of `MOVERS` or calls a
/// function of `functions`. Every other unit keeps the cwd known: an
/// unknown cwd drops every later relative hit, so it is no safe default for
/// hard denies, and a hit after a state command stays HardDeny even where
/// the zsh state it set moved the cwd (the line errs toward blocking).
/// - The command word is the one §4 leaves once P1 removed its wrappers.
///   A wrapper that runs a child (`env`, `nice`, `timeout`, and `command`,
///   `exec` or `time` spelled other than the builtin or reserved word)
///   makes the unit no mover: `env cd sub` keeps the cwd known (round 8,
///   finding 5.1). Behind `command`, `exec` or `time` as written, a `cd`
///   the model doesn't follow (`next_cwd_after_cd` follows no wrapper but
///   a plain `command`) makes the cwd unknown.
/// - A word P1 read right after a parenthesis it dropped
///   (`Word::after_paren`), or inside parentheses or backquotes
///   (`Word::in_subshell`), is outside the model (D-204), or runs in a
///   subshell, a substitution or arithmetic, which can't move this shell:
///   it never makes the unit a mover. It sets `sets_state`, as does an
///   unquoted `{` after the command word (a function definition, whose name
///   may be `cd`). In a line where P1 saw parentheses every unit sets it:
///   P1's Unread part already stops every `cd` there.
///
/// `sets_state` is set when the unit may set shell state that can redirect
/// a later `cd` (round 4; see `command_word_moves`), so no later `cd` is
/// followed (and that `cd`, on the list, makes the cwd unknown). Every word
/// read is charged first (§8).
fn may_change_cwd(
    unit: &CommandUnit,
    folds: &FoldRules,
    p1_parens: bool,
    functions: &mut FunctionDefs,
    sets_state: &mut bool,
    budget: &mut ComputeBudget,
) -> Result<bool, Exhausted> {
    if p1_parens {
        *sets_state = true;
    }
    // one look at each word's flags and first bytes below
    budget.charge(unit.argv.len() as u64 + 1)?;
    let argv = &unit.argv;
    for w in argv.iter().skip(1) {
        if w.after_paren() || w.in_subshell() || (w.literal_bytes() == b"{" && w.is_all_unquoted())
        {
            *sets_state = true;
        }
    }
    // §4's wrappers P1 removed (M1-52 round 8, finding 5.1): `env`, `nice`
    // and `timeout` run the command in a child, and `command`, `exec` or
    // `time` spelled other than the builtin or the reserved word
    // (`/usr/bin/command`, `COMMAND`, `'time'`) is a program, which does
    // too. Nothing behind one can move this shell's cwd: no mover. One look
    // per wrapper, charged first (§8).
    budget.charge(unit.removed_wrappers.len() as u64 + 1)?;
    let spelled = |w: &crate::policy::model::RemovedWrapper, name: &[u8]| {
        w.words.first().map(Word::literal_bytes) == Some(name)
    };
    if unit.removed_wrappers.iter().any(|w| match w.kind {
        WrapperKind::Env | WrapperKind::Nice | WrapperKind::Timeout => true,
        WrapperKind::Command => !spelled(w, b"command"),
        WrapperKind::Exec => !spelled(w, b"exec"),
        WrapperKind::Time => {
            !(spelled(w, b"time") && w.words.first().is_some_and(Word::is_all_unquoted))
        }
    }) {
        return Ok(false);
    }
    command_word_moves(argv, folds, unit.parent_unit, functions, sets_state, budget)
}

/// D-218 (rev 4 §2, "A directory change always asks"): whether P1's `unit`
/// changes directory. Its command word, read as `command_word_moves` reads
/// it (past leading assignments, `BEFORE_COMMAND`, and `time`, `builtin`,
/// `command`, `exec` with their options; `command -v cd` queries), is one
/// of `CD_FAMILY`; or it is `env` with `-C`/`--chdir` among its options.
/// Unlike D-205 it counts a unit wherever P1 read it (a subshell, a `-c`
/// script): the rule is about the call, not this shell's cwd. A unit behind
/// a wrapper that runs a child (`env`, `nice`, `timeout`, or `command`,
/// `exec`, `time` spelled otherwise) changes no directory. Every word is
/// charged before it is read (§8).
pub(crate) fn unit_changes_dir(
    unit: &CommandUnit,
    folds: &FoldRules,
    budget: &mut ComputeBudget,
) -> Result<bool, Exhausted> {
    budget.charge(unit.removed_wrappers.len() as u64 + 1)?;
    let spelled = |w: &crate::policy::model::RemovedWrapper, name: &[u8]| {
        w.words.first().map(Word::literal_bytes) == Some(name)
    };
    if unit.removed_wrappers.iter().any(|w| match w.kind {
        WrapperKind::Env | WrapperKind::Nice | WrapperKind::Timeout => true,
        WrapperKind::Command => !spelled(w, b"command"),
        WrapperKind::Exec => !spelled(w, b"exec"),
        WrapperKind::Time => !spelled(w, b"time"),
    }) {
        return Ok(false);
    }
    let argv = &unit.argv;
    let mut i = 0;
    while let Some(w) = argv.get(i) {
        // `is_assignment` and `is_element_assignment` take up to two passes
        // each; `fold_command_word` charges its own
        budget.charge((w.len() as u64).saturating_mul(4) + 1)?;
        let b = w.literal_bytes();
        if is_assignment(b) || is_element_assignment(b) {
            i += 1;
            continue;
        }
        let folded = fold_command_word(w, folds, budget)?;
        let name = folded.as_str();
        if BEFORE_COMMAND.contains(&name) || name == "time" {
            i += 1;
            continue;
        }
        // as written: spelled otherwise it is a program (D-205)
        if matches!(b, b"builtin" | b"command" | b"exec") && w.is_all_unquoted() {
            i += 1;
            while let Some(opt) = argv.get(i) {
                budget.charge(opt.len() as u64 + 1)?;
                let ob = opt.literal_bytes();
                if ob.len() < 2 || ob[0] != b'-' {
                    break;
                }
                i += 1;
                if ob == b"--" {
                    break;
                }
                if name != "exec" && ob[1..].iter().any(|&c| c == b'v' || c == b'V') {
                    return Ok(false);
                }
                // `exec -a NAME`: the name is no command word
                if name == "exec" && ob.ends_with(b"a") {
                    i += 1;
                }
            }
            continue;
        }
        if name == "env" {
            for opt in &argv[i + 1..] {
                budget.charge(opt.len() as u64 + 1)?;
                let ob = opt.literal_bytes();
                if ob == b"--" || ob.first() != Some(&b'-') {
                    break;
                }
                if let Some(long) = ob.strip_prefix(b"--") {
                    let long = long.split(|&c| c == b'=').next().unwrap_or(long);
                    if !long.is_empty() && b"chdir".starts_with(long) {
                        return Ok(true);
                    }
                } else if ob.contains(&b'C') {
                    return Ok(true);
                }
            }
            return Ok(false);
        }
        return Ok(CD_FAMILY.contains(&name));
    }
    Ok(false)
}

/// Builtins that set shell state in this shell (variables, options,
/// functions, aliases, traps, the command hash table, modules), any of
/// which can redirect a later `cd`: `CDPATH`, zsh's `cdpath`,
/// `options[autocd]`, `functions[cd]`, `aliases[cd]`, bash's
/// `BASH_ALIASES[cd]` (round 4). Folded (CR-19). None is on D-205's list,
/// so none makes the cwd unknown, whatever it is given (`setopt autocd`,
/// `enable -f`, `typeset -fu ls`): each only sets `sets_state`, which stops
/// a later `cd` from being followed (M1-52 round 7). `set`, `print` and
/// `printf` are read apart (`set_sets_state`, `print_sets_state`), and
/// `function` in `command_word_moves`.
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
    "zparseopts",
    "unset",
    "unalias",
    "unfunction",
    "functions",
    "autoload",
    "hash",
    "unhash",
    "rehash",
    "zmodload",
    "shopt",
    "enable",
    "disable",
    "alias",
    "trap",
    "repeat",
    "emulate",
    "setopt",
    "unsetopt",
    "fc",
];

/// Reads a unit's command word for D-205 (M1-52 round 7): whether it is on
/// the closed list of words that may move this shell's cwd (a word of
/// `MOVERS`, or a call to a function of `functions` defined in the same
/// `-c` scope), and whether the unit may set shell state that can redirect
/// a later `cd` (`sets_state`, round 4).
///
/// The command word is read past leading assignments (`NAME=value`, and
/// element assignments such as `options[autocd]=on`, which only set
/// state), the words of `BEFORE_COMMAND`, and `time`, `builtin`, `command`
/// or `exec` with their `-…` options up to `--`. `builtin`, `command` or
/// `exec` with an option holding `v` or `V` is a query (`command -v cd`):
/// plain.
///
/// These keep the cwd known (false):
/// - a word P1 read right after a parenthesis it dropped, or inside
///   parentheses or backquotes (`arr=(cd)`, `(cd sub)`, `$(cd sub)`): it is
///   outside the model (D-204) or runs in a subshell, a substitution or
///   arithmetic, which can't move this shell; it sets `sets_state`;
/// - a command word with live expansion, an unquoted `{` (but the reserved
///   word `{`) or a glob pattern (`is_pattern`): outside the model (§3,
///   D-204); it sets `sets_state`;
/// - every other command. A state command sets `sets_state` only: a
///   builtin of `SETS_STATE`, `set` with an option that isn't positively
///   harmless (`set_sets_state`), `print -v` and `printf -v`
///   (`print_sets_state`), and `function`, which also records the function
///   it names (`record_function`). The rest set nothing.
///
/// `cd`, `chdir`, `pushd` and `popd` change only the cwd and the directory
/// stack, which the model tracks itself (§5), so they don't set
/// `sets_state`; `eval`, `source`, `.` and a function call do. Every word
/// read is charged before it is read (§8).
pub(super) fn command_word_moves(
    argv: &[Word],
    folds: &FoldRules,
    scope: Option<UnitIndex>,
    functions: &mut FunctionDefs,
    sets_state: &mut bool,
    budget: &mut ComputeBudget,
) -> Result<bool, Exhausted> {
    let mut i = 0;
    loop {
        let Some(w) = argv.get(i) else {
            return Ok(false);
        };
        if w.after_paren() || w.in_subshell() {
            *sets_state = true;
            return Ok(false);
        }
        // every pass over `w` below, charged before any runs (§8):
        // `is_assignment` and `is_element_assignment` take up to two each,
        // `has_live_expansion`, `has_unquoted_brace` and `is_pattern` one
        // each. `fold_command_word` charges its own.
        budget.charge((w.len() as u64).saturating_mul(7) + 1)?;
        let b = w.literal_bytes();
        if is_assignment(b) || is_element_assignment(b) {
            *sets_state = true;
            i += 1;
            continue;
        }
        if has_live_expansion(w) || (b != b"{" && has_unquoted_brace(w)) || is_pattern(w) {
            *sets_state = true;
            return Ok(false);
        }
        let folded = fold_command_word(w, folds, budget)?;
        let name = folded.as_str();
        if BEFORE_COMMAND.contains(&name) {
            i += 1;
            continue;
        }
        if matches!(name, "time" | "builtin" | "command" | "exec") {
            let queries = name != "time";
            i += 1;
            while let Some(opt) = argv.get(i) {
                if opt.after_paren() || opt.in_subshell() {
                    break;
                }
                // three passes: expansion, brace, the letters
                budget.charge((opt.len() as u64).saturating_mul(3) + 1)?;
                let ob = opt.literal_bytes();
                if ob.len() < 2 || ob[0] != b'-' {
                    break;
                }
                i += 1;
                if ob == b"--" {
                    break;
                }
                if has_live_expansion(opt) || has_unquoted_brace(opt) {
                    // outside the model: assumed to move nothing (D-204)
                    *sets_state = true;
                } else if queries && ob[1..].iter().any(|&c| c == b'v' || c == b'V') {
                    // `command -v cd`: a query, which runs nothing (D-205)
                    return Ok(false);
                }
            }
            continue;
        }
        if MOVERS.contains(&name) {
            if !CD_FAMILY.contains(&name) {
                *sets_state = true;
            }
            return Ok(true);
        }
        if !functions.by_scope.is_empty() {
            // one hash of the word and its comparison with an entry of the
            // same hash (round 8, finding 8)
            budget.charge(b.len() as u64 + 1)?;
            if functions.contains(scope, b) {
                *sets_state = true;
                return Ok(true);
            }
        }
        match name {
            "set" => *sets_state |= set_sets_state(argv, i, budget)?,
            "print" | "printf" => {
                *sets_state |= print_sets_state(argv, i, name == "print", budget)?
            }
            "function" => {
                *sets_state = true;
                record_function(argv.get(i + 1), scope, functions, budget)?;
            }
            _ if SETS_STATE.contains(&name) => *sets_state = true,
            _ => {}
        }
        return Ok(false);
    }
}

/// Records the function that `function NAME …` defines, for D-205's
/// function-call mover: NAME as written (the shell looks functions up by
/// their exact name), with the `-c` scope of the definition. Only a plain
/// NAME inside the model is recorded: not after or inside a parenthesis P1
/// dropped, with no live expansion, unquoted brace or glob pattern (zsh's
/// anonymous `function { … }` names none). zsh's `function a b { … }`
/// defines `b` too; only `a` is recorded, so a call of `b` keeps the cwd
/// known and its later hits stay HardDeny (the line errs toward blocking).
/// Charged before the word is read and before the record grows (§8).
fn record_function(
    name: Option<&Word>,
    scope: Option<UnitIndex>,
    functions: &mut FunctionDefs,
    budget: &mut ComputeBudget,
) -> Result<(), Exhausted> {
    let Some(n) = name.filter(|n| !n.after_paren() && !n.in_subshell()) else {
        return Ok(());
    };
    // three passes: expansion, brace, pattern
    budget.charge((n.len() as u64).saturating_mul(3) + 1)?;
    if n.is_empty() || has_live_expansion(n) || has_unquoted_brace(n) || is_pattern(n) {
        return Ok(());
    }
    let b = n.literal_bytes();
    // the lookup: one hash of the name and a comparison (round 8, finding 8).
    // A name already recorded in the scope is not stored again.
    budget.charge(b.len() as u64 + 1)?;
    if functions.contains(scope, b) {
        return Ok(());
    }
    // A new scope's set, and a full table's growth: it doubles and rehashes
    // every name it holds, that scope's only (round 9, finding 4). Both
    // charged before they happen (§8).
    let entry = std::mem::size_of::<(
        Option<UnitIndex>,
        (std::collections::HashSet<Vec<u8>>, usize),
    )>();
    let slot = std::mem::size_of::<Vec<u8>>() + 8;
    if !functions.by_scope.contains_key(&scope) {
        let cap = functions.by_scope.capacity();
        if functions.by_scope.len() == cap {
            budget.charge(cap as u64 + 1)?;
            budget.charge_alloc(cap.saturating_mul(2).max(4).saturating_mul(entry + 8))?;
        }
        functions.by_scope.reserve(1);
    }
    let (set, held) = functions.by_scope.entry(scope).or_default();
    if set.len() == set.capacity() {
        budget.charge((*held as u64).saturating_add(set.capacity() as u64) + 1)?;
        budget.charge_alloc(set.capacity().saturating_mul(2).max(4).saturating_mul(slot))?;
        set.reserve(1);
    }
    // the copy: its bytes and its allocation (round 8, finding 8)
    budget.charge(b.len() as u64 + 1)?;
    budget.charge_alloc(b.len())?;
    set.insert(b.to_vec());
    *held = held.saturating_add(b.len());
    Ok(())
}

/// Whether zsh's `print` or `printf` at `argv[at]` may assign a variable
/// (round 5, finding 2): `printf -v NAME …` and `print -v NAME …` (also in
/// a cluster, `print -rv NAME`, or attached, `-vNAME`) do. Under D-205 any
/// NAME, `options[autocd]` and `functions[ls]` included, only sets state
/// (M1-52 round 7), so the name itself isn't read. An option word with
/// live expansion, an unquoted `{` or a glob pattern may become `-v`: true
/// too. `print`'s options end at `--`, `-` or the first word that isn't
/// one; `printf` reads only its first word, where any option counts (`-v`,
/// or another, an error). Stops before a word P1 marked as after or inside
/// a parenthesis. Each word is charged before it is read (§8).
fn print_sets_state(
    argv: &[Word],
    at: usize,
    is_print: bool,
    budget: &mut ComputeBudget,
) -> Result<bool, Exhausted> {
    for a in argv.iter().skip(at + 1) {
        if a.after_paren() || a.in_subshell() {
            break;
        }
        // four passes: expansion, brace, pattern, the letters
        budget.charge((a.len() as u64).saturating_mul(4) + 1)?;
        if has_live_expansion(a) || has_unquoted_brace(a) || is_pattern(a) {
            return Ok(true);
        }
        let b = a.literal_bytes();
        if b.len() < 2 || b[0] != b'-' || b == b"--" {
            break;
        }
        if !is_print || b[1..].contains(&b'v') {
            return Ok(true);
        }
    }
    Ok(false)
}

/// `NAME[subscript]=value` or `NAME[subscript]+=value`: an assignment to an
/// array or hash element, which bash and zsh read as an assignment before
/// any glob (zsh's `options[autocd]=on`, `functions[cd]=…`, `aliases[ls]=…`;
/// bash's `BASH_ALIASES[cd]=…`). Under D-205 it only sets state (M1-52
/// round 7). Over-approximated: a shell name, a `[`, and a later `]=` or
/// `]+=`, quotes in the subscript not looked at. The caller charged the
/// bytes.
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

/// Whether `set` at `argv[at]` may set state that can redirect a later `cd`
/// (round 4, finding 3): true unless every option is positively harmless.
/// A letter outside `SET_SAFE_LETTERS`, a `-o` name outside
/// `SET_SAFE_NAMES` (`set_name_is_safe`), a lone `-` or `+`, or an option
/// word, a `-o` name or a first positional parameter with live expansion,
/// an unquoted `{` or a glob pattern (it may become any option) makes it
/// true. `set -e`, `set -euo pipefail`, `set +x` and `set -- a b` set
/// nothing. Under D-205 no `set` moves the cwd (M1-52 round 7): zsh's `set
/// -J` (`AUTO_CD`) and `set -G` (`NULL_GLOB`) only set state.
///
/// Options end at `--`, at a lone `-` or `+`, and at the first positional
/// parameter (`set foo -J` sets `$1` and `$2`, no option); positional
/// parameters are harmless. The reading stops before a word P1 marked as
/// after or inside a parenthesis. Every word is charged before it is read
/// (§8).
fn set_sets_state(argv: &[Word], at: usize, budget: &mut ComputeBudget) -> Result<bool, Exhausted> {
    let mut names_due = 0usize;
    for a in argv.iter().skip(at + 1) {
        if a.after_paren() || a.in_subshell() {
            break;
        }
        // up to four passes over the word: expansion, brace, pattern, and
        // the letters or the name
        budget.charge((a.len() as u64).saturating_mul(4) + 1)?;
        let b = a.literal_bytes();
        let dynamic = has_live_expansion(a) || has_unquoted_brace(a) || is_pattern(a);
        if names_due > 0 {
            names_due -= 1;
            if dynamic || !set_name_is_safe(b) {
                return Ok(true);
            }
            continue;
        }
        match b.first() {
            _ if dynamic => return Ok(true),
            Some(b'-') if b == b"--" => break,
            Some(b'-' | b'+') if b.len() == 1 => return Ok(true),
            Some(b'-' | b'+') => {
                for &c in &b[1..] {
                    if c == b'o' {
                        names_due += 1;
                    } else if !SET_SAFE_LETTERS.contains(&c) {
                        return Ok(true);
                    }
                }
            }
            _ => break,
        }
    }
    Ok(false)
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

/// Whether `w` is a glob pattern the shell may expand (§3): an unquoted `*`
/// or `?`, or an unquoted `[` with an unquoted `]` after it. A `[` alone
/// (the `test` builtin `[`, bash's `[[`) is no pattern. Under D-205 a
/// pattern is never read as a word it may match (M1-52 round 7): a pattern
/// command word is outside the model (D-204) and keeps the cwd known, so
/// the matcher the earlier rounds had is gone. One pass over the bytes, in
/// linear time; the caller charged it (§8).
pub(super) fn is_pattern(w: &Word) -> bool {
    let mut open = false;
    for (&b, &p) in w.literal_bytes().iter().zip(w.provenance()) {
        if p != ByteProvenance::Unquoted {
            continue;
        }
        match b {
            b'*' | b'?' => return true,
            b'[' => open = true,
            b']' if open => return true,
            _ => {}
        }
    }
    false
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
