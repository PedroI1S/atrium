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

use std::collections::VecDeque;
use std::path::PathBuf;

use atrium_protocol::agent::ToolKind;

use crate::policy::limits::HARD_DENY_RESERVE;
use crate::policy::model::{
    BestEffortRedirectKind, BestEffortUnit, ComputeBudget, ExhaustReason, Exhausted, Hit, HitMatch,
    HitSource, PartId, PartOutcome, PartResult, ProtectedSet, Target, UnreadReason,
};
use crate::policy::v4::paths::sensitive::push_charged;
use crate::policy::{Redirect, RedirectOp, Segment};

use deny::Reading;
use shell::EnvRead;
use words::Words;

pub(crate) use deny::{ExactUnit, GlobExpand, Hooks, UnitHooks, UnitPaths, ValueKey, WordHook};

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

/// Before a push onto `v`: when `v` is full, charges and makes the grown
/// storage (double, at least 4 slots) first, so a `Vec`'s reallocation is
/// charged by its size before it happens (§8; review 3, finding 9). `true`
/// once the budget is spent: the caller doesn't push.
#[must_use]
pub(super) fn grow<T>(v: &mut Vec<T>, m: &mut ComputeBudget) -> bool {
    if v.len() < v.capacity() {
        return false;
    }
    let new_cap = v.capacity().saturating_mul(2).max(4);
    if spent_alloc(m, new_cap.saturating_mul(std::mem::size_of::<T>().max(1))) {
        return true;
    }
    v.reserve_exact(new_cap - v.len());
    false
}

/// [`grow`] for a `String` about to take `extra` more bytes.
#[must_use]
pub(super) fn grow_str(s: &mut String, extra: usize, m: &mut ComputeBudget) -> bool {
    let need = s.len().saturating_add(extra);
    if need <= s.capacity() {
        return false;
    }
    let new_cap = s.capacity().saturating_mul(2).max(need).max(8);
    if spent_alloc(m, new_cap) {
        return true;
    }
    s.reserve_exact(new_cap - s.len());
    false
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
/// `WalkOpts::fixed_cwd`. Without `literal` (a call read in full,
/// D-212) the unit keeps no tilde marks.
fn convert(u: &BestEffortUnit, literal: bool, m: &mut ComputeBudget) -> Option<shell::Unit> {
    let bytes = strings_bytes(&u.raw_argv)
        + strings_bytes(&u.effective_argv)
        + u.alt_argv.iter().map(|a| strings_bytes(a)).sum::<usize>()
        + u.assignments
            .iter()
            .map(|(k, v)| k.len() + v.len() + 48)
            .sum::<usize>()
        + u.redirects.iter().map(|(_, t)| t.len() + 48).sum::<usize>()
        + if literal {
            shell::tilde_bytes(&u.tilde)
        } else {
            0
        }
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
        origin: u.origin,
        tilde: if literal { u.tilde.clone() } else { vec![] },
        moved: false,
    })
}

/// The units of the raw texts' finished analyses, by argv (P5 round 5,
/// timing). A P1 unit that reads exactly as one of them (same origin,
/// assignments, argv, redirects, effective argv and other readings) and is
/// not in a pipeline adds nothing to the P1 pass: P1's units are read with
/// `WalkOpts::fixed_cwd`, which checks the subset of that unit's checks that
/// doesn't depend on the working directory (its absolute and `~` words, the
/// same paths from every directory), and the raw analysis already ran all of
/// them on the same words, roles and hooks (the hooks are looked up by the
/// unit's origin, M1-52 round 17), and more (its relative words, its delete targets from
/// every directory). Units in a pipeline stay, since the pipe-to-shell check
/// reads the units around them, which P1 may have grouped differently.
///
/// D-208: keyed by argv and origin together. A P1 unit stands for a raw
/// unit only with the same origin, so a lookup by argv alone scanned every
/// raw unit with that argv (the 100 `cat x` of `cd a; cat x; ` × 100) for
/// each P1 unit: quadratic in the repeats.
struct RawUnits<'a> {
    by_argv: RawByArgv<'a>,
}

