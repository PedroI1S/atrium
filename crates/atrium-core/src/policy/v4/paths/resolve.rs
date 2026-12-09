//! Literal path resolution (contract §3, §5, §8; M1-32 obligations).
//!
//! Resolves paths component-by-component in filesystem order so:
//! - symlinks are followed before `..` (even on dangling tails);
//! - process-dependent paths (`/proc/self`, `/proc/thread-self`, `/proc/<pid>`,
//!   `/dev/fd/`, `/dev/stdin`, `/dev/stdout`, `/dev/stderr`) are caught before
//!   the OS canonicalizer can hide them behind the gate's own process;
//! - `(dev, ino)` identities of the resolved path and all of its existing
//!   ancestors are collected accurately (popped on `..`);
//! - the deepest existing ancestor is canonicalized for volume spelling;
//! - dangling symlinks are tracked and count under their resolved target name
//!   (while also retaining the symlink's own identity when dangling);
//! - unreadable directories, symlink loops / `MAX_HOPS`, and non-absence I/O
//!   errors produce `Unread(UnresolvablePath)`.

use std::collections::VecDeque;

use crate::policy::limits;
use crate::policy::model::{
    AccessMode, ComputeBudget, Exhausted, FileIdentity, FileType, FsCaps, FsIoError, PathMetadata,
    ResolveError, Target, TargetOrigin, TargetResolution, UnreadReason, Word,
};
use crate::policy::v4::paths::PathResolver;
use crate::policy::v4::paths::sensitive::{lexical_spelling, push_charged, strip_firmlink};

/// Returns `true` iff `path` is a process-dependent path under §3 / §11 item 14:
/// `/proc/self`, `/proc/thread-self`, `/proc/<pid>`, `/dev/fd/`, `/dev/stdin`,
/// `/dev/stdout`, `/dev/stderr` (exact or prefix followed by `/`).
pub(crate) fn is_process_dependent_path(path: &[u8]) -> bool {
    let path = strip_firmlink(path);
    if !path.starts_with(b"/") {
        return false;
    }
    let mut comps = path.split(|&b| b == b'/').filter(|s| !s.is_empty());
    let Some(first) = comps.next() else {
        return false;
    };
    let Some(second) = comps.next() else {
        return false;
    };
    if first.eq_ignore_ascii_case(b"proc") {
        return second.eq_ignore_ascii_case(b"self")
            || second.eq_ignore_ascii_case(b"thread-self")
            || (!second.is_empty() && second.iter().all(u8::is_ascii_digit));
    }
    if first.eq_ignore_ascii_case(b"dev") {
        return second.eq_ignore_ascii_case(b"fd")
            || second.eq_ignore_ascii_case(b"stdin")
            || second.eq_ignore_ascii_case(b"stdout")
            || second.eq_ignore_ascii_case(b"stderr");
    }
    false
}

/// How many leading components [`is_process_dependent_path`] reads at most:
/// the firmlink prefix `/System/Volumes/Data` (three) and two more.
const PROCESS_PATH_DEPTH: usize = 5;

/// Returns `true` iff `path` is macOS `/.vol` or `/.vol/...` (which bypasses
/// path-based policy checks; `gate.rs` line 161).
fn is_volfs_path(path: &[u8]) -> bool {
    if !path.starts_with(b"/") {
        return false;
    }
    let mut comps = path.split(|&b| b == b'/').filter(|s| !s.is_empty());
    comps
        .next()
        .is_some_and(|first| first.eq_ignore_ascii_case(b".vol"))
}

/// Joins an absolute base directory with a relative byte suffix.
pub(crate) fn join_bytes(base: &[u8], rel: &[u8]) -> Vec<u8> {
    if rel.is_empty() {
        return if base.is_empty() {
            b"/".to_vec()
        } else {
            base.to_vec()
        };
    }
    let trimmed_base = strip_trailing_slashes(base);
    let trimmed_rel = rel.strip_prefix(b"/").unwrap_or(rel);
    if trimmed_base == b"/" {
        let mut out = Vec::with_capacity(1 + trimmed_rel.len());
        out.push(b'/');
        out.extend_from_slice(trimmed_rel);
        out
    } else {
        let mut out = Vec::with_capacity(trimmed_base.len() + 1 + trimmed_rel.len());
        out.extend_from_slice(trimmed_base);
        out.push(b'/');
        out.extend_from_slice(trimmed_rel);
        out
    }
}

fn strip_trailing_slashes(path: &[u8]) -> &[u8] {
    let mut end = path.len();
    while end > 1 && path[end - 1] == b'/' {
        end -= 1;
    }
    &path[..end]
}

