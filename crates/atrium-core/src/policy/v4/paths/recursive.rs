//! Recursive read roots, S8 protected-root policy, search filters, followed
//! link walks, and bounded hard-link walks (contract §1 step 4, §2, §5, §8,
//! §11 items 7, 11, 12, 15).

use std::collections::{HashMap, HashSet};

use globset::{GlobBuilder, GlobMatcher};

use crate::policy::limits;
use crate::policy::model::{
    AccessMode, ComputeBudget, DirEntry, Exhausted, FileIdentity, FileType, FilterDialect,
    FoldRules, FsCap, FsCaps, FsIoError, FsWork, Hit, HitMatch, HitSource, LinkPolicy, PartId,
    PartOutcome, PartResult, ProtectedSet, RecursiveRootResult, ResolveError, SearchFilter, Target,
    TargetOrigin, TargetResolution, UnreadReason,
};
use crate::policy::v4::paths::PathResolver;
use crate::policy::v4::paths::resolve::{join_bytes, resolve_literal_impl};
use crate::policy::v4::paths::sensitive::{
    ASK_FILES, ASK_NAME_PREFIXES, ASK_TREES, BROWSER_FILES, BROWSER_ROOTS, CRED_FILES, CRED_TREES,
    RootAliases, SharedSensitive, extend_charged, fold_listed_component, fold_path_listed,
    join_folded, origin_to_part, other_spellings, push_charged, push_target_records, under_bytes,
    under_str,
};

/// Charges a copy of `target` (its paths and identities) before it is made
/// (§8): a resolved target the walk keeps for rules (integrated review 1,
/// finding 1).
fn charge_target_copy(target: &Target, budget: &mut ComputeBudget) -> Result<(), Exhausted> {
    let bytes = match &target.resolution {
        TargetResolution::Resolved {
            canonical,
            identities,
            ..
        } => canonical.len() + identities.len() * std::mem::size_of::<FileIdentity>(),
        TargetResolution::Unread(_) => 64,
    };
    budget.charge(bytes as u64 + 1)?;
    budget.charge_alloc(bytes + target.written.as_ref().map_or(0, Vec::len))
}