type RawByArgv<'a> = std::collections::HashMap<
    (&'a [String], Option<crate::policy::model::UnitOrigin>),
    Vec<&'a shell::Unit>,
>;

impl<'a> RawUnits<'a> {
    fn of(analyses: &'a [std::rc::Rc<deny::Analysis>], m: &mut ComputeBudget) -> Self {
        let mut by_argv: RawByArgv<'a> = std::collections::HashMap::new();
        for a in analyses {
            for u in &a.units {
                // hashing the key reads the argv and the origin once; per
                // unit, a slot of the table (twice, for its growth) and a
                // list's first buffer (M1-57 round 2, review round 1,
                // finding 6: the origin made the slot bigger)
                type Slot<'s> = (
                    (&'s [String], Option<crate::policy::model::UnitOrigin>),
                    Vec<&'s shell::Unit>,
                );
                if spent(
                    m,
                    strings_bytes(&u.seg.argv)
                        + std::mem::size_of::<Option<crate::policy::model::UnitOrigin>>(),
                ) || spent_alloc(
                    m,
                    2 * std::mem::size_of::<Slot<'_>>() + 4 * std::mem::size_of::<&shell::Unit>(),
                ) {
                    return Self {
                        by_argv: std::collections::HashMap::new(),
                    };
                }
                by_argv
                    .entry((u.seg.argv.as_slice(), u.origin))
                    .or_default()
                    .push(u);
            }
        }
        Self { by_argv }
    }

    fn covers(&self, c: &shell::Unit, m: &mut ComputeBudget) -> bool {
        if c.pipe != 0 || c.seg.piped || c.grouped {
            return false;
        }
        // the key's hashing: the argv and the origin (M1-57 round 3,
        // review round 2, finding 5)
        if spent(
            m,
            strings_bytes(&c.seg.argv)
                + std::mem::size_of::<Option<crate::policy::model::UnitOrigin>>(),
        ) {
            return false;
        }
        let Some(raw) = self.by_argv.get(&(c.seg.argv.as_slice(), c.origin)) else {
            return false;
        };
        raw.iter().any(|r| {
            // each comparison reads both units once; the same origin too
            // (M1-52 round 17): a raw unit read with an exact unit's facts
            // never stands for a P1 unit that has none
            !spent(m, shell::unit_bytes(c))
                && r.origin == c.origin
                && r.seg == c.seg
                && r.eff == c.eff
                && r.alt == c.alt
                && r.tilde == c.tilde
        })
    }
}

/// The best-effort pass for command text: `dev`'s analysis of each raw text
/// (`line`s: the command line, or each string of an Unknown subject), from
/// `start_cwd`, and of P1's tolerant `units`.
#[allow(clippy::too_many_arguments)]
pub(super) fn check_command(
    lines: &[String],
    units: &[BestEffortUnit],
    start_cwd: &[u8],
    kind: ToolKind,
    protected: &ProtectedSet,
    hooks: &Hooks,
    m: &mut ComputeBudget,
    out: &mut Vec<PartResult>,
) -> Result<(), Exhausted> {
    check_command_noting_cd(
        lines, units, start_cwd, kind, protected, hooks, m, out, None,
    )
}

/// [`check_command`] that also notes, in `changes_dir`, whether a unit
/// `dev`'s lexer read changes directory (D-218, rev 4 §2: the call then
/// asks in every setting). `None`: no scan, as for a call that isn't a
/// command line.
#[allow(clippy::too_many_arguments)]
pub(super) fn check_command_noting_cd(
    lines: &[String],
    units: &[BestEffortUnit],
    start_cwd: &[u8],
    kind: ToolKind,
    protected: &ProtectedSet,
    hooks: &Hooks,
    m: &mut ComputeBudget,
    out: &mut Vec<PartResult>,
    mut changes_dir: Option<&mut bool>,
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
        hooks,
    };
    // the raw texts' analyses that ran to the end, and the text of each
    let (mut checked, mut texts) = (vec![], vec![]);
    check_as_before(
        lines,
        units,
        &start,
        &facts,
        &s,
        m,
        out,
        changes_dir.as_deref_mut(),
        &mut checked,
        &mut texts,
    )?;
    // Which lines are read again. The look has a budget of its own (one look at
    // each word the pass above read), so a call without such a line costs
    // what it did before issue 109 and gets the same answer, with nothing
    // left too (round 2). A look that spends it all counts as a yes.
    let mut look = ComputeBudget::with_default_limits();
    let looked_from = look.remaining_units();
    let again: Vec<bool> = checked
        .iter()
        .map(|a| shell::env_reads_more(&a.units, &mut look) || look.is_exhausted())
        .collect();
    if !again.contains(&true) {
        return Ok(());
    }
    // The user's rules are matched after this pass, on what it leaves, so
    // the second reading has a budget of its own: a Deny rule's answer is
    // never lost to it (issue 109, round 1).
    let bytes = texts.iter().fold(0usize, |n, l| n.saturating_add(l.len()));
    let mut second = budget_beside_the_rules(&texts, bytes, m);
    let (units_given, alloc_given) = (second.remaining_units(), second.remaining_alloc_bytes());
    // (its words were counted for that, and the look is paid for here)
    let mut read = second.charge(bytes as u64 + (looked_from - look.remaining_units()));
    let texts = texts.into_iter().zip(again);
    let texts = texts.filter_map(|(line, again)| again.then_some(line));
    let mut texts = env_texts(texts, &mut second);
    while read.is_ok()
        && let Some((line, env)) = texts.pop_front()
    {
        let cd = changes_dir.as_deref_mut();
        read = check_env_text(line, env, &start, &facts, &s, &mut second, out, cd)
            .map(|next| texts.extend(next.map(|env| (line, env))));
    }
    read = read.and_then(|()| finish(&second));
    m.charge(units_given - second.remaining_units())?;
    m.charge_alloc(alloc_given - second.remaining_alloc_bytes())?;
    if read.is_err() {
        // As when the call's budget ends in this pass: the commands that
        // weren't reached are matched on the reserve. (The caller only does
        // that when `m` itself is spent.)
        let mut reserve = m.take_hard_deny_reserve();
        check_on_reserve(
            lines,
            units,
            start_cwd,
            kind,
            protected,
            hooks,
            &mut reserve,
            out,
        );
    }
    read
}

