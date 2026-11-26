//! The §2 best-effort pass: `dev`'s own hard-deny matching, restored from
//! `5c4d154f` (D-178) — `deny.rs`'s `analyze`/`hard_deny` path, `shell.rs`
//! and `words.rs` — and run on the raw text and on every unit P1's tolerant
//! lexer produced (derived `-c` units included). A hit is a HardDeny; a miss
//! is nothing (§2).
//!
//! **Budget (§8).** Every restored routine takes the shared
//! [`ComputeBudget`] as `m` and charges it before each step (one unit per
//! byte scanned or copied, or per matcher step), and charges every
//! allocation by size before it is made ([`spent`], [`spent_alloc`]).
//! `dev`'s own bounds (`MAX_UNITS`, `MAX_DEPTH`, `MAX_SCAN_NEST`,
//! `MAX_UNKNOWN_EMIT`, …) are kept as they were.
//!
//! When a charge fails the routine stops and returns what it has. That value
//! is never trusted: exhaustion is sticky, and a hit is recorded only while
//! the budget is not exhausted (`deny::Hits`), so every recorded hit came
//! from work that ran to the end. Exhaustion therefore never creates a hit,
//! and a hit found before it stands. The entry points return
//! `Err(Exhausted)` once the budget is spent, after recording their hits.
//!
//! **Changes to `dev`'s code**, all listed in the handoff: the charges; the
//! CR-19 fold in `shell::base`; rev 4's protected set and fold in
//! `deny::Sensitive`; lexical resolution only; char-safe slicing; and
//! `WalkOpts::fixed_cwd` for P1's units.

mod deny;
mod shell;
mod words;

#[cfg(test)]
mod tests;

use std::path::PathBuf;

use atrium_protocol::agent::ToolKind;

use crate::policy::model::{
    BestEffortRedirectKind, BestEffortUnit, ComputeBudget, ExhaustReason, Exhausted, Hit, HitMatch,
    HitSource, PartId, PartOutcome, PartResult, ProtectedSet,
};
use crate::policy::v4::paths::sensitive::push_charged;
use crate::policy::{Redirect, RedirectOp, Segment};

/// Charges `n` units of work before it runs (§8). `true` once the budget is
/// spent: the caller stops.
#[inline]
pub(super) fn spent(m: &mut ComputeBudget, n: usize) -> bool {
    m.charge(n.max(1) as u64).is_err()
}

/// Charges an allocation of `bytes`, and copying them, before it is made
/// (§8). `true` once the budget is spent: the caller stops.
#[inline]
pub(super) fn spent_alloc(m: &mut ComputeBudget, bytes: usize) -> bool {
    m.charge(bytes.max(1) as u64).is_err() || m.charge_alloc(bytes).is_err()
}

/// Heap bytes of `v` and its strings (for charging a copy).
pub(super) fn strings_bytes(v: &[String]) -> usize {
    v.iter()
        .map(|s| s.len() + std::mem::size_of::<String>())
        .sum()
}

fn path_of(bytes: &[u8]) -> PathBuf {
    PathBuf::from(&*String::from_utf8_lossy(bytes))
}

fn exhausted(m: &ComputeBudget) -> Exhausted {
    Exhausted {
        reason: m.exhausted_reason().unwrap_or(ExhaustReason::ComputeBudget),
    }
}

fn finish(m: &ComputeBudget) -> Result<(), Exhausted> {
    if m.is_exhausted() {
        Err(exhausted(m))
    } else {
        Ok(())
    }
}

/// Records one best-effort hit (kept from round 1's `push_be_hit`).
fn push_hit(
    out: &mut Vec<PartResult>,
    id: &'static str,
    m: &mut ComputeBudget,
) -> Result<(), Exhausted> {
    if out.iter().any(|p| {
        matches!(&p.outcome, PartOutcome::HardDenyHit(h)
            if h.source == HitSource::BestEffort && h.hard_deny_id == Some(id))
    }) {
        return Ok(());
    }
    push_charged(
        out,
        PartResult {
            part: PartId::WholeCall,
            outcome: PartOutcome::HardDenyHit(Hit {
                hard_deny_id: Some(id),
                source: HitSource::BestEffort,
                matched: HitMatch::CommandWord {
                    word: id.to_owned(),
                },
                part: PartId::WholeCall,
            }),
        },
        m,
    )
}

fn record(
    ids: Vec<&'static str>,
    out: &mut Vec<PartResult>,
    m: &mut ComputeBudget,
) -> Result<(), Exhausted> {
    for id in ids {
        push_hit(out, id, m)?;
    }
    Ok(())
}