fn finish_recursive_exhausted(
    mut result: RecursiveRootResult,
    part: PartId,
    e: Exhausted,
) -> Result<RecursiveRootResult, Exhausted> {
    if result.outcomes.is_empty() && !result.multiply_linked_file {
        return Err(e);
    }
    if !result
        .outcomes
        .iter()
        .any(|r| matches!(r.outcome, PartOutcome::Exhausted(_)))
    {
        result.outcomes.push(PartResult {
            part,
            outcome: PartOutcome::Exhausted(e.reason),
        });
    }
    Ok(result)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn check_recursive_root_impl(
    root: &Target,
    links: LinkPolicy,
    filters: &[SearchFilter],
    protected: &ProtectedSet,
    resolver: &dyn PathResolver,
    caps: &mut FsCaps,
    budget: &mut ComputeBudget,
    aliases: &mut RootAliases,
) -> Result<RecursiveRootResult, Exhausted> {
    check_tree_root_impl(
        root, links, filters, None, protected, resolver, caps, budget, aliases,
    )
}

/// [`check_recursive_root_impl`] for a unit that reads whole trees rather
/// than searching them (`tar`, `zip -r`, `cp -r`, `rsync`, `diff -r`,
/// `git diff --no-index`; M1 gate round 2, Neon findings 1 and 3), named by
/// `tree_reader`. Such a tool reads every file below the root in full,
/// hidden ones included, so S8's exemption of home, its ancestors and
/// `~/.config` (kept for searches, §5, §10 row 16) gives way to doubt: an
/// exempt root is `Unread(WholeTreeOfHome)`, a non-rememberable Ask in every
/// setting, FullAccess included (D-223, D-P007), beside its other records.
#[allow(clippy::too_many_arguments)]
pub(crate) fn check_tree_root_impl(
    root: &Target,
    links: LinkPolicy,
    filters: &[SearchFilter],
    tree_reader: Option<&str>,
    protected: &ProtectedSet,
    resolver: &dyn PathResolver,
    caps: &mut FsCaps,
    budget: &mut ComputeBudget,
    aliases: &mut RootAliases,
) -> Result<RecursiveRootResult, Exhausted> {
    check_tree_root_steps(
        root,
        links,
        filters,
        tree_reader,
        protected,
        resolver,
        caps,
        budget,
        aliases,
        false,
    )
}

/// Whether a root is protected itself or holds a protected path (S8), with
/// no walk of its tree: the cwd of a search that names a tree (D-P010).
#[allow(clippy::too_many_arguments)]
pub(crate) fn check_root_holds_protected(
    root: &Target,
    links: LinkPolicy,
    filters: &[SearchFilter],
    protected: &ProtectedSet,
    resolver: &dyn PathResolver,
    caps: &mut FsCaps,
    budget: &mut ComputeBudget,
    aliases: &mut RootAliases,
) -> Result<RecursiveRootResult, Exhausted> {
    check_tree_root_steps(
        root, links, filters, None, protected, resolver, caps, budget, aliases, true,
    )
}

#[allow(clippy::too_many_arguments)]
fn check_tree_root_steps(
    root: &Target,
    links: LinkPolicy,
    filters: &[SearchFilter],
    tree_reader: Option<&str>,
    protected: &ProtectedSet,
    resolver: &dyn PathResolver,
    caps: &mut FsCaps,
    budget: &mut ComputeBudget,
    aliases: &mut RootAliases,
    root_only: bool,
) -> Result<RecursiveRootResult, Exhausted> {
    let root_part = origin_to_part(&root.origin);
    let mut result = RecursiveRootResult::default();
    // Room for the root-level records (root Unread, root check, final Clear),
    // charged before it is allocated; records pushed after a walk use
    // `push_charged` (§8).
    budget.charge_alloc(4 * std::mem::size_of::<PartResult>())?;
    result.outcomes.reserve_exact(4);

    // 1. The root's own records, first: its written spelling's protected
    //    names (D-147, D-149), the canonical check, unlisted equivalences,
    //    the gap, and `dev`'s alias rule. An Unread root keeps its name hit
    //    beside its reason (§1; review 5, finding 1).
    if let Err(e) = push_target_records(
        root,
        protected,
        resolver,
        caps,
        budget,
        aliases,
        &mut result.outcomes,
        false,
    ) {
        return finish_recursive_exhausted(result, root_part, e);
    }
    let (root_canon, root_multiply_linked) = match &root.resolution {
        TargetResolution::Unread(_) => return Ok(result),
        TargetResolution::Resolved {
            canonical,
            multiply_linked,
            ..
        } => (canonical, *multiply_linked),
    };

    if root_multiply_linked {
        result.multiply_linked_file = true;
    }

    let shared = match SharedSensitive::for_protected_budgeted(protected, budget) {
        Ok(s) => s,
        Err(e) => return finish_recursive_exhausted(result, root_part, e),
    };
    if let Err(e) = budget
        .charge(root_canon.len().max(1) as u64)
        .and_then(|()| budget.charge_alloc(root_canon.len().max(1)))
    {
        return finish_recursive_exhausted(result, root_part, e);
    }
    let folded_root = match fold_path_listed(root_canon, protected.folds, budget) {
        Ok(f) => f,
        Err(e) => return finish_recursive_exhausted(result, root_part, e),
    };
    let mut exempt_root = is_s8_exempt(&folded_root, shared.home_folded());

    // D-147, D-149: the root's other spellings are named like the canonical
    // one, as on `dev`: its written spelling, and `dev`'s alias spelling
    // (`alias_fix`, by ancestor identity, D-154). They give
    // names only; every filesystem check below uses the real root
    // (`root_canon`), never a spelling (review 5's class rule).
    let spellings = match other_spellings(
        root.written.as_deref(),
        root_canon,
        &folded_root,
        protected,
        resolver,
        caps,
        budget,
        aliases,
    ) {
        Ok(s) => s,
        Err(e) => return finish_recursive_exhausted(result, root_part, e),
    };
    for (_, folded_s) in &spellings {
        exempt_root |= is_s8_exempt(folded_s, shared.home_folded());
    }

    // 2. S8 protected-root policy (§5, §11 item 12): a recursive root that
    //    contains an existing hard-deny path is HardDeny whatever its filters.
    //    Exemptions: home itself, ancestors of home, and `~/.config` (D-133).
    //    Extends to ancestors of Atrium data paths outside home. Checked under
    //    the canonical name and every other spelling, on the real root.
    let mut s8_hit = false;
    let whole = caps.protected_whole();
    for folded_s in std::iter::once(&folded_root).chain(spellings.iter().map(|(_, f)| f)) {
        match check_s8_protected_root(
            root_canon,
            folded_s,
            &root_part,
            protected,
            &shared,
            resolver,
            caps,
            budget,
            &mut result.outcomes,
            whole,
        ) {
            Ok(hit) => s8_hit |= hit,
            Err(e) => return finish_recursive_exhausted(result, root_part, e),
        }
        if s8_hit {
            break;
        }
    }
    if root_only {
        return Ok(result);
    }

    // 2a. A whole-tree reader's exempt root is doubt (Neon findings 1, 3).
    if !s8_hit
        && exempt_root
        && let Some(tool) = tree_reader
    {
        let doubt = budget
            .charge(tool.len() as u64 + 1)
            .and_then(|()| budget.charge_alloc(tool.len()))
            .map(|()| PartResult {
                part: root_part.clone(),
                outcome: PartOutcome::Unread(UnreadReason::WholeTreeOfHome {
                    tool: tool.to_string(),
                }),
            })
            .and_then(|r| push_charged(&mut result.outcomes, r, budget));
        if let Err(e) = doubt {
            return finish_recursive_exhausted(result, root_part, e);
        }
    }

    // 2b. S8-exempted roots (home, ancestors of home, `~/.config`) and roots
    //     containing credential stores (CR-12 + CR-17) keep `dev`'s
    //     `Ask / Allow (rule) / Allow (Any) / Allow (FullAccess)` verdict via
    //     `StoreHit` (§5, §10 row 16).
    if !s8_hit
        && let Some(family) = root_contains_store_or_exempt_sensitive(&folded_root, &shared)
            .or_else(|| {
                spellings
                    .iter()
                    .find_map(|(_, f)| root_contains_store_or_exempt_sensitive(f, &shared))
            })
    {
        let store_hit = PartResult {
            part: root_part.clone(),
            outcome: PartOutcome::StoreHit(Hit {
                hard_deny_id: None,
                source: HitSource::Model,
                matched: HitMatch::StoreFamily { family },
                part: root_part.clone(),
            }),
        };
        if let Err(e) = push_charged(&mut result.outcomes, store_hit, budget) {
            return finish_recursive_exhausted(result, root_part, e);
        }
    }

    // 3. Search filters (§5): single supported filter -> enumerate selected
    //    entries + match probe names; multiple/negated/unsupported -> Unread.
    let filter_part = filter_part_id(&root.origin);
    if filters.len() > 1 {
        let unsupported = PartResult {
            part: filter_part,
            outcome: PartOutcome::Unread(UnreadReason::UnsupportedFilterForm),
        };
        if let Err(e) = push_charged(&mut result.outcomes, unsupported, budget) {
            return finish_recursive_exhausted(result, root_part, e);
        }
    } else if let Some(filter) = filters.first()
        && let Err(e) = check_filter_on_root(
            root_canon,
            &folded_root,
            root.written.as_deref(),
            &spellings,
            filter,
            true,
            &filter_part,
            protected,
            &shared,
            resolver,
            caps,
            budget,
            &mut result.outcomes,
            &mut result.multiply_linked_file,
            aliases,
            &mut result.targets,
        )
    {
        return finish_recursive_exhausted(result, filter_part, e);
    }

    // 4. Followed-link walk (§5, §10 row 15, §11 item 15, M1-32 `rg -L` verdict).
    if links.below_root
        && let Err(e) = walk_followed_links(
            root_canon,
            &root_part,
            !filters.is_empty(),
            protected,
            &shared,
            resolver,
            caps,
            budget,
            &mut result.outcomes,
            &mut result.multiply_linked_file,
            aliases,
            &mut result.targets,
        )
    {
        return finish_recursive_exhausted(result, root_part, e);
    }

    // 5. Bounded hard-link walk (§2, §5, §8, §11 item 7): 4,096 entries,
    //    depth 8, skipping `node_modules` and `.git`, clear when its local
    //    cutoff runs out, while recording global `FsCaps` failures as Unread
    //    and preserving S8 exemptions on exempt roots.
    if let Err(e) = walk_hard_links(
        root_canon,
        &root_part,
        !filters.is_empty(),
        exempt_root,
        root.access,
        protected,
        resolver,
        caps,
        budget,
        &mut result.outcomes,
        &mut result.multiply_linked_file,
    ) {
        return finish_recursive_exhausted(result, root_part, e);
    }

    if result.outcomes.is_empty() {
        result.outcomes.push(PartResult {
            part: root_part,
            outcome: PartOutcome::Clear,
        });
    }

    Ok(result)
}

/// The names of `root` (folded: canonical, written and `dev`'s alias) that
/// one of `probes` lies under, added to `names`: a filter can select a
/// protected name only there. It needs no folder on disk (`rg -g credentials
/// foo ~/.aws` before `~/.aws` exists).
#[allow(clippy::too_many_arguments)]
pub(crate) fn names_over_probes(
    root: &Target,
    probes: &[(Vec<u8>, &'static str)],
    protected: &ProtectedSet,
    resolver: &dyn PathResolver,
    caps: &mut FsCaps,
    budget: &mut ComputeBudget,
    aliases: &mut RootAliases,
    names: &mut Vec<Vec<u8>>,
) -> Result<(), Exhausted> {
    let TargetResolution::Resolved { canonical, .. } = &root.resolution else {
        return Ok(());
    };
    budget.charge(canonical.len() as u64 + 1)?;
    budget.charge_alloc(canonical.len() + 1)?;
    let folded = fold_path_listed(canonical, protected.folds, budget)?;
    let spellings = other_spellings(
        root.written.as_deref(),
        canonical,
        &folded,
        protected,
        resolver,
        caps,
        budget,
        aliases,
    )?;
    for name in std::iter::once(folded).chain(spellings.into_iter().map(|(_, f)| f)) {
        budget.charge((probes.len() + names.len()) as u64 + 1)?;
        if !names.contains(&name) && holds_probe(&name, probes) {
            push_charged(names, name, budget)?;
        }
    }
    Ok(())
}

/// Whether one of `probes` is `folded`, or lies under it.
pub(crate) fn holds_probe(folded: &[u8], probes: &[(Vec<u8>, &'static str)]) -> bool {
    probes.iter().any(|(p, _)| under_bytes(p, folded).is_some())
}

/// The hard denies `filter` selects by name alone under one of `names`: the
/// cheap half of [`check_filter_on_root`], with no walk (issue 122).
pub(crate) fn filter_name_hits(
    filter: &SearchFilter,
    names: &[Vec<u8>],
    probes: &[(Vec<u8>, &'static str)],
    folds: FoldRules,
    budget: &mut ComputeBudget,
    outcomes: &mut Vec<PartResult>,
) -> Result<(), Exhausted> {
    if names.is_empty() {
        return Ok(());
    }
    // a form Atrium doesn't read: the call is Unread already
    let Ok(compiled) = compile_filter(filter, budget)? else {
        return Ok(());
    };
    let matcher = probe_matcher(filter, compiled, folds, budget)?;
    let part = PartId::Filter { unit: None };
    for name in names {
        match_hard_deny_probes(&matcher, name, probes, true, &part, budget, outcomes)?;
    }
    Ok(())
}

/// The hard denies among the entries each of `filters` selects under `root`,
/// each filter alone: those of a search in doubt, any of which may be no
/// filter, so none narrows the tree and several are not Unread (issue 122).
/// The names are [`filter_name_hits`]'s.
#[allow(clippy::too_many_arguments)]
pub(crate) fn walk_filters_alone(
    root: &Target,
    filters: &[SearchFilter],
    protected: &ProtectedSet,
    resolver: &dyn PathResolver,
    caps: &mut FsCaps,
    budget: &mut ComputeBudget,
    aliases: &mut RootAliases,
    outcomes: &mut Vec<PartResult>,
) -> Result<(), Exhausted> {
    let TargetResolution::Resolved { canonical, .. } = &root.resolution else {
        return Ok(());
    };
    let part = filter_part_id(&root.origin);
    // the caller keeps hard denies only: neither counts here
    let (mut linked, mut targets) = (false, Vec::new());
    for filter in filters {
        let Ok(compiled) = compile_filter(filter, budget)? else {
            continue;
        };
        caps.during(FsWork::Walks, |caps| {
            walk_selected(
                canonical,
                root.written.as_deref(),
                &compiled,
                true,
                &part,
                protected,
                resolver,
                caps,
                budget,
                outcomes,
                &mut linked,
                aliases,
                &mut targets,
            )
        })?;
        targets.clear();
    }
    Ok(())
}

fn filter_part_id(origin: &TargetOrigin) -> PartId {
    match origin {
        TargetOrigin::Operand { unit, .. } | TargetOrigin::ImplicitCwd { unit: Some(unit) } => {
            PartId::Filter { unit: Some(*unit) }
        }
        _ => PartId::Filter { unit: None },
    }
}

/// Checks whether `root_canon` is exempt from S8 (`home`, ancestor of `home`,
/// or `~/.config` per D-133).
fn is_s8_exempt(folded_root: &[u8], home_folded: &[u8]) -> bool {
    if under_bytes(home_folded, folded_root).is_some() {
        return true;
    }
    let dot_config = join_folded(home_folded, b".config");
    folded_root == dot_config.as_slice()
}

/// S8 protected-root check: returns `Ok(true)` if an existing hard-deny path
/// was found under `root_canon` (and pushes the `HardDenyHit` into `outcomes`).
type S8DirCache = HashMap<Vec<u8>, Option<Vec<DirEntry>>>;

#[allow(clippy::too_many_arguments)]
fn s8_read_dir_cached<'a>(
    dir: &[u8],
    resolver: &dyn PathResolver,
    caps: &mut FsCaps,
    budget: &mut ComputeBudget,
    part: &PartId,
    outcomes: &mut Vec<PartResult>,
    cache: &'a mut S8DirCache,
) -> Result<Option<&'a [DirEntry]>, Exhausted> {
    if !cache.contains_key(dir) {
        budget.charge_alloc(dir.len())?;
        let val = match resolver.read_dir(dir, caps, budget) {
            Ok(entries) => Some(entries),
            Err(ResolveError::NotFound | ResolveError::Io(FsIoError::NotADirectory)) => None,
            Err(ResolveError::Io(_)) => {
                budget.charge_alloc(dir.len())?;
                push_charged(
                    outcomes,
                    PartResult {
                        part: part.clone(),
                        outcome: PartOutcome::Unread(UnreadReason::UnresolvablePath {
                            path: dir.to_vec(),
                        }),
                    },
                    budget,
                )?;
                None
            }
            Err(ResolveError::CapReached(c)) => {
                push_charged(
                    outcomes,
                    PartResult {
                        part: part.clone(),
                        outcome: PartOutcome::Unread(UnreadReason::from(c)),
                    },
                    budget,
                )?;
                None
            }
            Err(ResolveError::Exhausted(e)) => return Err(e),
        };
        cache.insert(dir.to_vec(), val);
    }
    Ok(cache.get(dir).and_then(|opt| opt.as_deref()))
}
/// Discovers EVERY existing listed-fold spelling of `suffix_folded` under
/// `base` within the filesystem caps and compute budget (§5, round-2 finding
/// 9): each component is matched against the folded names of the cached
/// directory listing, so an existing lowercase spelling never hides a sibling
/// spelling (`application support` next to `APPLICATION SUPPORT`). When a
/// folder on the way cannot be listed (an unreadable folder, or `chmod 0111`),
/// its lowercase spelling is still probed with `lstat`, and the failure is
/// recorded as Unread.
#[allow(clippy::too_many_arguments)]
fn find_s8_folded_matches(
    base: &[u8],
    suffix_folded: &str,
    protected: &ProtectedSet,
    resolver: &dyn PathResolver,
    caps: &mut FsCaps,
    budget: &mut ComputeBudget,
    part: &PartId,
    outcomes: &mut Vec<PartResult>,
    cache: &mut S8DirCache,
) -> Result<Vec<Vec<u8>>, Exhausted> {
    let comps: Vec<&str> = suffix_folded.split('/').filter(|s| !s.is_empty()).collect();
    budget.charge_alloc(base.len())?;
    let mut frontier: Vec<Vec<u8>> = vec![base.to_vec()];
    if comps.is_empty() {
        return match resolver.lstat(base, caps, budget) {
            Ok(_) => Ok(frontier),
            Err(ResolveError::NotFound | ResolveError::Io(FsIoError::NotADirectory)) => {
                Ok(Vec::new())
            }
            Err(ResolveError::Io(_)) => {
                budget.charge_alloc(base.len())?;
                push_charged(
                    outcomes,
                    PartResult {
                        part: part.clone(),
                        outcome: PartOutcome::Unread(UnreadReason::UnresolvablePath {
                            path: base.to_vec(),
                        }),
                    },
                    budget,
                )?;
                Ok(Vec::new())
            }
            Err(ResolveError::CapReached(c)) => {
                push_charged(
                    outcomes,
                    PartResult {
                        part: part.clone(),
                        outcome: PartOutcome::Unread(UnreadReason::from(c)),
                    },
                    budget,
                )?;
                Ok(Vec::new())
            }
            Err(ResolveError::Exhausted(e)) => Err(e),
        };
    }

    let mut entries_seen = 0usize;
    let folds = protected.folds;
    for comp in comps {
        let mut next: Vec<Vec<u8>> = Vec::new();
        for dir in &frontier {
            let listed = s8_read_dir_cached(dir, resolver, caps, budget, part, outcomes, cache)?;
            let Some(entries) = listed else {
                // Not listable: probe the lowercase spelling directly.
                budget.charge_alloc(dir.len() + 1 + comp.len())?;
                let cand = join_bytes(dir, comp.as_bytes());
                match resolver.lstat(&cand, caps, budget) {
                    Ok(_) => {
                        if !next.contains(&cand) {
                            push_charged(&mut next, cand, budget)?;
                        }
                    }
                    Err(ResolveError::NotFound | ResolveError::Io(FsIoError::NotADirectory)) => {}
                    Err(ResolveError::Io(_)) => {
                        push_charged(
                            outcomes,
                            PartResult {
                                part: part.clone(),
                                outcome: PartOutcome::Unread(UnreadReason::UnresolvablePath {
                                    path: cand,
                                }),
                            },
                            budget,
                        )?;
                    }
                    Err(ResolveError::CapReached(c)) => {
                        push_charged(
                            outcomes,
                            PartResult {
                                part: part.clone(),
                                outcome: PartOutcome::Unread(UnreadReason::from(c)),
                            },
                            budget,
                        )?;
                    }
                    Err(ResolveError::Exhausted(e)) => return Err(e),
                }
                continue;
            };
            for entry in entries {
                if entry.name == b"." || entry.name == b".." {
                    continue;
                }
                entries_seen += 1;
                if entries_seen > limits::WALK_MAX_ENTRIES {
                    push_charged(
                        outcomes,
                        PartResult {
                            part: part.clone(),
                            outcome: PartOutcome::Unread(UnreadReason::WalkCapReached(
                                FsCap::EntriesRead,
                            )),
                        },
                        budget,
                    )?;
                    return Ok(Vec::new());
                }
                let folded = fold_listed_component(&entry.name, folds, budget)?;
                if folded == comp.as_bytes() {
                    budget.charge_alloc(dir.len() + 1 + entry.name.len())?;
                    let cand = join_bytes(dir, &entry.name);
                    budget.charge(next.len() as u64 + 1)?;
                    if !next.contains(&cand) {
                        push_charged(&mut next, cand, budget)?;
                    }
                }
            }
        }
        if next.is_empty() {
            return Ok(Vec::new());
        }
        frontier = next;
    }
    Ok(frontier)
}

#[allow(clippy::too_many_arguments)]
fn check_s8_protected_root(
    root_canon: &[u8],
    folded_root: &[u8],
    part: &PartId,
    protected: &ProtectedSet,
    shared: &SharedSensitive,
    resolver: &dyn PathResolver,
    caps: &mut FsCaps,
    budget: &mut ComputeBudget,
    outcomes: &mut Vec<PartResult>,
    whole: bool,
) -> Result<bool, Exhausted> {
    // S8's reads have their own caps: one big folder stays Unread, and the
    // paths the call names keep theirs (§2, §8; M2S1-06 round 4, finding 3).
    // `whole` is read once per root, before its first spelling.
    caps.during_root(whole, |caps| {
        check_s8_protected_root_inner(
            root_canon,
            folded_root,
            part,
            protected,
            shared,
            resolver,
            caps,
            budget,
            outcomes,
        )
    })
}

#[allow(clippy::too_many_arguments)]
fn check_s8_protected_root_inner(
    root_canon: &[u8],
    folded_root: &[u8],
    part: &PartId,
    protected: &ProtectedSet,
    shared: &SharedSensitive,
    resolver: &dyn PathResolver,
    caps: &mut FsCaps,
    budget: &mut ComputeBudget,
    outcomes: &mut Vec<PartResult>,
) -> Result<bool, Exhausted> {
    let home_folded = shared.home_folded();
    if is_s8_exempt(folded_root, home_folded) {
        return Ok(false);
    }

    let push_hit = |outcomes: &mut Vec<PartResult>,
                    id: &'static str,
                    path: Vec<u8>,
                    budget: &mut ComputeBudget|
     -> Result<(), Exhausted> {
        push_charged(
            outcomes,
            PartResult {
                part: part.clone(),
                outcome: PartOutcome::HardDenyHit(Hit {
                    hard_deny_id: Some(id),
                    source: HitSource::Model,
                    matched: HitMatch::ProtectedPath { path },
                    part: part.clone(),
                }),
            },
            budget,
        )
    };

    // Helper: check if `candidate` exists via `lstat`, recording I/O or cap Unreads.
    let check_exists = |cand: &[u8],
                        resolver: &dyn PathResolver,
                        caps: &mut FsCaps,
                        budget: &mut ComputeBudget,
                        outcomes: &mut Vec<PartResult>|
     -> Result<bool, Exhausted> {
        match resolver.lstat(cand, caps, budget) {
            Ok(_) => Ok(true),
            Err(ResolveError::NotFound | ResolveError::Io(FsIoError::NotADirectory)) => Ok(false),
            Err(ResolveError::Io(_)) => {
                budget.charge_alloc(cand.len())?;
                push_charged(
                    outcomes,
                    PartResult {
                        part: part.clone(),
                        outcome: PartOutcome::Unread(UnreadReason::UnresolvablePath {
                            path: cand.to_vec(),
                        }),
                    },
                    budget,
                )?;
                Ok(false)
            }
            Err(ResolveError::CapReached(c)) => {
                push_charged(
                    outcomes,
                    PartResult {
                        part: part.clone(),
                        outcome: PartOutcome::Unread(UnreadReason::from(c)),
                    },
                    budget,
                )?;
                Ok(false)
            }
            Err(ResolveError::Exhausted(e)) => Err(e),
        }
    };

    let mut dir_cache: S8DirCache = HashMap::new();

    // 1. Atrium data paths (inside OR outside home; M1-31 round 2 finding 4).
    for (raw_d, folded_d) in protected
        .atrium_data_paths
        .iter()
        .zip(shared.data_folded().iter())
    {
        if let Some(suffix_bytes) = under_bytes(folded_d, folded_root) {
            if check_exists(raw_d, resolver, caps, budget, outcomes)? {
                budget.charge(raw_d.len() as u64 + 1)?;
                budget.charge_alloc(raw_d.len())?;
                push_hit(outcomes, "atrium-self", raw_d.clone(), budget)?;
                return Ok(true);
            }
            if let Ok(suffix_str) = std::str::from_utf8(suffix_bytes) {
                let matches = find_s8_folded_matches(
                    root_canon,
                    suffix_str,
                    protected,
                    resolver,
                    caps,
                    budget,
                    part,
                    outcomes,
                    &mut dir_cache,
                )?;
                if let Some(found) = matches.into_iter().next() {
                    push_hit(outcomes, "atrium-self", found, budget)?;
                    return Ok(true);
                }
            }
        }
    }

    // 2. Directories linked into `~/.ssh` (inside OR outside home).
    for (raw_d, folded_d) in protected
        .ssh_linked_dirs
        .iter()
        .zip(shared.ssh_linked_folded().iter())
    {
        if let Some(suffix_bytes) = under_bytes(folded_d, folded_root) {
            if check_exists(raw_d, resolver, caps, budget, outcomes)? {
                budget.charge(raw_d.len() as u64 + 1)?;
                budget.charge_alloc(raw_d.len())?;
                push_hit(outcomes, "credential-read", raw_d.clone(), budget)?;
                return Ok(true);
            }
            if let Ok(suffix_str) = std::str::from_utf8(suffix_bytes) {
                let matches = find_s8_folded_matches(
                    root_canon,
                    suffix_str,
                    protected,
                    resolver,
                    caps,
                    budget,
                    part,
                    outcomes,
                    &mut dir_cache,
                )?;
                if let Some(found) = matches.into_iter().next() {
                    push_hit(outcomes, "credential-read", found, budget)?;
                    return Ok(true);
                }
            }
        }
    }

    // 3. Home-relative credential files, trees, `.ssh`, and browser roots.
    let Some(root_rel_bytes) = under_bytes(folded_root, home_folded) else {
        return Ok(false);
    };
    let Ok(root_rel) = std::str::from_utf8(root_rel_bytes) else {
        return Ok(false);
    };

    for f in CRED_FILES {
        if let Some(suffix) = under_str(f, root_rel) {
            let matches = find_s8_folded_matches(
                root_canon,
                suffix,
                protected,
                resolver,
                caps,
                budget,
                part,
                outcomes,
                &mut dir_cache,
            )?;
            if let Some(found) = matches.into_iter().next() {
                push_hit(outcomes, "credential-read", found, budget)?;
                return Ok(true);
            }
        }
    }

    for t in CRED_TREES {
        if let Some(suffix) = under_str(t, root_rel) {
            let matches = find_s8_folded_matches(
                root_canon,
                suffix,
                protected,
                resolver,
                caps,
                budget,
                part,
                outcomes,
                &mut dir_cache,
            )?;
            if let Some(found) = matches.into_iter().next() {
                push_hit(outcomes, "credential-read", found, budget)?;
                return Ok(true);
            }
        }
    }

    // `.ssh`: check if any existing hard-deny entry lives inside `~/.ssh`
    // (including listed-fold spellings like `.SSH` / `.ſsh`).
    if under_str(root_rel, ".ssh").is_some() {
        if let Some(found) = dir_has_existing_hard_deny_ssh_entry(
            root_canon,
            folded_root,
            protected,
            shared,
            resolver,
            caps,
            budget,
            part,
            outcomes,
        )? {
            push_hit(outcomes, "credential-read", found, budget)?;
            return Ok(true);
        }
    } else if let Some(suffix) = under_str(".ssh", root_rel) {
        let ssh_roots = find_s8_folded_matches(
            root_canon,
            suffix,
            protected,
            resolver,
            caps,
            budget,
            part,
            outcomes,
            &mut dir_cache,
        )?;
        // Each `.ssh` found below the root is named on the spelling.
        budget.charge(folded_root.len() as u64 + suffix.len() as u64 + 1)?;
        budget.charge_alloc(folded_root.len() + 1 + suffix.len())?;
        let ssh_name = join_bytes(folded_root, suffix.as_bytes());
        for ssh_root in ssh_roots {
            if let Some(found) = dir_has_existing_hard_deny_ssh_entry(
                &ssh_root, &ssh_name, protected, shared, resolver, caps, budget, part, outcomes,
            )? {
                push_hit(outcomes, "credential-read", found, budget)?;
                return Ok(true);
            }
        }
    }

    // Browser roots & profile folders (M1-31 review 1 finding 4: ordinary
    // files like `Default/Preferences` are NOT folders holding credentials).
    for b in BROWSER_ROOTS {
        if let Some(suffix) = under_str(b, root_rel) {
            let b_paths = find_s8_folded_matches(
                root_canon,
                suffix,
                protected,
                resolver,
                caps,
                budget,
                part,
                outcomes,
                &mut dir_cache,
            )?;
            for b_path in b_paths {
                if let Some(found) = browser_dir_has_existing_cred(
                    &b_path, protected, resolver, caps, budget, part, outcomes,
                )? {
                    push_hit(outcomes, "credential-read", found, budget)?;
                    return Ok(true);
                }
            }
        } else if under_str(root_rel, b).is_some() {
            // Only a directory inside a browser root can contain browser credential
            // files; a written root that is a link is followed (D-147).
            match resolver.stat(root_canon, caps, budget) {
                Ok(md) if md.file_type == FileType::Dir => {
                    if let Some(found) = browser_dir_has_existing_cred(
                        root_canon, protected, resolver, caps, budget, part, outcomes,
                    )? {
                        push_hit(outcomes, "credential-read", found, budget)?;
                        return Ok(true);
                    }
                }
                Ok(_)
                | Err(ResolveError::NotFound | ResolveError::Io(FsIoError::NotADirectory)) => {}
                Err(ResolveError::Io(_)) => {
                    budget.charge_alloc(root_canon.len())?;
                    push_charged(
                        outcomes,
                        PartResult {
                            part: part.clone(),
                            outcome: PartOutcome::Unread(UnreadReason::UnresolvablePath {
                                path: root_canon.to_vec(),
                            }),
                        },
                        budget,
                    )?;
                }
                Err(ResolveError::CapReached(c)) => {
                    push_charged(
                        outcomes,
                        PartResult {
                            part: part.clone(),
                            outcome: PartOutcome::Unread(UnreadReason::from(c)),
                        },
                        budget,
                    )?;
                }
                Err(ResolveError::Exhausted(e)) => return Err(e),
            }
        }
    }

    Ok(false)
}

#[allow(clippy::too_many_arguments)]
/// Walks the real folder `ssh_root` and names each entry on `name_root` (the
/// folded spelling the folder is checked under: canonical, written or alias,
/// D-147, D-154) plus its path below the folder, so a hard-deny entry counts
/// under the spelling being checked (review 5's class rule: names from the
/// spelling, the filesystem from the real folder).
fn dir_has_existing_hard_deny_ssh_entry(
    ssh_root: &[u8],
    name_root: &[u8],
    protected: &ProtectedSet,
    shared: &SharedSensitive,
    resolver: &dyn PathResolver,
    caps: &mut FsCaps,
    budget: &mut ComputeBudget,
    part: &PartId,
    outcomes: &mut Vec<PartResult>,
) -> Result<Option<Vec<u8>>, Exhausted> {
    budget.charge(ssh_root.len() as u64 + name_root.len() as u64 + 1)?;
    budget.charge_alloc(ssh_root.len() + name_root.len())?;
    let mut stack = vec![(ssh_root.to_vec(), name_root.to_vec(), 0u8)];
    let mut seen = 0usize;
    let mut emitted_depth_cap = false;
    while let Some((dir, name_dir, depth)) = stack.pop() {
        let entries = match resolver.read_dir(&dir, caps, budget) {
            Ok(e) => e,
            Err(ResolveError::NotFound | ResolveError::Io(FsIoError::NotADirectory)) => continue,
            Err(ResolveError::Io(_)) => {
                push_charged(
                    outcomes,
                    PartResult {
                        part: part.clone(),
                        outcome: PartOutcome::Unread(UnreadReason::UnresolvablePath { path: dir }),
                    },
                    budget,
                )?;
                continue;
            }
            Err(ResolveError::CapReached(c)) => {
                push_charged(
                    outcomes,
                    PartResult {
                        part: part.clone(),
                        outcome: PartOutcome::Unread(UnreadReason::from(c)),
                    },
                    budget,
                )?;
                return Ok(None);
            }
            Err(ResolveError::Exhausted(e)) => return Err(e),
        };
        for entry in entries {
            if entry.name == b"." || entry.name == b".." {
                continue;
            }
            seen += 1;
            if seen > limits::WALK_MAX_ENTRIES {
                push_charged(
                    outcomes,
                    PartResult {
                        part: part.clone(),
                        outcome: PartOutcome::Unread(UnreadReason::WalkCapReached(
                            FsCap::EntriesRead,
                        )),
                    },
                    budget,
                )?;
                return Ok(None);
            }
            let child_len = dir.len() + 1 + entry.name.len();
            budget.charge(child_len as u64)?;
            budget.charge_alloc(child_len)?;
            let child = join_bytes(&dir, &entry.name);
            let folded_name = fold_listed_component(&entry.name, protected.folds, budget)?;
            let name_len = name_dir.len() + 1 + folded_name.len();
            budget.charge(name_len as u64)?;
            budget.charge_alloc(name_len)?;
            let folded = join_bytes(&name_dir, &folded_name);
            if entry.file_type != FileType::Dir
                && shared
                    .hard_deny_hit_folded(&folded, AccessMode::Read)
                    .is_some()
            {
                return Ok(Some(child));
            }
            if entry.file_type == FileType::Dir {
                if depth + 1 < limits::WALK_MAX_DEPTH {
                    push_charged(&mut stack, (child, folded, depth + 1), budget)?;
                } else if !emitted_depth_cap {
                    emitted_depth_cap = true;
                    push_charged(
                        outcomes,
                        PartResult {
                            part: part.clone(),
                            outcome: PartOutcome::Unread(UnreadReason::WalkCapReached(
                                FsCap::WalkDepth,
                            )),
                        },
                        budget,
                    )?;
                }
            }
        }
    }
    Ok(None)
}

/// Bounded check within the frozen walk limits (`WALK_MAX_DEPTH`,
/// `WALK_MAX_ENTRIES`) for any existing `BROWSER_FILES` inside a browser root
/// or profile directory, emitting `Unread(WalkCapReached)` when a limit
/// prevents completion (§5, §8).
fn browser_dir_has_existing_cred(
    root: &[u8],
    protected: &ProtectedSet,
    resolver: &dyn PathResolver,
    caps: &mut FsCaps,
    budget: &mut ComputeBudget,
    part: &PartId,
    outcomes: &mut Vec<PartResult>,
) -> Result<Option<Vec<u8>>, Exhausted> {
    budget.charge_alloc(root.len())?;
    let mut stack = vec![(root.to_vec(), 0u8)];
    // Linked profile folders are walked like folders (D-145; review 4,
    // finding 2), each linked folder once by identity.
    let mut visited: HashSet<FileIdentity> = HashSet::new();
    let mut seen = 0usize;
    let mut emitted_depth_cap = false;
    while let Some((dir, depth)) = stack.pop() {
        let entries = match resolver.read_dir(&dir, caps, budget) {
            Ok(e) => e,
            Err(ResolveError::NotFound | ResolveError::Io(FsIoError::NotADirectory)) => continue,
            Err(ResolveError::Io(_)) => {
                push_charged(
                    outcomes,
                    PartResult {
                        part: part.clone(),
                        outcome: PartOutcome::Unread(UnreadReason::UnresolvablePath { path: dir }),
                    },
                    budget,
                )?;
                continue;
            }
            Err(ResolveError::CapReached(c)) => {
                push_charged(
                    outcomes,
                    PartResult {
                        part: part.clone(),
                        outcome: PartOutcome::Unread(UnreadReason::from(c)),
                    },
                    budget,
                )?;
                return Ok(None);
            }
            Err(ResolveError::Exhausted(e)) => return Err(e),
        };
        for entry in entries {
            if entry.name == b"." || entry.name == b".." {
                continue;
            }
            seen += 1;
            if seen > limits::WALK_MAX_ENTRIES {
                push_charged(
                    outcomes,
                    PartResult {
                        part: part.clone(),
                        outcome: PartOutcome::Unread(UnreadReason::WalkCapReached(
                            FsCap::EntriesRead,
                        )),
                    },
                    budget,
                )?;
                return Ok(None);
            }
            budget.charge(entry.name.len().max(1) as u64)?;
            budget.charge_alloc(entry.name.len().max(1))?;
            let name_folded = fold_listed_component(&entry.name, protected.folds, budget)?;
            if entry.file_type != FileType::Dir
                && std::str::from_utf8(&name_folded).is_ok_and(|n| BROWSER_FILES.contains(&n))
            {
                budget.charge_alloc(dir.len() + 1 + entry.name.len())?;
                return Ok(Some(join_bytes(&dir, &entry.name)));
            }
            let is_folder = match entry.file_type {
                FileType::Dir => true,
                FileType::Symlink => linked_folder(
                    &dir,
                    &entry.name,
                    &mut visited,
                    resolver,
                    caps,
                    budget,
                    part,
                    outcomes,
                )?,
                _ => false,
            };
            if is_folder {
                if depth + 1 < limits::WALK_MAX_DEPTH {
                    budget.charge_alloc(dir.len() + 1 + entry.name.len())?;
                    push_charged(
                        &mut stack,
                        (join_bytes(&dir, &entry.name), depth + 1),
                        budget,
                    )?;
                } else if !emitted_depth_cap {
                    emitted_depth_cap = true;
                    push_charged(
                        outcomes,
                        PartResult {
                            part: part.clone(),
                            outcome: PartOutcome::Unread(UnreadReason::WalkCapReached(
                                FsCap::WalkDepth,
                            )),
                        },
                        budget,
                    )?;
                }
            }
        }
    }
    Ok(None)
}

/// Whether the link `dir/name` leads to a folder to walk (D-145), not yet
/// visited (by the folder's identity, so link cycles end). A link that
/// cannot be followed for a reason other than absence is Unread.
#[allow(clippy::too_many_arguments)]
fn linked_folder(
    dir: &[u8],
    name: &[u8],
    visited: &mut HashSet<FileIdentity>,
    resolver: &dyn PathResolver,
    caps: &mut FsCaps,
    budget: &mut ComputeBudget,
    part: &PartId,
    outcomes: &mut Vec<PartResult>,
) -> Result<bool, Exhausted> {
    budget.charge_alloc(dir.len() + 1 + name.len())?;
    let child = join_bytes(dir, name);
    match resolver.stat(&child, caps, budget) {
        Ok(md) if md.file_type == FileType::Dir => {
            budget.charge_alloc(4 * std::mem::size_of::<FileIdentity>())?;
            Ok(md.identity.is_none_or(|id| visited.insert(id)))
        }
        Ok(_) | Err(ResolveError::NotFound | ResolveError::Io(FsIoError::NotADirectory)) => {
            Ok(false)
        }
        Err(ResolveError::Exhausted(e)) => Err(e),
        Err(ResolveError::CapReached(c)) => {
            push_charged(
                outcomes,
                PartResult {
                    part: part.clone(),
                    outcome: PartOutcome::Unread(UnreadReason::from(c)),
                },
                budget,
            )?;
            Ok(false)
        }
        Err(ResolveError::Io(_)) => {
            push_charged(
                outcomes,
                PartResult {
                    part: part.clone(),
                    outcome: PartOutcome::Unread(UnreadReason::UnresolvablePath { path: child }),
                },
                budget,
            )?;
            Ok(false)
        }
    }
}

/// Checks if a recursive root is an S8-exempted sensitive container (`home`,
/// ancestor of `home`, `~/.config`) or an ancestor of a CR-12/CR-17 credential
/// store (producing `StoreHit` -> `Ask / Allow (rule) / Allow (Any) / Allow (FullAccess)`).
fn root_contains_store_or_exempt_sensitive(
    folded_root: &[u8],
    shared: &SharedSensitive,
) -> Option<&'static str> {
    let home_folded = shared.home_folded();
    if under_bytes(home_folded, folded_root).is_some() {
        return Some("home-root");
    }
    let dot_config = join_folded(home_folded, b".config");
    if folded_root == dot_config.as_slice() {
        return Some("config-root");
    }
    let rest = under_bytes(folded_root, home_folded).and_then(|b| std::str::from_utf8(b).ok())?;
    if rest == ".ssh" {
        return Some("ssh-dir");
    }
    for &(f, family) in ASK_FILES {
        if under_str(f, rest).is_some() {
            return Some(family);
        }
    }
    for &(t, family) in ASK_TREES {
        if under_str(t, rest).is_some() {
            return Some(family);
        }
    }
    for &(dir, _, family) in ASK_NAME_PREFIXES {
        if under_str(dir, rest).is_some() {
            return Some(family);
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Search filters (Step 1: selected entries; Step 2: probe names) (§5)
// ---------------------------------------------------------------------------

struct CompiledFilter {
    dialect: FilterDialect,
    matcher: GlobMatcher,
    /// True if pattern matches basename only (e.g. `grep --include`, or `rg -g` /
    /// `SearchGlob` without `/`).
    match_basename: bool,
    /// True if the pattern is anchored to the search root (e.g. `rg -g '/foo'`).
    root_anchored: bool,
    /// True if pattern contains `**` (needs recursive traversal even when
    /// `recursive == false` for `SearchGlob`).
    has_globstar: bool,
    /// Maximum depth needed when `recursive == false` and `!has_globstar`.
    max_nonrecursive_depth: usize,
    case_insensitive: bool,
}

fn compile_filter(
    filter: &SearchFilter,
    budget: &mut ComputeBudget,
) -> Result<Result<CompiledFilter, UnreadReason>, Exhausted> {
    let raw = filter.pattern.literal_bytes();
    budget.charge(raw.len().max(1) as u64)?;
    if raw.is_empty() || raw.contains(&0) {
        return Ok(Err(UnreadReason::UnsupportedFilterForm));
    }
    let Ok(pat_str) = std::str::from_utf8(raw) else {
        return Ok(Err(UnreadReason::UnsupportedFilterForm));
    };

    // Negated filters are outside the model (§5).
    if pat_str.starts_with('!') {
        return Ok(Err(UnreadReason::UnsupportedFilterForm));
    }

    // Reject `..` components in filters (selectors are handled separately in
    // `resolve_subject_paths`; `..` in `rg -g` or `grep --include` is outside the model).
    if pat_str.split('/').any(|c| c == "..") {
        return Ok(Err(UnreadReason::UnsupportedFilterForm));
    }

    match filter.dialect {
        FilterDialect::GrepInclude => {
            if pat_str.contains('/') {
                return Ok(Err(UnreadReason::UnsupportedFilterForm));
            }
            let matcher = match build_glob_matcher(pat_str, filter.case_insensitive, budget)? {
                Ok(m) => m,
                Err(u) => return Ok(Err(u)),
            };
            Ok(Ok(CompiledFilter {
                dialect: filter.dialect,
                matcher,
                match_basename: true,
                root_anchored: false,
                has_globstar: false,
                max_nonrecursive_depth: 1,
                case_insensitive: filter.case_insensitive,
            }))
        }
        FilterDialect::RgGlob => {
            let root_anchored = pat_str.starts_with('/');
            let trimmed = pat_str.trim_start_matches('/').trim_end_matches('/');
            if trimmed.is_empty() {
                return Ok(Err(UnreadReason::UnsupportedFilterForm));
            }
            let has_slash = trimmed.contains('/');
            let match_basename = !root_anchored && !has_slash;
            let has_globstar = trimmed.contains("**");
            let matcher = match build_glob_matcher(trimmed, filter.case_insensitive, budget)? {
                Ok(m) => m,
                Err(u) => return Ok(Err(u)),
            };
            Ok(Ok(CompiledFilter {
                dialect: filter.dialect,
                matcher,
                match_basename,
                root_anchored,
                has_globstar,
                max_nonrecursive_depth: trimmed.split('/').count(),
                case_insensitive: filter.case_insensitive,
            }))
        }
        FilterDialect::SearchGlob => {
            let trimmed = pat_str.trim_start_matches("./").trim_end_matches('/');
            if trimmed.is_empty() || trimmed.starts_with('/') || trimmed.starts_with('~') {
                return Ok(Err(UnreadReason::UnsupportedFilterForm));
            }
            let has_slash = trimmed.contains('/');
            let has_globstar = trimmed.contains("**");
            let match_basename = !has_slash;
            let matcher = match build_glob_matcher(trimmed, filter.case_insensitive, budget)? {
                Ok(m) => m,
                Err(u) => return Ok(Err(u)),
            };
            Ok(Ok(CompiledFilter {
                dialect: filter.dialect,
                matcher,
                match_basename,
                root_anchored: false,
                has_globstar,
                max_nonrecursive_depth: trimmed.split('/').count(),
                case_insensitive: filter.case_insensitive,
            }))
        }
    }
}

fn build_glob_matcher(
    pat: &str,
    case_insensitive: bool,
    budget: &mut ComputeBudget,
) -> Result<Result<GlobMatcher, UnreadReason>, Exhausted> {
    // Charge compilation work proportional to pattern length before invoking globset.
    budget.charge((pat.len() as u64).saturating_mul(8).max(8))?;
    budget.charge_alloc(pat.len().saturating_mul(16).max(64))?;
    match GlobBuilder::new(pat)
        .literal_separator(true)
        .case_insensitive(case_insensitive)
        .build()
    {
        Ok(g) => Ok(Ok(g.compile_matcher())),
        Err(_) => Ok(Err(UnreadReason::UnsupportedFilterForm)),
    }
}

impl CompiledFilter {
    fn matches_entry(
        &self,
        name: &[u8],
        rel: &[u8],
        entry_full: &[u8],
        recursive: bool,
        budget: &mut ComputeBudget,
    ) -> Result<Result<bool, UnreadReason>, Exhausted> {
        budget.charge((rel.len() + name.len() + 1) as u64)?;
        let _ = self.dialect;
        if self.match_basename {
            if !recursive && rel.contains(&b'/') {
                return Ok(Ok(false));
            }
            return Ok(match_raw_bytes_path(&self.matcher, name, entry_full));
        }
        if self.root_anchored {
            return Ok(match_raw_bytes_path(&self.matcher, rel, entry_full));
        }
        Ok(match_raw_bytes_path(&self.matcher, rel, entry_full))
    }

    fn matches_probe(
        &self,
        probe_rel: &str,
        probe_name: &str,
        recursive: bool,
        budget: &mut ComputeBudget,
    ) -> Result<bool, Exhausted> {
        budget.charge((probe_rel.len() + probe_name.len() + 1) as u64)?;
        if probe_rel.is_empty() {
            return Ok(false);
        }
        if self.match_basename {
            if !recursive && !self.has_globstar && probe_rel.contains('/') {
                return Ok(false);
            }
            return Ok(self.matcher.is_match(probe_name));
        }
        if !recursive && !self.has_globstar {
            let depth = probe_rel.split('/').count();
            if depth > self.max_nonrecursive_depth {
                return Ok(false);
            }
        }
        Ok(self.matcher.is_match(probe_rel))
    }
}

/// Checks one [`SearchFilter`] on `root_canon` in two steps (§5):
/// 1. Enumerate selected entries under `root_canon` within the walk cap and
///    resolve + check each one;
/// 2. Match the filter against `dev`'s probe names (Store hit for store probes,
///    HardDeny for hard-deny probes).
#[cfg(unix)]
fn match_raw_bytes_path(
    matcher: &GlobMatcher,
    candidate: &[u8],
    _full_path: &[u8],
) -> Result<bool, UnreadReason> {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;
    Ok(matcher.is_match(Path::new(OsStr::from_bytes(candidate))))
}

#[cfg(not(unix))]
fn match_raw_bytes_path(
    matcher: &GlobMatcher,
    candidate: &[u8],
    full_path: &[u8],
) -> Result<bool, UnreadReason> {
    match std::str::from_utf8(candidate) {
        Ok(s) => Ok(matcher.is_match(std::path::Path::new(s))),
        Err(_) => Err(UnreadReason::UnresolvablePath {
            path: full_path.to_vec(),
        }),
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn check_filter_on_root(
    root_canon: &[u8],
    folded_root: &[u8],
    written_root: Option<&[u8]>,
    probe_spellings: &[(Vec<u8>, Vec<u8>)],
    filter: &SearchFilter,
    recursive: bool,
    filter_part: &PartId,
    protected: &ProtectedSet,
    shared: &SharedSensitive,
    resolver: &dyn PathResolver,
    caps: &mut FsCaps,
    budget: &mut ComputeBudget,
    outcomes: &mut Vec<PartResult>,
    multiply_linked_file: &mut bool,
    aliases: &mut RootAliases,
    targets: &mut Vec<Target>,
) -> Result<(), Exhausted> {
    caps.during(FsWork::Walks, |caps| {
        check_filter_on_root_inner(
            root_canon,
            folded_root,
            written_root,
            probe_spellings,
            filter,
            recursive,
            filter_part,
            protected,
            shared,
            resolver,
            caps,
            budget,
            outcomes,
            multiply_linked_file,
            aliases,
            targets,
        )
    })
}

#[allow(clippy::too_many_arguments)]
fn check_filter_on_root_inner(
    root_canon: &[u8],
    folded_root: &[u8],
    written_root: Option<&[u8]>,
    probe_spellings: &[(Vec<u8>, Vec<u8>)],
    filter: &SearchFilter,
    recursive: bool,
    filter_part: &PartId,
    protected: &ProtectedSet,
    shared: &SharedSensitive,
    resolver: &dyn PathResolver,
    caps: &mut FsCaps,
    budget: &mut ComputeBudget,
    outcomes: &mut Vec<PartResult>,
    multiply_linked_file: &mut bool,
    aliases: &mut RootAliases,
    targets: &mut Vec<Target>,
) -> Result<(), Exhausted> {
    let compiled = match compile_filter(filter, budget)? {
        Ok(c) => c,
        Err(reason) => {
            push_charged(
                outcomes,
                PartResult {
                    part: filter_part.clone(),
                    outcome: PartOutcome::Unread(reason),
                },
                budget,
            )?;
            return Ok(());
        }
    };
    walk_selected(
        root_canon,
        written_root,
        &compiled,
        recursive,
        filter_part,
        protected,
        resolver,
        caps,
        budget,
        outcomes,
        multiply_linked_file,
        aliases,
        targets,
    )?;
    match_probes(
        folded_root,
        probe_spellings,
        filter,
        compiled,
        recursive,
        filter_part,
        protected,
        shared,
        budget,
        outcomes,
    )
}

/// Step 1 of [`check_filter_on_root`]: enumerates the selected entries within
/// the walk cap and resolves each one.
#[allow(clippy::too_many_arguments)]
fn walk_selected(
    root_canon: &[u8],
    written_root: Option<&[u8]>,
    compiled: &CompiledFilter,
    recursive: bool,
    filter_part: &PartId,
    protected: &ProtectedSet,
    resolver: &dyn PathResolver,
    caps: &mut FsCaps,
    budget: &mut ComputeBudget,
    outcomes: &mut Vec<PartResult>,
    multiply_linked_file: &mut bool,
    aliases: &mut RootAliases,
    targets: &mut Vec<Target>,
) -> Result<(), Exhausted> {
    let max_depth: usize = if recursive || compiled.has_globstar {
        limits::WALK_MAX_DEPTH as usize
    } else {
        compiled
            .max_nonrecursive_depth
            .min(limits::WALK_MAX_DEPTH as usize)
    };

    budget.charge_alloc(root_canon.len())?;
    let mut stack: Vec<(Vec<u8>, Vec<u8>, usize)> = vec![(root_canon.to_vec(), Vec::new(), 0)];
    let mut visited_symlink_dirs: HashSet<Vec<u8>> = HashSet::new();
    let mut entries_seen = 0usize;
    let mut emitted_depth_cap = false;
    let follow_dir_symlinks = compiled.dialect == FilterDialect::SearchGlob;

    while let Some((dir, rel_dir, depth)) = stack.pop() {
        if depth >= max_depth {
            if (recursive || compiled.has_globstar) && !emitted_depth_cap {
                emitted_depth_cap = true;
                push_charged(
                    outcomes,
                    PartResult {
                        part: filter_part.clone(),
                        outcome: PartOutcome::Unread(UnreadReason::WalkCapReached(
                            FsCap::WalkDepth,
                        )),
                    },
                    budget,
                )?;
            }
            continue;
        }
        let entries = match resolver.read_dir(&dir, caps, budget) {
            Ok(e) => e,
            Err(ResolveError::NotFound | ResolveError::Io(FsIoError::NotADirectory)) => continue,
            Err(ResolveError::Io(_)) => {
                push_charged(
                    outcomes,
                    PartResult {
                        part: filter_part.clone(),
                        outcome: PartOutcome::Unread(UnreadReason::UnresolvablePath { path: dir }),
                    },
                    budget,
                )?;
                continue;
            }
            Err(ResolveError::CapReached(c)) => {
                push_charged(
                    outcomes,
                    PartResult {
                        part: filter_part.clone(),
                        outcome: PartOutcome::Unread(UnreadReason::from(c)),
                    },
                    budget,
                )?;
                break;
            }
            Err(ResolveError::Exhausted(e)) => return Err(e),
        };

        let mut capped = false;
        for entry in entries {
            if entry.name == b"." || entry.name == b".." {
                continue;
            }
            entries_seen += 1;
            if entries_seen > limits::WALK_MAX_ENTRIES {
                push_charged(
                    outcomes,
                    PartResult {
                        part: filter_part.clone(),
                        outcome: PartOutcome::Unread(UnreadReason::WalkCapReached(
                            FsCap::EntriesRead,
                        )),
                    },
                    budget,
                )?;
                capped = true;
                break;
            }
            budget.charge_alloc(dir.len() + rel_dir.len() + entry.name.len() * 2 + 2)?;
            let entry_full = join_bytes(&dir, &entry.name);
            let entry_rel = if rel_dir.is_empty() {
                entry.name.clone()
            } else {
                let mut v = Vec::with_capacity(rel_dir.len() + 1 + entry.name.len());
                v.extend_from_slice(&rel_dir);
                v.push(b'/');
                v.extend_from_slice(&entry.name);
                v
            };

            match compiled.matches_entry(
                &entry.name,
                &entry_rel,
                &entry_full,
                recursive || compiled.has_globstar,
                budget,
            )? {
                Ok(true) => {
                    let resolved = resolve_literal_impl(
                        &entry_full,
                        &protected.cwd,
                        &protected.home,
                        TargetOrigin::Traversed {
                            source: filter_part.clone(),
                        },
                        AccessMode::Read,
                        resolver,
                        caps,
                        budget,
                    )?;
                    if let TargetResolution::Resolved {
                        multiply_linked: true,
                        ..
                    } = &resolved.resolution
                    {
                        *multiply_linked_file = true;
                    }
                    // Named on the written root when it differs (D-147); every
                    // record kept, a Store hit beside a gap's Unread (review 5,
                    // finding 6).
                    let mut resolved = resolved;
                    if let Some(w) = written_root {
                        let copied = w.len() + 1 + entry_rel.len();
                        budget.charge(copied as u64)?;
                        budget.charge_alloc(copied)?;
                        resolved.written = Some(join_bytes(w, &entry_rel));
                    }
                    push_target_records(
                        &resolved, protected, resolver, caps, budget, aliases, outcomes, false,
                    )?;
                    // the selected entry is a target rules read (integrated
                    // review 1, finding 1)
                    charge_target_copy(&resolved, budget)?;
                    push_charged(targets, resolved, budget)?;
                }
                Ok(false) => {}
                Err(unread) => {
                    push_charged(
                        outcomes,
                        PartResult {
                            part: filter_part.clone(),
                            outcome: PartOutcome::Unread(unread),
                        },
                        budget,
                    )?;
                }
            }

            let is_traversable_dir = match entry.file_type {
                FileType::Dir => true,
                FileType::Symlink if follow_dir_symlinks => {
                    match resolver.stat(&entry_full, caps, budget) {
                        Ok(md) if md.file_type == FileType::Dir => {
                            match resolver.canonicalize(&entry_full, caps, budget) {
                                Ok(canon) => visited_symlink_dirs.insert(canon),
                                Err(ResolveError::Exhausted(e)) => return Err(e),
                                Err(ResolveError::CapReached(c)) => {
                                    push_charged(
                                        outcomes,
                                        PartResult {
                                            part: filter_part.clone(),
                                            outcome: PartOutcome::Unread(UnreadReason::from(c)),
                                        },
                                        budget,
                                    )?;
                                    capped = true;
                                    false
                                }
                                Err(ResolveError::NotFound) => false,
                                Err(_) => {
                                    budget.charge_alloc(entry_full.len())?;
                                    push_charged(
                                        outcomes,
                                        PartResult {
                                            part: filter_part.clone(),
                                            outcome: PartOutcome::Unread(
                                                UnreadReason::UnresolvablePath {
                                                    path: entry_full.clone(),
                                                },
                                            ),
                                        },
                                        budget,
                                    )?;
                                    false
                                }
                            }
                        }
                        Ok(_) | Err(ResolveError::NotFound) => false,
                        Err(ResolveError::Io(_)) => {
                            budget.charge_alloc(entry_full.len())?;
                            push_charged(
                                outcomes,
                                PartResult {
                                    part: filter_part.clone(),
                                    outcome: PartOutcome::Unread(UnreadReason::UnresolvablePath {
                                        path: entry_full.clone(),
                                    }),
                                },
                                budget,
                            )?;
                            false
                        }
                        Err(ResolveError::CapReached(c)) => {
                            push_charged(
                                outcomes,
                                PartResult {
                                    part: filter_part.clone(),
                                    outcome: PartOutcome::Unread(UnreadReason::from(c)),
                                },
                                budget,
                            )?;
                            capped = true;
                            false
                        }
                        Err(ResolveError::Exhausted(e)) => return Err(e),
                    }
                }
                FileType::Symlink | FileType::File | FileType::Other => false,
            };
            if capped {
                break;
            }
            if is_traversable_dir && depth + 1 < max_depth {
                push_charged(&mut stack, (entry_full, entry_rel, depth + 1), budget)?;
            } else if is_traversable_dir
                && (recursive || compiled.has_globstar)
                && !emitted_depth_cap
            {
                emitted_depth_cap = true;
                push_charged(
                    outcomes,
                    PartResult {
                        part: filter_part.clone(),
                        outcome: PartOutcome::Unread(UnreadReason::WalkCapReached(
                            FsCap::WalkDepth,
                        )),
                    },
                    budget,
                )?;
            }
        }
        if capped {
            break;
        }
    }

    Ok(())
}

/// The matcher of `filter` for the probe names, which are stored lowercase:
/// `compiled` when it ignores the case, else its folded pattern when that
/// differs.
fn probe_matcher(
    filter: &SearchFilter,
    compiled: CompiledFilter,
    folds: FoldRules,
    budget: &mut ComputeBudget,
) -> Result<CompiledFilter, Exhausted> {
    if compiled.case_insensitive {
        return Ok(compiled);
    }
    let raw_folded = fold_listed_component(filter.pattern.literal_bytes(), folds, budget)?;
    if raw_folded != filter.pattern.literal_bytes()
        && let Ok(folded_str) = std::str::from_utf8(&raw_folded)
    {
        let folded_filter = SearchFilter {
            dialect: filter.dialect,
            pattern: crate::policy::model::Word::derived(folded_str.as_bytes().to_vec()),
            case_insensitive: true,
            argv_index: filter.argv_index,
        };
        if let Ok(c) = compile_filter(&folded_filter, budget)? {
            return Ok(c);
        }
    }
    Ok(compiled)
}

/// The first of the hard-deny `probes` under `probe_root` that `matcher`
/// selects (best-effort probe matching per §2 & brief).
fn match_hard_deny_probes(
    matcher: &CompiledFilter,
    probe_root: &[u8],
    probes: &[(Vec<u8>, &'static str)],
    recursive: bool,
    filter_part: &PartId,
    budget: &mut ComputeBudget,
    outcomes: &mut Vec<PartResult>,
) -> Result<(), Exhausted> {
    for (probe_bytes, hard_id) in probes {
        let Some(rel_bytes) = under_bytes(probe_bytes, probe_root) else {
            continue;
        };
        let Ok(rel_str) = std::str::from_utf8(rel_bytes) else {
            continue;
        };
        let name = rel_str.rsplit('/').next().unwrap_or(rel_str);
        if matcher.matches_probe(rel_str, name, recursive, budget)? {
            budget.charge(probe_bytes.len() as u64 + 1)?;
            budget.charge_alloc(probe_bytes.len().saturating_mul(3))?;
            return push_charged(
                outcomes,
                PartResult {
                    part: filter_part.clone(),
                    outcome: PartOutcome::HardDenyHit(Hit {
                        hard_deny_id: Some(hard_id),
                        source: HitSource::BestEffort,
                        matched: HitMatch::ProbeName {
                            probe: String::from_utf8_lossy(probe_bytes).into_owned(),
                        },
                        part: filter_part.clone(),
                    }),
                },
                budget,
            );
        }
    }
    Ok(())
}

/// Step 2 of [`check_filter_on_root`]: matches the filter against `dev`'s
/// probe names.
#[allow(clippy::too_many_arguments)]
fn match_probes(
    folded_root: &[u8],
    probe_spellings: &[(Vec<u8>, Vec<u8>)],
    filter: &SearchFilter,
    compiled: CompiledFilter,
    recursive: bool,
    filter_part: &PartId,
    protected: &ProtectedSet,
    shared: &SharedSensitive,
    budget: &mut ComputeBudget,
    outcomes: &mut Vec<PartResult>,
) -> Result<(), Exhausted> {
    let probe_matcher = probe_matcher(filter, compiled, protected.folds, budget)?;

    // Probes are matched relative to every spelling of the root: canonical,
    // written (D-147) and protected-root alias (D-154; review 7, finding 2).
    budget.charge_alloc((1 + probe_spellings.len()) * std::mem::size_of::<&[u8]>())?;
    let probe_roots: Vec<&[u8]> = std::iter::once(folded_root)
        .chain(probe_spellings.iter().map(|(_, f)| f.as_slice()))
        .collect();
    for probe_root in probe_roots {
        // 2a. Hard-deny probes.
        let probes = shared.hard_deny_probes(budget)?;
        match_hard_deny_probes(
            &probe_matcher,
            probe_root,
            &probes,
            recursive,
            filter_part,
            budget,
            outcomes,
        )?;

        // 2b. Store probes (CR-12 + CR-17; independent part per §5).
        let mut store_probe_hit = false;
        for (probe_bytes, _family) in shared.store_probes(budget)? {
            let Some(rel_bytes) = under_bytes(&probe_bytes, probe_root) else {
                continue;
            };
            let Ok(rel_str) = std::str::from_utf8(rel_bytes) else {
                continue;
            };
            let name = rel_str.rsplit('/').next().unwrap_or(rel_str);
            if probe_matcher.matches_probe(rel_str, name, recursive, budget)? {
                budget.charge(probe_bytes.len() as u64 + 1)?;
                budget.charge_alloc(probe_bytes.len().saturating_mul(3))?;
                push_charged(
                    outcomes,
                    PartResult {
                        part: filter_part.clone(),
                        outcome: PartOutcome::StoreHit(Hit {
                            hard_deny_id: None,
                            source: HitSource::Model,
                            matched: HitMatch::ProbeName {
                                probe: String::from_utf8_lossy(&probe_bytes).into_owned(),
                            },
                            part: filter_part.clone(),
                        }),
                    },
                    budget,
                )?;
                store_probe_hit = true;
                break;
            }
        }

        // Also match `dev`'s ASK_TREES directory-prefix rule (`deny.rs:697-728`):
        // e.g. `Search(paths=["~"], glob=".zsh_sessions/*.foo")` targets an
        // ASK_TREE directory by prefix even when the filename suffix isn't one of
        // the fixed probe extensions.
        let pat_folded = if store_probe_hit {
            Vec::new()
        } else {
            fold_listed_component(filter.pattern.literal_bytes(), protected.folds, budget)?
        };
        if !store_probe_hit && let Ok(pat_folded_bytes) = std::str::from_utf8(&pat_folded) {
            let pat_trimmed = pat_folded_bytes
                .trim_start_matches("./")
                .trim_start_matches('/')
                .trim_end_matches('/');
            'ask_tree: for &(t, family) in ASK_TREES {
                let t_abs = join_folded(shared.home_folded(), t.as_bytes());
                let Some(tree_rel_bytes) = under_bytes(&t_abs, probe_root) else {
                    continue;
                };
                if tree_rel_bytes.is_empty() {
                    continue;
                }
                let Ok(tree_rel) = std::str::from_utf8(tree_rel_bytes) else {
                    continue;
                };
                for idx in ask_tree_prefix_ends(pat_trimmed, tree_rel, budget)? {
                    let dir_pat = &pat_trimmed[..idx];
                    if let Ok(m) = build_glob_matcher(dir_pat, true, budget)? {
                        budget.charge(tree_rel.len().max(1) as u64)?;
                        if m.is_match(tree_rel) {
                            push_charged(
                                outcomes,
                                PartResult {
                                    part: filter_part.clone(),
                                    outcome: PartOutcome::StoreHit(Hit {
                                        hard_deny_id: None,
                                        source: HitSource::Model,
                                        matched: HitMatch::StoreFamily { family },
                                        part: filter_part.clone(),
                                    }),
                                },
                                budget,
                            )?;
                            break 'ask_tree;
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

/// The end offsets of the directory prefixes of `pat` (split at `/` outside
/// braces) that `dev`'s `ASK_TREES` prefix rule tries against `tree_rel`,
/// found in one linear pass so the matchers built stay bounded (§8).
///
/// With a literal separator and components that are never empty, every
/// non-empty segment that holds no `**` matches at least one component, so a
/// prefix with more such segments than `tree_rel` has components cannot match,
/// and neither can any longer prefix: the scan stops there. A prefix ending in
/// an empty segment, or in a `**` segment right after another one, is
/// equivalent to or stricter than the prefix before it and is skipped. At most
/// `2 * components + 2` prefixes are returned.
fn ask_tree_prefix_ends(
    pat: &str,
    tree_rel: &str,
    budget: &mut ComputeBudget,
) -> Result<Vec<usize>, Exhausted> {
    let tree_comps = tree_rel.split('/').filter(|c| !c.is_empty()).count();
    budget.charge((pat.len() + tree_rel.len()).max(1) as u64)?;
    budget.charge_alloc((2 * tree_comps + 2) * std::mem::size_of::<usize>())?;
    let bytes = pat.as_bytes();
    let mut out = Vec::with_capacity(2 * tree_comps + 2);
    let mut depth = 0usize;
    let mut escaped = false;
    let mut seg_start = 0usize;
    let mut counted = 0usize;
    let mut prev_globstar = false;
    for (idx, &b) in bytes.iter().enumerate() {
        if escaped {
            escaped = false;
            continue;
        }
        match b {
            b'\\' => escaped = true,
            b'{' => depth += 1,
            b'}' => depth = depth.saturating_sub(1),
            b'/' if depth == 0 => {
                let seg = &bytes[seg_start..idx];
                seg_start = idx + 1;
                let globstar = seg.windows(2).any(|w| w == b"**");
                let skip = seg.is_empty() || (globstar && prev_globstar);
                prev_globstar = globstar;
                if !globstar && !seg.is_empty() {
                    counted += 1;
                    if counted > tree_comps {
                        break;
                    }
                }
                if idx > 0 && !skip && out.len() < out.capacity() {
                    out.push(idx);
                }
            }
            _ => {}
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Followed-link walk (§5, §10 row 15, §11 item 15, M1-32 `rg -L` verdict)
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn walk_followed_links(
    root_canon: &[u8],
    part: &PartId,
    has_filter: bool,
    protected: &ProtectedSet,
    shared: &SharedSensitive,
    resolver: &dyn PathResolver,
    caps: &mut FsCaps,
    budget: &mut ComputeBudget,
    outcomes: &mut Vec<PartResult>,
    multiply_linked_file: &mut bool,
    aliases: &mut RootAliases,
    targets: &mut Vec<Target>,
) -> Result<(), Exhausted> {
    caps.during(FsWork::Walks, |caps| {
        walk_followed_links_inner(
            root_canon,
            part,
            has_filter,
            protected,
            shared,
            resolver,
            caps,
            budget,
            outcomes,
            multiply_linked_file,
            aliases,
            targets,
        )
    })
}

#[allow(clippy::too_many_arguments)]
fn walk_followed_links_inner(
    root_canon: &[u8],
    part: &PartId,
    has_filter: bool,
    protected: &ProtectedSet,
    shared: &SharedSensitive,
    resolver: &dyn PathResolver,
    caps: &mut FsCaps,
    budget: &mut ComputeBudget,
    outcomes: &mut Vec<PartResult>,
    multiply_linked_file: &mut bool,
    aliases: &mut RootAliases,
    targets: &mut Vec<Target>,
) -> Result<(), Exhausted> {
    budget.charge_alloc(root_canon.len().saturating_mul(2))?;
    let mut visited_paths: HashSet<Vec<u8>> = HashSet::new();
    let mut visited_ids: HashSet<FileIdentity> = HashSet::new();
    visited_paths.insert(root_canon.to_vec());
    match resolver.stat(root_canon, caps, budget) {
        Ok(md) => {
            if let Some(id) = md.identity {
                visited_ids.insert(id);
            }
        }
        Err(ResolveError::NotFound) => {}
        Err(ResolveError::Io(_)) => {
            budget.charge_alloc(root_canon.len())?;
            push_charged(
                outcomes,
                PartResult {
                    part: part.clone(),
                    outcome: PartOutcome::Unread(UnreadReason::UnresolvablePath {
                        path: root_canon.to_vec(),
                    }),
                },
                budget,
            )?;
            return Ok(());
        }
        Err(ResolveError::CapReached(c)) => {
            push_charged(
                outcomes,
                PartResult {
                    part: part.clone(),
                    outcome: PartOutcome::Unread(UnreadReason::from(c)),
                },
                budget,
            )?;
            return Ok(());
        }
        Err(ResolveError::Exhausted(e)) => return Err(e),
    }

    let mut stack: Vec<(Vec<u8>, u8)> = vec![(root_canon.to_vec(), 0)];
    let mut seen = 0usize;
    let mut emitted_depth_cap = false;

    while let Some((dir, depth)) = stack.pop() {
        let entries = match resolver.read_dir(&dir, caps, budget) {
            Ok(e) => e,
            Err(ResolveError::NotFound | ResolveError::Io(FsIoError::NotADirectory)) => continue,
            Err(ResolveError::Io(_)) => {
                push_charged(
                    outcomes,
                    PartResult {
                        part: part.clone(),
                        outcome: PartOutcome::Unread(UnreadReason::UnresolvablePath { path: dir }),
                    },
                    budget,
                )?;
                continue;
            }
            Err(ResolveError::CapReached(c)) => {
                push_charged(
                    outcomes,
                    PartResult {
                        part: part.clone(),
                        outcome: PartOutcome::Unread(UnreadReason::from(c)),
                    },
                    budget,
                )?;
                return Ok(());
            }
            Err(ResolveError::Exhausted(e)) => return Err(e),
        };

        for entry in entries {
            if entry.name == b"." || entry.name == b".." {
                continue;
            }
            seen += 1;
            if seen > limits::WALK_MAX_ENTRIES {
                push_charged(
                    outcomes,
                    PartResult {
                        part: part.clone(),
                        outcome: PartOutcome::Unread(UnreadReason::WalkCapReached(
                            FsCap::EntriesRead,
                        )),
                    },
                    budget,
                )?;
                return Ok(());
            }
            budget.charge_alloc(dir.len() + entry.name.len() + 1)?;
            let child = join_bytes(&dir, &entry.name);
            match entry.file_type {
                FileType::Symlink => {
                    let target = resolve_literal_impl(
                        &child,
                        &protected.cwd,
                        &protected.home,
                        TargetOrigin::Traversed {
                            source: part.clone(),
                        },
                        AccessMode::Read,
                        resolver,
                        caps,
                        budget,
                    )?;
                    if let TargetResolution::Resolved {
                        multiply_linked: true,
                        ..
                    } = &target.resolution
                    {
                        *multiply_linked_file = true;
                    }
                    // The link's records: its target's check (written and canonical
                    // names, identities, gaps), `dev`'s alias rule, and `dev`'s
                    // `links_below` rule (review 5, finding 2). Every record is
                    // emitted even when a later step exhausts the budget (§1, §8;
                    // review 6, finding 1).
                    let mut records: Vec<PartResult> = Vec::new();
                    let collected = followed_link_records(
                        &target,
                        part,
                        protected,
                        resolver,
                        caps,
                        budget,
                        aliases,
                        &mut records,
                    );
                    emit_followed_link_records(
                        records, &child, part, has_filter, budget, outcomes,
                    )?;
                    collected?;
                    // the followed link's target is a target rules read
                    // (integrated review 1, finding 1)
                    charge_target_copy(&target, budget)?;
                    push_charged(targets, target.clone(), budget)?;

                    if let TargetResolution::Resolved {
                        canonical,
                        dangling_symlink: false,
                        ..
                    } = target.resolution
                    {
                        // Also check S8 on a followed link into a folder holding credentials
                        // (e.g. `proj/link_aws -> ~/.aws` with `~/.aws/credentials` present).
                        // Named on the canonical path and on its protected-root
                        // alias (`alias_fix`, D-154), on the real folder.
                        let folded = fold_path_listed(&canonical, protected.folds, budget)?;
                        let alias_folds = other_spellings(
                            None, &canonical, &folded, protected, resolver, caps, budget, aliases,
                        )?;
                        let mut link_s8_outcomes = Vec::new();
                        let mut s8 = false;
                        let whole = caps.protected_whole();
                        for f in std::iter::once(&folded).chain(alias_folds.iter().map(|(_, f)| f))
                        {
                            match check_s8_protected_root(
                                &canonical,
                                f,
                                part,
                                protected,
                                shared,
                                resolver,
                                caps,
                                budget,
                                &mut link_s8_outcomes,
                                whole,
                            ) {
                                Ok(hit) => s8 |= hit,
                                // The records established before the exhaustion are
                                // kept (§1, §8; review 6, finding 1's class).
                                Err(e) => {
                                    emit_followed_link_records(
                                        link_s8_outcomes,
                                        &canonical,
                                        part,
                                        has_filter,
                                        budget,
                                        outcomes,
                                    )?;
                                    return Err(e);
                                }
                            }
                            if s8 {
                                break;
                            }
                        }
                        if s8 {
                            if has_filter {
                                budget.charge(canonical.len() as u64 + 1)?;
                                budget.charge_alloc(canonical.len())?;
                                push_charged(
                                    outcomes,
                                    PartResult {
                                        part: part.clone(),
                                        outcome: PartOutcome::Unread(
                                            UnreadReason::FollowedLinkUnderFilter {
                                                path: canonical.clone(),
                                            },
                                        ),
                                    },
                                    budget,
                                )?;
                            } else {
                                extend_charged(outcomes, link_s8_outcomes, budget)?;
                            }
                        } else {
                            // Preserve any I/O or walk-cap Unreads observed while checking the linked root.
                            extend_charged(outcomes, link_s8_outcomes, budget)?;
                            if let Some(family) = root_contains_store_or_exempt_sensitive(
                                &folded, shared,
                            )
                            .or_else(|| {
                                alias_folds.iter().find_map(|(_, f)| {
                                    root_contains_store_or_exempt_sensitive(f, shared)
                                })
                            }) {
                                if has_filter {
                                    budget.charge(canonical.len() as u64 + 1)?;
                                    budget.charge_alloc(canonical.len())?;
                                    push_charged(
                                        outcomes,
                                        PartResult {
                                            part: part.clone(),
                                            outcome: PartOutcome::Unread(
                                                UnreadReason::FollowedLinkUnderFilter {
                                                    path: canonical.clone(),
                                                },
                                            ),
                                        },
                                        budget,
                                    )?;
                                } else {
                                    push_charged(
                                        outcomes,
                                        PartResult {
                                            part: part.clone(),
                                            outcome: PartOutcome::StoreHit(Hit {
                                                hard_deny_id: None,
                                                source: HitSource::Model,
                                                matched: HitMatch::StoreFamily { family },
                                                part: part.clone(),
                                            }),
                                        },
                                        budget,
                                    )?;
                                }
                            }
                        }

                        // If the symlink points to a directory, walk inside it (cycle-guarded).
                        match resolver.stat(&canonical, caps, budget) {
                            Ok(md) if md.file_type == FileType::Dir => {
                                budget.charge(canonical.len() as u64 + 1)?;
                                budget.charge_alloc(
                                    canonical.len() + 2 * std::mem::size_of::<Vec<u8>>(),
                                )?;
                                let fresh_path = visited_paths.insert(canonical.clone());
                                let fresh_id = md.identity.is_none_or(|id| visited_ids.insert(id));
                                if fresh_path && fresh_id {
                                    if depth + 1 >= limits::WALK_MAX_DEPTH {
                                        if !emitted_depth_cap {
                                            emitted_depth_cap = true;
                                            push_charged(
                                                outcomes,
                                                PartResult {
                                                    part: part.clone(),
                                                    outcome: PartOutcome::Unread(
                                                        UnreadReason::WalkCapReached(
                                                            FsCap::WalkDepth,
                                                        ),
                                                    ),
                                                },
                                                budget,
                                            )?;
                                        }
                                    } else {
                                        push_charged(&mut stack, (canonical, depth + 1), budget)?;
                                    }
                                }
                            }
                            Ok(_) | Err(ResolveError::NotFound) => {}
                            Err(ResolveError::Io(_)) => {
                                push_charged(
                                    outcomes,
                                    PartResult {
                                        part: part.clone(),
                                        outcome: PartOutcome::Unread(
                                            UnreadReason::UnresolvablePath { path: canonical },
                                        ),
                                    },
                                    budget,
                                )?;
                            }
                            Err(ResolveError::CapReached(c)) => {
                                push_charged(
                                    outcomes,
                                    PartResult {
                                        part: part.clone(),
                                        outcome: PartOutcome::Unread(UnreadReason::from(c)),
                                    },
                                    budget,
                                )?;
                                return Ok(());
                            }
                            Err(ResolveError::Exhausted(e)) => return Err(e),
                        }
                    }
                }
                FileType::Dir => {
                    if depth + 1 >= limits::WALK_MAX_DEPTH {
                        if !emitted_depth_cap {
                            emitted_depth_cap = true;
                            push_charged(
                                outcomes,
                                PartResult {
                                    part: part.clone(),
                                    outcome: PartOutcome::Unread(UnreadReason::WalkCapReached(
                                        FsCap::WalkDepth,
                                    )),
                                },
                                budget,
                            )?;
                        }
                    } else {
                        budget.charge(child.len() as u64 + 1)?;
                        budget.charge_alloc(child.len() + 2 * std::mem::size_of::<Vec<u8>>())?;
                        if visited_paths.insert(child.clone()) {
                            push_charged(&mut stack, (child, depth + 1), budget)?;
                        }
                    }
                }
                FileType::File | FileType::Other => {}
            }
        }
    }

    Ok(())
}

/// The records of a followed link's target: [`push_target_records`] (written and
/// canonical names, identities, gaps, and `dev`'s alias rule)
/// and `dev`'s `links_below` rule: a link whose real path is in, is, or holds
/// a canonical protected root reaches it. Each record is appended to `out` as
/// soon as it is established.
#[allow(clippy::too_many_arguments)]
fn followed_link_records(
    target: &Target,
    part: &PartId,
    protected: &ProtectedSet,
    resolver: &dyn PathResolver,
    caps: &mut FsCaps,
    budget: &mut ComputeBudget,
    aliases: &mut RootAliases,
    out: &mut Vec<PartResult>,
) -> Result<(), Exhausted> {
    push_target_records(
        target, protected, resolver, caps, budget, aliases, out, false,
    )?;
    if let TargetResolution::Resolved { canonical, .. } = &target.resolution {
        // When the type cannot be read, "not a folder" is the stricter
        // answer: the root's own path then counts as reached.
        let is_dir = match resolver.stat(canonical, caps, budget) {
            Ok(md) => md.file_type == FileType::Dir,
            Err(ResolveError::Exhausted(e)) => return Err(e),
            Err(_) => false,
        };
        let roots = aliases.roots(protected, resolver, caps, budget)?;
        if let Some(root) = RootAliases::reached(roots, canonical, is_dir, budget)? {
            let hit = root.hit(part, budget)?;
            push_charged(out, hit, budget)?;
        }
    }
    Ok(())
}

/// Emits a followed link's records into `outcomes`: under a filter a hit is
/// an over-approximation and becomes one `FollowedLinkUnderFilter` Unread;
/// every Unread is kept. Records are pushed before their storage charge is
/// propagated, so none is lost to exhaustion.
fn emit_followed_link_records(
    records: Vec<PartResult>,
    child: &[u8],
    part: &PartId,
    has_filter: bool,
    budget: &mut ComputeBudget,
    outcomes: &mut Vec<PartResult>,
) -> Result<(), Exhausted> {
    let mut under_filter_recorded = false;
    let mut first_err = None;
    for r in records {
        let outcome = match r.outcome {
            PartOutcome::HardDenyHit(_) | PartOutcome::StoreHit(_) if has_filter => {
                if under_filter_recorded {
                    continue;
                }
                under_filter_recorded = true;
                if let Err(e) = budget.charge_alloc(child.len()) {
                    first_err.get_or_insert(e);
                }
                PartOutcome::Unread(UnreadReason::FollowedLinkUnderFilter {
                    path: child.to_vec(),
                })
            }
            o @ (PartOutcome::HardDenyHit(_)
            | PartOutcome::StoreHit(_)
            | PartOutcome::Unread(_)) => o,
            PartOutcome::Clear | PartOutcome::Exhausted(_) | PartOutcome::TooLarge(_) => continue,
        };
        if let Err(e) = push_charged(
            outcomes,
            PartResult {
                part: part.clone(),
                outcome,
            },
            budget,
        ) {
            first_err.get_or_insert(e);
        }
    }
    match first_err {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

// ---------------------------------------------------------------------------
// Bounded hard-link walk (§2, §5, §8, §11 item 7)
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn walk_hard_links(
    root_canon: &[u8],
    part: &PartId,
    has_filter: bool,
    exempt_root: bool,
    access: AccessMode,
    protected: &ProtectedSet,
    resolver: &dyn PathResolver,
    caps: &mut FsCaps,
    budget: &mut ComputeBudget,
    outcomes: &mut Vec<PartResult>,
    multiply_linked_file: &mut bool,
) -> Result<(), Exhausted> {
    caps.during(FsWork::Walks, |caps| {
        walk_hard_links_inner(
            root_canon,
            part,
            has_filter,
            exempt_root,
            access,
            protected,
            resolver,
            caps,
            budget,
            outcomes,
            multiply_linked_file,
        )
    })
}

#[allow(clippy::too_many_arguments)]
fn walk_hard_links_inner(
    root_canon: &[u8],
    part: &PartId,
    has_filter: bool,
    exempt_root: bool,
    access: AccessMode,
    protected: &ProtectedSet,
    resolver: &dyn PathResolver,
    caps: &mut FsCaps,
    budget: &mut ComputeBudget,
    outcomes: &mut Vec<PartResult>,
    multiply_linked_file: &mut bool,
) -> Result<(), Exhausted> {
    budget.charge_alloc(root_canon.len())?;
    let mut stack: Vec<(Vec<u8>, u8)> = vec![(root_canon.to_vec(), 0)];
    let mut seen = 0usize;

    while let Some((dir, depth)) = stack.pop() {
        let entries = match resolver.read_dir(&dir, caps, budget) {
            Ok(e) => e,
            Err(ResolveError::Exhausted(e)) => return Err(e),
            // Global `FsCaps` failures are Unread (§8); only the local hard-link
            // cutoff (`HARD_LINK_WALK_ENTRIES` / `HARD_LINK_WALK_DEPTH`) counts as clear.
            Err(ResolveError::CapReached(c)) => {
                push_charged(
                    outcomes,
                    PartResult {
                        part: part.clone(),
                        outcome: PartOutcome::Unread(UnreadReason::from(c)),
                    },
                    budget,
                )?;
                return Ok(());
            }
            Err(ResolveError::NotFound | ResolveError::Io(FsIoError::NotADirectory)) => continue,
            // An unreadable folder is not the local cutoff: the walk did not
            // cover it, so it is Unread (§2, §8).
            Err(ResolveError::Io(_)) => {
                push_charged(
                    outcomes,
                    PartResult {
                        part: part.clone(),
                        outcome: PartOutcome::Unread(UnreadReason::UnresolvablePath { path: dir }),
                    },
                    budget,
                )?;
                continue;
            }
        };

        for entry in entries {
            if entry.name == b"." || entry.name == b".." {
                continue;
            }
            seen += 1;
            if seen > limits::HARD_LINK_WALK_ENTRIES {
                return Ok(());
            }
            match entry.file_type {
                FileType::Dir => {
                    let skip = std::str::from_utf8(&entry.name)
                        .is_ok_and(|n| limits::HARD_LINK_WALK_SKIP_DIRS.contains(&n));
                    if !skip && depth + 1 < limits::HARD_LINK_WALK_DEPTH {
                        budget.charge_alloc(dir.len() + 1 + entry.name.len())?;
                        push_charged(
                            &mut stack,
                            (join_bytes(&dir, &entry.name), depth + 1),
                            budget,
                        )?;
                    }
                }
                FileType::File => {
                    budget.charge_alloc(dir.len() + 1 + entry.name.len())?;
                    let child = join_bytes(&dir, &entry.name);
                    match resolver.lstat(&child, caps, budget) {
                        Ok(md) if md.file_type == FileType::File => {
                            if md.nlink > 1 {
                                *multiply_linked_file = true;
                                // Only multiply-linked aliases under non-exempt,
                                // unfiltered roots produce identity hits here;
                                // singly-linked descendants and S8-exempt roots
                                // (`~`, ancestors of `~`, `~/.config`) keep
                                // their S8 exemptions (§5, §10 row 16, §11 item 12).
                                if !has_filter
                                    && !exempt_root
                                    && let Some(id) = md.identity
                                {
                                    let writes = access != AccessMode::Read;
                                    budget.charge(
                                        (protected.hard_deny_identities.len()
                                            + protected.write_only_hard_deny_identities.len()
                                            + protected.store_identities.len()
                                            + 1) as u64,
                                    )?;
                                    if let Some((_, hard_id)) = protected
                                        .hard_deny_identities
                                        .iter()
                                        .chain(
                                            protected
                                                .write_only_hard_deny_identities
                                                .iter()
                                                .filter(|_| writes),
                                        )
                                        .find(|(pid, _)| *pid == id)
                                    {
                                        push_charged(
                                            outcomes,
                                            PartResult {
                                                part: part.clone(),
                                                outcome: PartOutcome::HardDenyHit(Hit {
                                                    hard_deny_id: Some(hard_id),
                                                    source: HitSource::Model,
                                                    matched: HitMatch::ProtectedPath {
                                                        path: child,
                                                    },
                                                    part: part.clone(),
                                                }),
                                            },
                                            budget,
                                        )?;
                                    } else if let Some((_, family)) = protected
                                        .store_identities
                                        .iter()
                                        .find(|(pid, _)| *pid == id)
                                    {
                                        push_charged(
                                            outcomes,
                                            PartResult {
                                                part: part.clone(),
                                                outcome: PartOutcome::StoreHit(Hit {
                                                    hard_deny_id: None,
                                                    source: HitSource::Model,
                                                    matched: HitMatch::StoreFamily { family },
                                                    part: part.clone(),
                                                }),
                                            },
                                            budget,
                                        )?;
                                    }
                                }
                            }
                        }
                        Ok(_) => {}
                        Err(ResolveError::Exhausted(e)) => return Err(e),
                        Err(ResolveError::CapReached(c)) => {
                            push_charged(
                                outcomes,
                                PartResult {
                                    part: part.clone(),
                                    outcome: PartOutcome::Unread(UnreadReason::from(c)),
                                },
                                budget,
                            )?;
                            return Ok(());
                        }
                        Err(
                            ResolveError::NotFound | ResolveError::Io(FsIoError::NotADirectory),
                        ) => {}
                        Err(ResolveError::Io(_)) => {
                            push_charged(
                                outcomes,
                                PartResult {
                                    part: part.clone(),
                                    outcome: PartOutcome::Unread(UnreadReason::UnresolvablePath {
                                        path: child,
                                    }),
                                },
                                budget,
                            )?;
                        }
                    }
                }
                FileType::Symlink | FileType::Other => {}
            }
        }
    }

    Ok(())
}