fn stack_path_len(stack: &[(Vec<u8>, Option<FileIdentity>)], extra: Option<&[u8]>) -> usize {
    if stack.is_empty() && extra.is_none() {
        return 1;
    }
    let mut len = 0usize;
    for (seg, _) in stack {
        len += seg.len() + 1;
    }
    if let Some(e) = extra {
        len += e.len() + 1;
    }
    len.max(1)
}

fn with_tail_len(stack: &[(Vec<u8>, Option<FileIdentity>)], missing_tail: &[Vec<u8>]) -> usize {
    let base = stack_path_len(stack, None);
    let tail: usize = missing_tail.iter().map(|s| s.len() + 1).sum();
    base + tail
}

fn build_path_from_stack(
    stack: &[(Vec<u8>, Option<FileIdentity>)],
    extra: Option<&[u8]>,
) -> Vec<u8> {
    let len = stack_path_len(stack, extra);
    let mut out = Vec::with_capacity(len);
    if stack.is_empty() && extra.is_none() {
        out.push(b'/');
        return out;
    }
    for (seg, _) in stack {
        out.push(b'/');
        out.extend_from_slice(seg);
    }
    if let Some(e) = extra {
        out.push(b'/');
        out.extend_from_slice(e);
    }
    out
}

fn unread_target(origin: TargetOrigin, access: AccessMode, reason: UnreadReason) -> Target {
    Target {
        origin,
        access,
        resolution: TargetResolution::Unread(reason),
        written: None,
        spelled: None,
    }
}

/// Resolves a shell [`Word`] as a literal path, respecting `~` provenance:
/// a quoted/escaped leading `~` (e.g. `'~user'` or `\~/x`) is treated as a
/// literal filename in `cwd` rather than a home expansion (§3, §5).
#[allow(clippy::too_many_arguments)]
pub(crate) fn resolve_word_literal(
    word: &Word,
    cwd: &[u8],
    home: &[u8],
    origin: TargetOrigin,
    access: AccessMode,
    resolver: &dyn PathResolver,
    caps: &mut FsCaps,
    budget: &mut ComputeBudget,
) -> Result<Target, Exhausted> {
    let raw = word.literal_bytes();
    if raw.starts_with(b"~") && !word.starts_with_unquoted_tilde() {
        budget.charge((cwd.len() + raw.len() + 1) as u64)?;
        budget.charge_alloc(cwd.len() + raw.len() + 1)?;
        let joined = join_bytes(cwd, raw);
        return resolve_literal_impl(&joined, cwd, home, origin, access, resolver, caps, budget);
    }
    resolve_literal_impl(raw, cwd, home, origin, access, resolver, caps, budget)
}

/// The written spelling of `word` (see [`lexical_spelling`]) on the written
/// working directory `written_cwd`. A quoted or escaped leading `~` is a
/// literal name in the working directory, as [`resolve_word_literal`] treats
/// it (§3).
pub(crate) fn word_spelling(
    word: &Word,
    written_cwd: &[u8],
    home: &[u8],
    budget: &mut ComputeBudget,
) -> Result<Option<Vec<u8>>, Exhausted> {
    let raw = word.literal_bytes();
    if raw.starts_with(b"~") && !word.starts_with_unquoted_tilde() {
        budget.charge_alloc(raw.len() + 2)?;
        let mut rel = Vec::with_capacity(raw.len() + 2);
        rel.extend_from_slice(b"./");
        rel.extend_from_slice(raw);
        return lexical_spelling(&rel, written_cwd, home, budget);
    }
    lexical_spelling(raw, written_cwd, home, budget)
}

/// The path of `word`'s final entry as the shell passes it (`~` expanded,
/// joined onto the real working directory, not normalised and not followed),
/// so `lstat` sees the entry itself, a link included (review 4, finding 6).
pub(crate) fn word_entry_path(
    word: &Word,
    cwd: &[u8],
    home: &[u8],
    budget: &mut ComputeBudget,
) -> Result<Option<Vec<u8>>, Exhausted> {
    let raw = word.literal_bytes();
    if raw.is_empty() || raw.contains(&0) {
        return Ok(None);
    }
    // The copied spelling (the base plus the word) is charged before it is
    // built (review 6, finding 5's class).
    let copied = raw.len() + cwd.len().max(home.len()) + 2;
    budget.charge(copied as u64)?;
    budget.charge_alloc(copied)?;
    let path = if word.starts_with_unquoted_tilde() {
        if raw == b"~" {
            home.to_vec()
        } else if let Some(rest) = raw.strip_prefix(b"~/") {
            join_bytes(home, rest)
        } else {
            return Ok(None);
        }
    } else if raw.starts_with(b"/") {
        raw.to_vec()
    } else {
        join_bytes(cwd, raw)
    };
    Ok(Some(path))
}