/// What the second reading of `lines` may spend of `m`: half of it at most,
/// and never what the call needs to hand its paths to the user's rules (one
/// target for each word, or two for a link, moved in one go). `bytes`: the
/// length of the lines, which the caller charges to it.
fn budget_beside_the_rules(lines: &[&str], bytes: usize, m: &ComputeBudget) -> ComputeBudget {
    let (units, alloc) = (m.remaining_units(), m.remaining_alloc_bytes());
    // (counted only when there is room for that)
    if units / 2 < bytes as u64 {
        return ComputeBudget::new(0, 0);
    }
    let words = lines
        .iter()
        .map(|l| l.split_ascii_whitespace().count())
        .fold(0usize, usize::saturating_add);
    let targets = words.saturating_mul(2);
    let moved = targets.saturating_mul(std::mem::size_of::<Target>());
    ComputeBudget::new(
        (units / 2).min(units.saturating_sub(targets as u64)),
        (alloc / 2).min(alloc.saturating_sub(moved)),
    )
}

/// The lines to read again for `env -S`, each with its next reading
/// (`EnvRead`): with the unknown variables as written, then without them where
/// that may change a command, then with one as an option where that may too. A
/// later reading waits for every line's earlier ones, so it never takes the
/// budget that they need.
fn env_texts<'l>(
    lines: impl Iterator<Item = &'l str>,
    m: &mut ComputeBudget,
) -> VecDeque<(&'l str, EnvRead)> {
    lines
        .take_while(|_| !spent_alloc(m, std::mem::size_of::<(&str, EnvRead)>()))
        .map(|line| (line, EnvRead::Kept))
        .collect()
}

/// Issue 109: a line whose `env -S` texts `env` may split otherwise than
/// `dev` does, read again as `env` reads them, and the reading that must
/// follow (`env_texts`). Every line was read `dev`'s way first and its hits
/// recorded, so this only adds hits and asks, and spends only what that left
/// of the budget.
#[allow(clippy::too_many_arguments)]
fn check_env_text(
    line: &str,
    env: EnvRead,
    start: &std::path::Path,
    facts: &deny::CallFacts<'_>,
    s: &deny::Sensitive,
    m: &mut ComputeBudget,
    out: &mut Vec<PartResult>,
    changes_dir: Option<&mut bool>,
) -> Result<Option<EnvRead>, Exhausted> {
    let literal = !facts.hooks.read_in_full;
    let a = deny::analyze_line(line, start, facts.home, s, literal, env, m);
    note_unread(&a, out, m)?;
    if !a.overflow {
        record(deny::hard_deny(facts, &a, s, m), out, m)?;
    }
    if let Some(c) = changes_dir
        && !*c
    {
        *c = shell::changes_dir(&a.units, m);
    }
    finish(m)?;
    Ok(a.env_next)
}