/// A P1 tolerant unit as one of `dev`'s units. P1's units carry no join,
/// compound or text structure, so the walk reads them with
/// `WalkOpts::fixed_cwd`.
fn convert(u: &BestEffortUnit, m: &mut ComputeBudget) -> Option<shell::Unit> {
    let bytes = strings_bytes(&u.raw_argv)
        + strings_bytes(&u.effective_argv)
        + u.alt_argv.iter().map(|a| strings_bytes(a)).sum::<usize>()
        + u.assignments
            .iter()
            .map(|(k, v)| k.len() + v.len() + 48)
            .sum::<usize>()
        + u.redirects.iter().map(|(_, t)| t.len() + 48).sum::<usize>()
        + std::mem::size_of::<shell::Unit>();
    if spent_alloc(m, bytes) {
        return None;
    }
    let redirects = u
        .redirects
        .iter()
        .map(|(k, t)| Redirect {
            fd: if *k == BestEffortRedirectKind::Read {
                0
            } else {
                1
            },
            op: match k {
                BestEffortRedirectKind::Read => RedirectOp::Read,
                BestEffortRedirectKind::Write => RedirectOp::Write,
                BestEffortRedirectKind::Dup => RedirectOp::Dup,
            },
            target: t.clone(),
        })
        .collect();
    Some(shell::Unit {
        seg: Segment {
            assignments: u.assignments.clone(),
            argv: u.raw_argv.clone(),
            redirects,
            piped: u.piped,
        },
        eff: u.effective_argv.clone(),
        subs: vec![],
        proc_sub: false,
        grouped: u.piped || u.pipeline_id.is_some(),
        exec_roots: None,
        derived: u.derived,
        pipe: u.pipeline_id.map_or(0, |p| p.0.saturating_add(1)),
        join: shell::Join::Seq,
        ctx: 0,
        level: u.depth,
        same_shell: false,
        background: false,
        compound: vec![],
        close_join: None,
        shell_union: false,
        alt: u.alt_argv.clone(),
    })
}

/// The best-effort pass for command text: `dev`'s analysis of each raw text
/// (`line`s: the command line, or each string of an Unknown subject), from
/// `start_cwd`, and of P1's tolerant `units`.
pub(super) fn check_command(
    lines: &[String],
    units: &[BestEffortUnit],
    start_cwd: &[u8],
    kind: ToolKind,
    protected: &ProtectedSet,
    m: &mut ComputeBudget,
    out: &mut Vec<PartResult>,
) -> Result<(), Exhausted> {
    if m.is_exhausted() {
        return Err(exhausted(m));
    }
    let home = path_of(&protected.home);
    let cwd = path_of(&protected.cwd);
    let start = path_of(start_cwd);
    let s = deny::Sensitive::new(protected, m);
    let facts = deny::CallFacts {
        kind,
        cwd: &cwd,
        home: &home,
        search: None,
    };
    for line in lines {
        if m.is_exhausted() {
            break;
        }
        let a = deny::analyze_line(line, &start, &home, m);
        let a = if a.overflow {
            // `dev` returned "too large" before its hard-deny list; rev 4's
            // size caps are P1's (§1 step 1). The raw text is still read.
            deny::Analysis {
                raw: a.raw,
                start: a.start,
                ..deny::Analysis::default()
            }
        } else {
            a
        };
        let ids = deny::hard_deny(&facts, &a, &s, m);
        record(ids, out, m)?;
    }
    if !units.is_empty() && !m.is_exhausted() {
        let mut conv = Vec::with_capacity(units.len().min(shell::MAX_UNITS + 1));
        for u in units.iter().take(shell::MAX_UNITS + 1) {
            match convert(u, m) {
                Some(c) => conv.push(c),
                None => return finish(m),
            }
        }
        let a = deny::analyze_units(conv, &start, &home, m);
        if !a.overflow {
            let ids = deny::hard_deny(&facts, &a, &s, m);
            record(ids, out, m)?;
        }
    }
    finish(m)
}

/// The best-effort pass for a search filter (`Paths` with a glob): `dev`'s
/// `search_glob_hit` probe matching and the expansions that leave the roots
/// (§2's footnote, D-100).
pub(super) fn check_search(
    roots: &[String],
    glob: &str,
    recursive: bool,
    kind: ToolKind,
    protected: &ProtectedSet,
    m: &mut ComputeBudget,
    out: &mut Vec<PartResult>,
) -> Result<(), Exhausted> {
    if m.is_exhausted() {
        return Err(exhausted(m));
    }
    let home = path_of(&protected.home);
    let cwd = path_of(&protected.cwd);
    let s = deny::Sensitive::new(protected, m);
    let facts = deny::CallFacts {
        kind,
        cwd: &cwd,
        home: &home,
        search: Some((roots, glob, recursive)),
    };
    let a = deny::analyze_search(roots, glob, &cwd, &home, m);
    let ids = deny::hard_deny(&facts, &a, &s, m);
    record(ids, out, m)?;
    finish(m)
}

/// The best-effort pass for path strings outside a command line: a
/// `file://` fetch's path, and the `path_like` strings of an MCP call
/// (`dev`'s `deny.rs:296`; review 2, finding 5). Free text is not read.
pub(super) fn check_path_strings(
    strings: &[&str],
    kind: ToolKind,
    protected: &ProtectedSet,
    m: &mut ComputeBudget,
    out: &mut Vec<PartResult>,
) -> Result<(), Exhausted> {
    if m.is_exhausted() {
        return Err(exhausted(m));
    }
    let picked: Vec<&str> = strings
        .iter()
        .copied()
        .filter(|s| !spent(m, s.len()) && deny::path_like(s))
        .collect();
    if picked.is_empty() {
        return finish(m);
    }
    let home = path_of(&protected.home);
    let cwd = path_of(&protected.cwd);
    let s = deny::Sensitive::new(protected, m);
    let facts = deny::CallFacts {
        kind,
        cwd: &cwd,
        home: &home,
        search: None,
    };
    let a = deny::analyze_path_strings(&picked, &cwd, &home, m);
    let ids = deny::hard_deny(&facts, &a, &s, m);
    record(ids, out, m)?;
    finish(m)
}

/// `dev`'s `path_like` (for callers that pick MCP strings).
pub(super) fn path_like(s: &str) -> bool {
    deny::path_like(s)
}