/// Implementation of `v4::paths::resolve_literal` (contract §3, §5, §8): the
/// resolution, with the target's written spelling (`Target::written`, D-149)
/// on `cwd`. A flow whose written working directory differs from its real one
/// replaces it.
#[allow(clippy::too_many_arguments)]
pub(crate) fn resolve_literal_impl(
    raw: &[u8],
    cwd: &[u8],
    home: &[u8],
    origin: TargetOrigin,
    access: AccessMode,
    resolver: &dyn PathResolver,
    caps: &mut FsCaps,
    budget: &mut ComputeBudget,
) -> Result<Target, Exhausted> {
    let written = lexical_spelling(raw, cwd, home, budget)?;
    let mut target = resolve_literal_inner(raw, cwd, home, origin, access, resolver, caps, budget)?;
    target.written = written;
    Ok(target)
}

#[allow(clippy::too_many_arguments)]
fn resolve_literal_inner(
    raw: &[u8],
    cwd: &[u8],
    home: &[u8],
    origin: TargetOrigin,
    access: AccessMode,
    resolver: &dyn PathResolver,
    caps: &mut FsCaps,
    budget: &mut ComputeBudget,
) -> Result<Target, Exhausted> {
    budget.charge((raw.len() + cwd.len() + home.len() + 1) as u64)?;

    if raw.is_empty() || raw.contains(&0) {
        budget.charge_alloc(raw.len())?;
        return Ok(unread_target(
            origin,
            access,
            UnreadReason::UnresolvablePath { path: raw.to_vec() },
        ));
    }

    // Modeled `~` expansion (§3): only bare `~` or `~/...`.
    let expanded: Vec<u8> = if raw == b"~" {
        budget.charge_alloc(home.len())?;
        home.to_vec()
    } else if let Some(rest) = raw.strip_prefix(b"~/") {
        budget.charge_alloc(home.len() + rest.len() + 1)?;
        join_bytes(home, rest)
    } else if raw.starts_with(b"~") {
        return Ok(unread_target(
            origin,
            access,
            UnreadReason::UnsupportedTildeForm,
        ));
    } else if raw.starts_with(b"/") {
        budget.charge_alloc(raw.len())?;
        raw.to_vec()
    } else {
        budget.charge_alloc(cwd.len() + raw.len() + 1)?;
        join_bytes(cwd, raw)
    };

    if is_process_dependent_path(&expanded) {
        return Ok(unread_target(
            origin,
            access,
            UnreadReason::ProcessDependentPath { path: expanded },
        ));
    }
    if is_volfs_path(&expanded) {
        return Ok(unread_target(
            origin,
            access,
            UnreadReason::UnresolvablePath { path: expanded },
        ));
    }

    // The segment copies and the queue holding them (§8).
    budget.charge_alloc(
        expanded.len().saturating_add(
            (expanded.len() / 2 + 1).saturating_mul(std::mem::size_of::<Vec<u8>>()),
        ),
    )?;
    let mut queue: VecDeque<Vec<u8>> = expanded
        .split(|&b| b == b'/')
        .filter(|s| !s.is_empty())
        .map(|s| s.to_vec())
        .collect();

    let mut existing_stack: Vec<(Vec<u8>, Option<FileIdentity>)> = Vec::new();
    let mut missing_tail: Vec<Vec<u8>> = Vec::new();
    let mut hops: u8 = 0;
    // Number of front segments in `queue` originating from symlink expansions:
    // a symlink is dangling only when resolution enters `missing_tail` while
    // resolving segments produced by a symlink target (not an absent child of
    // an existing directory reached through a valid directory symlink).
    let mut symlink_target_segs: usize = 0;
    let mut dangling_symlink = false;
    let mut final_meta: Option<PathMetadata> = None;
    let mut symlink_identities: Vec<FileIdentity> = Vec::new();

    while let Some(seg) = queue.pop_front() {
        let from_symlink = symlink_target_segs > 0;
        if from_symlink {
            symlink_target_segs -= 1;
        }
        budget.charge(seg.len().max(1) as u64)?;
        if seg == b"." {
            continue;
        }
        if seg == b".." {
            if !missing_tail.is_empty() {
                missing_tail.pop();
            } else if !existing_stack.is_empty() {
                existing_stack.pop();
                final_meta = None;
            }
            // Only a path's first `PROCESS_PATH_DEPTH` components decide
            // `is_process_dependent_path`, and a pop changes them only at
            // that depth or less: deeper, the check is skipped, so a long
            // missing tail costs linear work, not quadratic (M1-60 round 5).
            if existing_stack.len() + missing_tail.len() <= PROCESS_PATH_DEPTH {
                let cur_len = with_tail_len(&existing_stack, &missing_tail);
                budget.charge_alloc(cur_len)?;
                let cur = build_with_tail(&existing_stack, &missing_tail);
                if is_process_dependent_path(&cur) {
                    return Ok(unread_target(
                        origin,
                        access,
                        UnreadReason::ProcessDependentPath { path: cur },
                    ));
                }
            }
            continue;
        }

        if !missing_tail.is_empty() {
            push_charged(&mut missing_tail, seg, budget)?;
            // A component pushed past `PROCESS_PATH_DEPTH` leaves the first
            // ones, and so the check's answer, unchanged (see `..` above).
            if existing_stack.len() + missing_tail.len() > PROCESS_PATH_DEPTH {
                continue;
            }
            let cur_len = with_tail_len(&existing_stack, &missing_tail);
            budget.charge_alloc(cur_len)?;
            let cur = build_with_tail(&existing_stack, &missing_tail);
            if is_process_dependent_path(&cur) {
                return Ok(unread_target(
                    origin,
                    access,
                    UnreadReason::ProcessDependentPath { path: cur },
                ));
            }
            continue;
        }

        let cand_len = stack_path_len(&existing_stack, Some(&seg));
        budget.charge_alloc(cand_len)?;
        let cand = build_path_from_stack(&existing_stack, Some(&seg));
        if is_process_dependent_path(&cand) {
            return Ok(unread_target(
                origin,
                access,
                UnreadReason::ProcessDependentPath { path: cand },
            ));
        }
        if is_volfs_path(&cand) {
            return Ok(unread_target(
                origin,
                access,
                UnreadReason::UnresolvablePath { path: cand },
            ));
        }

        match resolver.lstat(&cand, caps, budget) {
            Ok(meta) => {
                if meta.file_type == FileType::Symlink {
                    if hops >= limits::MAX_HOPS {
                        return Ok(unread_target(
                            origin,
                            access,
                            UnreadReason::UnresolvablePath { path: cand },
                        ));
                    }
                    match resolver.read_link(&cand, caps, budget) {
                        Ok(target) => {
                            if target.is_empty() || target.contains(&0) {
                                return Ok(unread_target(
                                    origin,
                                    access,
                                    UnreadReason::UnresolvablePath { path: cand },
                                ));
                            }
                            hops += 1;
                            budget
                                .charge((existing_stack.len() + symlink_identities.len()) as u64)?;
                            budget.charge_alloc(
                                (existing_stack.len() + 1) * std::mem::size_of::<FileIdentity>(),
                            )?;
                            if let Some(id) = meta.identity
                                && !symlink_identities.contains(&id)
                            {
                                symlink_identities.push(id);
                            }
                            // Keep the identity of every directory holding the
                            // followed link: the path as spelled names an entry
                            // inside them, so a protected folder stays a hit by
                            // identity after the link leads out of it (§5: the
                            // protected spellings count in addition to identity;
                            // `~/.gnupg/sub/link -> /tmp/x` names `~/.gnupg`).
                            for (_, dir_id) in &existing_stack {
                                if let Some(dir_id) = dir_id
                                    && !symlink_identities.contains(dir_id)
                                {
                                    symlink_identities.push(*dir_id);
                                }
                            }
                            if target.starts_with(b"/") {
                                if is_process_dependent_path(&target) {
                                    return Ok(unread_target(
                                        origin,
                                        access,
                                        UnreadReason::ProcessDependentPath { path: target },
                                    ));
                                }
                                if is_volfs_path(&target) {
                                    return Ok(unread_target(
                                        origin,
                                        access,
                                        UnreadReason::UnresolvablePath { path: target },
                                    ));
                                }
                                existing_stack.clear();
                                final_meta = None;
                            }
                            // The segment copies, their vector, and the queue's
                            // worst-case reallocation to hold them (§8).
                            budget.charge_alloc(
                                target.len().saturating_add(
                                    (target.len() / 2 + 1 + queue.len())
                                        .saturating_mul(2 * std::mem::size_of::<Vec<u8>>()),
                                ),
                            )?;
                            let target_segs: Vec<Vec<u8>> = target
                                .split(|&b| b == b'/')
                                .filter(|s| !s.is_empty())
                                .map(|s| s.to_vec())
                                .collect();
                            symlink_target_segs =
                                symlink_target_segs.saturating_add(target_segs.len());
                            for s in target_segs.into_iter().rev() {
                                queue.push_front(s);
                            }
                        }
                        Err(ResolveError::Exhausted(e)) => return Err(e),
                        Err(ResolveError::CapReached(c)) => {
                            return Ok(unread_target(origin, access, UnreadReason::from(c)));
                        }
                        Err(ResolveError::NotFound | ResolveError::Io(_)) => {
                            return Ok(unread_target(
                                origin,
                                access,
                                UnreadReason::UnresolvablePath { path: cand },
                            ));
                        }
                    }
                } else {
                    push_charged(&mut existing_stack, (seg, meta.identity), budget)?;
                    final_meta = Some(meta);
                }
            }
            Err(ResolveError::NotFound | ResolveError::Io(FsIoError::NotADirectory)) => {
                if from_symlink {
                    dangling_symlink = true;
                }
                push_charged(&mut missing_tail, seg, budget)?;
                final_meta = None;
            }
            Err(ResolveError::Io(_)) => {
                return Ok(unread_target(
                    origin,
                    access,
                    UnreadReason::UnresolvablePath { path: cand },
                ));
            }
            Err(ResolveError::CapReached(c)) => {
                return Ok(unread_target(origin, access, UnreadReason::from(c)));
            }
            Err(ResolveError::Exhausted(e)) => return Err(e),
        }
    }

    // Canonicalize the deepest existing ancestor for volume canonical spelling
    // (handles case-insensitive volumes and platform firmlinks).
    let canon_base = if existing_stack.is_empty() {
        budget.charge_alloc(1)?;
        b"/".to_vec()
    } else {
        let existing_len = stack_path_len(&existing_stack, None);
        budget.charge_alloc(existing_len)?;
        let existing_path = build_path_from_stack(&existing_stack, None);
        match resolver.canonicalize(&existing_path, caps, budget) {
            Ok(c) => c,
            Err(ResolveError::Exhausted(e)) => return Err(e),
            Err(ResolveError::CapReached(c)) => {
                return Ok(unread_target(origin, access, UnreadReason::from(c)));
            }
            Err(ResolveError::Io(_)) => {
                return Ok(unread_target(
                    origin,
                    access,
                    UnreadReason::UnresolvablePath {
                        path: existing_path,
                    },
                ));
            }
            Err(ResolveError::NotFound) => existing_path,
        }
    };

    let tail_bytes: usize = missing_tail.iter().map(|s| s.len() + 1).sum();
    if tail_bytes > 0 {
        budget.charge(tail_bytes as u64)?;
        budget.charge_alloc(tail_bytes)?;
    }
    let mut canonical = canon_base;
    for seg in &missing_tail {
        if canonical.last() != Some(&b'/') {
            canonical.push(b'/');
        }
        canonical.extend_from_slice(seg);
    }

    if is_process_dependent_path(&canonical) {
        return Ok(unread_target(
            origin,
            access,
            UnreadReason::ProcessDependentPath { path: canonical },
        ));
    }
    if is_volfs_path(&canonical) {
        return Ok(unread_target(
            origin,
            access,
            UnreadReason::UnresolvablePath { path: canonical },
        ));
    }

    let dangling_symlink = dangling_symlink && !missing_tail.is_empty();
    let multiply_linked = missing_tail.is_empty()
        && final_meta.is_some_and(|m| m.file_type == FileType::File && m.nlink > 1);

    let max_ids = existing_stack.len() + symlink_identities.len();
    budget.charge_alloc(max_ids * std::mem::size_of::<FileIdentity>())?;
    let mut identities: Vec<FileIdentity> = Vec::with_capacity(max_ids);
    for (_, id_opt) in &existing_stack {
        if let Some(id) = id_opt
            && !identities.contains(id)
        {
            identities.push(*id);
        }
    }
    // Always preserve traversed symlink identities (both dangling links and
    // symlinks placed at protected spellings that canonicalize to ordinary
    // targets) and the identities of the directories that held them (§5).
    for id in symlink_identities {
        if !identities.contains(&id) {
            identities.push(id);
        }
    }

    Ok(Target {
        origin,
        access,
        resolution: TargetResolution::Resolved {
            canonical,
            identities,
            dangling_symlink,
            multiply_linked,
        },
        written: None,
        spelled: None,
    })
}

fn build_with_tail(
    existing_stack: &[(Vec<u8>, Option<FileIdentity>)],
    missing_tail: &[Vec<u8>],
) -> Vec<u8> {
    let mut out = build_path_from_stack(existing_stack, None);
    for seg in missing_tail {
        if out.last() != Some(&b'/') {
            out.push(b'/');
        }
        out.extend_from_slice(seg);
    }
    out
}