/// Records what `dev` left unread in a text, if anything.
fn note_unread(
    a: &deny::Analysis,
    out: &mut Vec<PartResult>,
    m: &mut ComputeBudget,
) -> Result<(), Exhausted> {
    // §2: "Exhausted asks everywhere, as on `dev` for … K9": `dev`'s
    // M1-18 K1 fail-closed reading of an unbounded unknown wrapper
    // (P5 round 4)
    if a.unbounded_unknown_dangerous && !m.is_exhausted() {
        push_part(
            out,
            PartId::WholeCall,
            PartOutcome::Exhausted(ExhaustReason::ComputeBudget),
            m,
        )?;
    }
    // §1 step 1, §8: more uses or paths than `dev` takes on is "too
    // large", as on `dev` (integrated review 1, finding 2); an
    // expansion it couldn't bound is not, and keeps the raw text
    if a.structural && !m.is_exhausted() {
        push_part(
            out,
            PartId::WholeCall,
            PartOutcome::TooLarge(crate::policy::model::Cap::Uses),
            m,
        )?;
    }
    // M1-57 round 3 (review round 2, finding 3; §8, fail closed): any
    // other analysis `dev` couldn't finish (a line over `MAX_BYTES`,
    // more units than `MAX_UNITS`, a unit with more words than
    // `MAX_USES`) left the rest of the line unread, and with it every
    // hit `dev` would find there: Exhausted, which asks everywhere. (A
    // brace expansion over the limit no longer ends the reading.)
    if a.overflow && !a.structural && !m.is_exhausted() {
        push_part(
            out,
            PartId::WholeCall,
            PartOutcome::Exhausted(ExhaustReason::ComputeBudget),
            m,
        )?;
    }
    Ok(())
}

/// The pass as it was before issue 109. `checked`: the raw texts' analyses
/// that ran to the end, for the P1 pass and [`check_env_text`]; `texts`: the
/// text of each.
#[allow(clippy::too_many_arguments)]
fn check_as_before<'l>(
    lines: &'l [String],
    units: &[BestEffortUnit],
    start: &std::path::Path,
    facts: &deny::CallFacts<'_>,
    s: &deny::Sensitive,
    m: &mut ComputeBudget,
    out: &mut Vec<PartResult>,
    mut changes_dir: Option<&mut bool>,
    checked: &mut Vec<std::rc::Rc<deny::Analysis>>,
    texts: &mut Vec<&'l str>,
) -> Result<(), Exhausted> {
    let home = facts.home;
    // D-212 (M1-52 round 21): `dev` reads a `~` with quoting near it both
    // ways only on a call not read in full
    let literal = !facts.hooks.read_in_full;
    for line in lines {
        if m.is_exhausted() {
            break;
        }
        let a = deny::analyze_line_kept(line, start, home, s, literal, m);
        note_unread(&a, out, m)?;
        // (an analysis bigger than `dev` takes on comes back with its raw
        // text only, `analyze_line_kept`)
        let ids = deny::hard_deny(facts, &a, s, m);
        record(ids, out, m)?;
        // D-218: a unit of the text that changes directory; a text left
        // without units (an expansion `dev` couldn't bound) is read raw
        if let Some(c) = changes_dir.as_deref_mut()
            && !*c
        {
            *c = if a.units.is_empty() {
                a.units_change_dir || shell::raw_changes_dir(line, m)
            } else {
                shell::changes_dir(&a.units, m)
            };
        }
        // (an overflowing analysis was replaced above, with no units)
        if !m.is_exhausted() && !a.units.is_empty() {
            checked.push(a);
            texts.push(line);
        }
    }
    if !units.is_empty() && !m.is_exhausted() {
        let seen = RawUnits::of(checked, m);
        // charged as it grows, before the memory is taken (§8; issue 48): the
        // units a raw text covers take no room
        let mut conv = vec![];
        for u in units.iter().take(shell::MAX_UNITS + 1) {
            let Some(c) = convert(u, literal, m) else {
                return finish(m);
            };
            if seen.covers(&c, m) {
                continue;
            }
            if grow(&mut conv, m) {
                return finish(m);
            }
            conv.push(c);
        }
        if conv.is_empty() {
            return finish(m);
        }
        let a = deny::analyze_units(conv, start, home, Words::All, m);
        // D-218, on the tolerant lexer's units too
        if let Some(c) = changes_dir
            && !*c
        {
            *c = shell::changes_dir(&a.units, m);
        }
        if !a.overflow {
            let ids = deny::hard_deny(facts, &a, s, m);
            record(ids, out, m)?;
        } else if !m.is_exhausted() {
            // round 3 (fail closed, as above): P1's units `dev` couldn't
            // read are too large when structural, Exhausted otherwise
            let outcome = if a.structural {
                PartOutcome::TooLarge(crate::policy::model::Cap::Uses)
            } else {
                PartOutcome::Exhausted(ExhaustReason::ComputeBudget)
            };
            push_part(out, PartId::WholeCall, outcome, m)?;
        }
    }
    finish(m)
}

/// M1-67 (issue 29): the hard denies of a call that spent its budget, on the
/// reserve `m` set aside from that budget (§1 step 2 before step 5, §8), so
/// a line whose own words cost too much (one `-e…` word of 4 KB holds 64
/// values of up to 4 KB) doesn't lose the `sudo` or `rm -rf /` beside it.
///
/// What finds the most for the least runs first, each step on a share of
/// the reserve that the steps before it can't spend (`HARD_DENY_RESERVE`):
/// 1. the commands of P1's tolerant units, which are lexed already (a nested
///    script's too), without reading a word as a path or following a `cd`;
/// 2. the same for each text as `dev` lexes it;
/// 3. those commands again, each where the text's `cd`s leave it;
/// 4. each raw text, whatever `dev` made of it;
/// 5. each text's words read as paths, but not the values inside a
///    short-option cluster: those that name the same path wherever the
///    command runs;
/// 6. the same words, each where step 3 found its command;
/// 7. on what the others leave of theirs, each text's commands and words
///    again with `env -S` read as `env` does (issue 109).
///
/// Steps 3 and 6 cost the commands (or words) times the folders the line
/// changes to, and no share covers every such line; the others' cost grows
/// with the line alone, so what doesn't depend on a `cd` is never lost to
/// one.
///
/// Only hits are recorded, and only those found before a step's share ran
/// out (`deny::Hits`): the call is Exhausted already, so whatever is left
/// unread asks. The words read before `dev` gives up on their number count.
#[allow(clippy::too_many_arguments)]
pub(super) fn check_on_reserve<S: AsRef<str>>(
    lines: &[S],
    units: &[BestEffortUnit],
    start_cwd: &[u8],
    kind: ToolKind,
    protected: &ProtectedSet,
    hooks: &Hooks,
    m: &mut ComputeBudget,
    out: &mut Vec<PartResult>,
) {
    let shares = &HARD_DENY_RESERVE;
    check_in_steps(
        shares, lines, units, start_cwd, kind, protected, hooks, m, out,
    );
}

/// [`check_on_reserve`] with the steps' `shares` as given.
#[allow(clippy::too_many_arguments)]
fn check_in_steps<S: AsRef<str>>(
    shares: &[(u64, usize); 6],
    lines: &[S],
    units: &[BestEffortUnit],
    start_cwd: &[u8],
    kind: ToolKind,
    protected: &ProtectedSet,
    hooks: &Hooks,
    m: &mut ComputeBudget,
    out: &mut Vec<PartResult>,
) {
    let home = path_of(&protected.home);
    let cwd = path_of(&protected.cwd);
    let start = path_of(start_cwd);
    let s = deny::Sensitive::new(protected, m);
    let facts = deny::CallFacts {
        kind,
        cwd: &cwd,
        home: &home,
        search: None,
        hooks,
    };
    let literal = !hooks.read_in_full;
    // A later step has a budget of its own, so it would trust whatever an
    // earlier one left: what was read only in part, its share spent, is
    // never kept.
    if m.is_exhausted() {
        return;
    }
    let mut steps = Steps { m, shares };
    // each text's commands, as the steps so far left them
    let mut read: Vec<deny::Analysis> = vec![];

    steps.run(|m| {
        let mut conv = vec![];
        for u in units.iter().take(shell::MAX_UNITS + 1) {
            let Some(c) = convert(u, literal, m) else {
                return finish(m);
            };
            if grow(&mut conv, m) {
                return finish(m);
            }
            conv.push(c);
        }
        let a = deny::analyze_units(conv, &start, &home, Words::Skip, m);
        if a.overflow {
            return finish(m);
        }
        record(deny::hard_deny(&facts, &a, &s, m), out, m)
    });
    steps.run(|m| {
        for line in lines {
            // (an unknown wrapper's words only ever ask: not read here)
            let a = deny::lex_line(line.as_ref(), &start, None, literal, m);
            if m.is_exhausted() {
                return finish(m);
            }
            if a.overflow {
                continue;
            }
            if grow(&mut read, m) {
                return finish(m);
            }
            let a = deny::read_again(a, &home, literal, Reading::Commands, m);
            let ids = deny::hard_deny(&facts, &a, &s, m);
            read.push(a);
            record(ids, out, m)?;
        }
        finish(m)
    });
    steps.run(|m| {
        for a in &mut read {
            let units = std::mem::take(a);
            *a = deny::read_again(units, &home, literal, Reading::CommandsInPlace, m);
            if m.is_exhausted() {
                a.unit_cwd.clear();
                return finish(m);
            }
            record(deny::hard_deny(&facts, a, &s, m), out, m)?;
        }
        finish(m)
    });
    steps.run(|m| {
        let mut raw = vec![];
        for line in lines {
            if grow(&mut raw, m) {
                return finish(m);
            }
            raw.push(shell::own(line.as_ref(), m));
        }
        let a = deny::raw_only(raw, &start);
        record(deny::hard_deny(&facts, &a, &s, m), out, m)
    });
    steps.run(|m| {
        for a in &mut read {
            let (placed, unit_cwd) = (a.is_placed(), std::mem::take(&mut a.unit_cwd));
            let units = std::mem::take(a);
            *a = deny::read_again(units, &home, literal, Reading::Words, m);
            let ids = deny::hard_deny(&facts, a, &s, m);
            // (left as step 3 did, for step 6)
            a.fixed_cwd = !placed;
            a.unit_cwd = unit_cwd;
            record(ids, out, m)?;
        }
        finish(m)
    });
    steps.run(|m| {
        for a in std::mem::take(&mut read) {
            if !a.is_placed() {
                continue;
            }
            let a = deny::read_again(a, &home, literal, Reading::WordsInPlace, m);
            record(deny::hard_deny(&facts, &a, &s, m), out, m)?;
        }
        finish(m)
    });
    // (its share is what the others leave)
    steps.run(|m| {
        let mut texts = env_texts(lines.iter().map(AsRef::as_ref), m);
        while let Some((line, env)) = texts.pop_front() {
            let mut a = deny::lex_line_as(line, &start, None, literal, env, m);
            if a.overflow {
                continue;
            }
            for r in [Reading::Commands, Reading::Words] {
                finish(m)?;
                a = deny::read_again(a, &home, literal, r, m);
                record(deny::hard_deny(&facts, &a, &s, m), out, m)?;
            }
            texts.extend(a.env_next.map(|env| (line, env)));
        }
        finish(m)
    });
}

/// The reserve, spent step by step (`HARD_DENY_RESERVE`).
struct Steps<'a> {
    m: &'a mut ComputeBudget,
    /// The shares of the steps still to run.
    shares: &'a [(u64, usize)],
}

impl Steps<'_> {
    /// Runs the next step on what is left but the later steps' shares, and
    /// charges what it spent. Its error is its share's exhaustion, which the
    /// call has already.
    fn run(&mut self, step: impl FnOnce(&mut ComputeBudget) -> Result<(), Exhausted>) {
        self.shares = self.shares.get(1..).unwrap_or_default();
        let units = self
            .m
            .remaining_units()
            .saturating_sub(self.shares.iter().map(|s| s.0).sum());
        let alloc = self
            .m
            .remaining_alloc_bytes()
            .saturating_sub(self.shares.iter().map(|s| s.1).sum());
        let mut share = ComputeBudget::new(units, alloc);
        let _ = step(&mut share);
        let _ = self.m.charge(units - share.remaining_units());
        let _ = self.m.charge_alloc(alloc - share.remaining_alloc_bytes());
    }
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
    let hooks = Hooks::default();
    let facts = deny::CallFacts {
        kind,
        cwd: &cwd,
        home: &home,
        search: Some((roots, glob, recursive)),
        hooks: &hooks,
    };
    let a = deny::analyze_search(roots, glob, &cwd, &home, m);
    let ids = deny::hard_deny(&facts, &a, &s, m);
    record(ids, out, m)?;
    // The rest of `dev`'s reading of a search glob, which round 1's search
    // hook carried and round 3 dropped (P5 round 4):
    // - more variants than `dev` reads (`unbounded`): Ask everywhere, as on
    //   `dev` (§2 "Exhausted asks everywhere, as on `dev` for unbounded
    //   globs");
    // - a glob whose expansions may leave every root, or whose reach can't
    //   be read (`GlobEscape::leaves`): Unread (D-100);
    // - a glob that can reach a credential store that asks: a Store hit
    //   (§1's store-probe exception, as `dev`'s `ask_search_glob_hit`).
    let part = PartId::Filter { unit: None };
    let unbounded = a.glob_search.as_ref().is_some_and(|g| g.1)
        || a.glob_escape.as_ref().is_some_and(|e| e.unbounded);
    if m.is_exhausted() {
        return finish(m);
    }
    if unbounded {
        push_part(
            out,
            part.clone(),
            PartOutcome::Exhausted(ExhaustReason::ComputeBudget),
            m,
        )?;
        return finish(m);
    }
    if a.glob_escape.as_ref().is_some_and(deny::GlobEscape::leaves) {
        push_part(
            out,
            part.clone(),
            PartOutcome::Unread(UnreadReason::UnsupportedFilterForm),
            m,
        )?;
    }
    if let Some(family) = s.ask_search_glob_hit(&a.search_roots, glob, a.glob_search.as_ref(), m)
        && !m.is_exhausted()
    {
        push_part(
            out,
            part.clone(),
            PartOutcome::StoreHit(Hit {
                hard_deny_id: None,
                source: HitSource::BestEffort,
                matched: HitMatch::StoreFamily { family },
                part,
            }),
            m,
        )?;
    }
    finish(m)
}

/// Records one part, charged (§8).
fn push_part(
    out: &mut Vec<PartResult>,
    part: PartId,
    outcome: PartOutcome,
    m: &mut ComputeBudget,
) -> Result<(), Exhausted> {
    push_charged(out, PartResult { part, outcome }, m)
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
    check_picked_paths(&picked, kind, protected, m, out)
}

/// [`check_path_strings`] for values the caller already read as paths, so
/// `path_like`'s whitespace rule doesn't drop them: the paths an MCP call's
/// `file:` URIs name, and its `$HOME`, `${HOME}` and `~/` values with a
/// space, expanded (M1 gate round 3, finding 4). An empty value, or one
/// with a NUL, names no file.
pub(super) fn check_path_values(
    values: &[&str],
    kind: ToolKind,
    protected: &ProtectedSet,
    m: &mut ComputeBudget,
    out: &mut Vec<PartResult>,
) -> Result<(), Exhausted> {
    if m.is_exhausted() {
        return Err(exhausted(m));
    }
    let picked: Vec<&str> = values
        .iter()
        .copied()
        .filter(|s| !spent(m, s.len()) && !s.is_empty() && !s.contains('\0'))
        .collect();
    check_picked_paths(&picked, kind, protected, m, out)
}

fn check_picked_paths(
    picked: &[&str],
    kind: ToolKind,
    protected: &ProtectedSet,
    m: &mut ComputeBudget,
    out: &mut Vec<PartResult>,
) -> Result<(), Exhausted> {
    if picked.is_empty() {
        return finish(m);
    }
    let home = path_of(&protected.home);
    let cwd = path_of(&protected.cwd);
    let s = deny::Sensitive::new(protected, m);
    let hooks = Hooks::default();
    let facts = deny::CallFacts {
        kind,
        cwd: &cwd,
        home: &home,
        search: None,
        hooks: &hooks,
    };
    let a = deny::analyze_path_strings(picked, kind, &cwd, &home, m);
    let ids = deny::hard_deny(&facts, &a, &s, m);
    record(ids, out, m)?;
    finish(m)
}

/// `dev`'s `path_like` (for callers that pick MCP strings).
pub(super) fn path_like(s: &str) -> bool {
    deny::path_like(s)
}
