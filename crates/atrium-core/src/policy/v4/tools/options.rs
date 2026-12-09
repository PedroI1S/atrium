//! D-230/D-231: reading the options of the tools with a closed option list
//! (`policy::tools::MODELED_OPTIONS`, and `git`'s global options and its
//! `diff` and `push` subcommands). One reader, used by P3 (an unlisted
//! option makes the unit Unread; the options found drive the tree readers),
//! by P2 (the value of an option, attached or `=`-joined, is resolved with
//! the access its kind says) and by `dev` (known writers, `force_push`), so
//! they agree (M1-59 rounds 2 and 3; D-231: "one reader per tool").
//!
//! Every word is read once, charged first (§8). A word that is the value of
//! the option before it is not read as an option (`diff -x --no-dereference`
//! excludes a pattern), and a `--` ends the options. The tool is found by
//! its command word's base name, ASCII-case-insensitively (D-231), with no
//! allocation, so a tool without a list costs one comparison per name.

use crate::policy::model::{ComputeBudget, Exhausted};
use crate::policy::tools::{
    self, GIT_DIFF_OPTIONS, GIT_GLOBAL_OPTIONS, GIT_PUSH_OPTIONS, ModeledOpt, ModeledOptions,
    OptArg, OptValue,
};

/// Which lists read a unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Lists {
    /// One of `MODELED_OPTIONS`.
    Tool(&'static ModeledOptions),
    /// `git`: its global options, then its subcommand's list, if any.
    Git,
}

/// The lists of the command word `argv0` (its base name, matched
/// ASCII-case-insensitively: D-231). No allocation; the comparisons are
/// charged first.
pub(crate) fn lists_of(
    argv0: &[u8],
    budget: &mut ComputeBudget,
) -> Result<Option<Lists>, Exhausted> {
    let base = argv0.rsplit(|&b| b == b'/').next().unwrap_or(argv0);
    let names: usize = tools::MODELED_OPTIONS.iter().map(|m| m.names.len()).sum();
    budget.charge((argv0.len() as u64 + 1).saturating_mul(names as u64 + 2))?;
    if base.eq_ignore_ascii_case(b"git") {
        return Ok(Some(Lists::Git));
    }
    Ok(tools::MODELED_OPTIONS
        .iter()
        .find(|m| {
            m.names
                .iter()
                .any(|n| base.eq_ignore_ascii_case(n.as_bytes()))
        })
        .map(Lists::Tool))
}

/// How one argv word reads under D-230.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WordRead {
    /// The command word, or `git`'s subcommand.
    Command,
    /// An operand (`-` included), or a word after `--`.
    Operand,
    /// `--`.
    EndOfOptions,
    /// One or more listed options; `attached` is the value inside this word,
    /// as `(byte offset, kind)`, when there is one.
    Options { attached: Option<(usize, OptValue)> },
    /// The value of the option in the word before (or, in a key bundle, of
    /// one of its letters).
    Value(OptValue),
    /// An unlisted option (or one with an unlisted letter), a value given to
    /// an option that takes none, or a non-UTF-8 option word.
    Unknown,
    /// A word of a `git` subcommand without an option list: not read.
    Unmodeled,
}

/// One token read as options.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TokenRead {
    Operand,
    EndOfOptions,
    /// Listed options. `attached`: the value inside the token; `next`: the
    /// following word is a value of this kind; `unsupported`: a listed
    /// option whose effect is not followed (`OptArg::Unread`,
    /// `OptArg::UnreadValue`).
    Options {
        attached: Option<(usize, OptValue)>,
        next: Option<OptValue>,
        unsupported: bool,
    },
    /// An unlisted option, or a cluster with an unlisted letter: the
    /// letters after it may be its value, so they are not read (§1).
    Unknown,
}

/// Finds the listed long option `name` (exactly, or as a unique prefix
/// when the list allows abbreviations).
fn find_long(spec: &'static ModeledOptions, name: &str) -> Option<&'static ModeledOpt> {
    if name.is_empty() {
        return None;
    }
    if let Some(o) = spec.opts.iter().find(|o| o.long == Some(name)) {
        return Some(o);
    }
    if !spec.long_prefixes {
        return None;
    }
    let mut found = None;
    for o in spec.opts {
        if o.long.is_some_and(|l| l.starts_with(name)) {
            if found.is_some() {
                return None;
            }
            found = Some(o);
        }
    }
    found
}

fn find_short(spec: &'static ModeledOptions, c: char) -> Option<&'static ModeledOpt> {
    spec.opts.iter().find(|o| o.short == Some(c))
}

/// Reads one token under `spec`, calling `seen` with each listed option
/// it holds. The scan is charged first: the token's length times the
/// list's length, once.
pub(crate) fn read_token(
    spec: &'static ModeledOptions,
    tok: &[u8],
    seen: &mut dyn FnMut(&'static ModeledOpt),
    budget: &mut ComputeBudget,
) -> Result<TokenRead, Exhausted> {
    budget.charge((tok.len().max(1) as u64).saturating_mul(spec.opts.len() as u64 + 1))?;
    if tok == b"--" {
        return Ok(TokenRead::EndOfOptions);
    }
    if !tok.starts_with(b"-") || tok == b"-" {
        return Ok(TokenRead::Operand);
    }
    let Ok(s) = std::str::from_utf8(tok) else {
        return Ok(TokenRead::Unknown);
    };
    let plain = |attached, next, unsupported| TokenRead::Options {
        attached,
        next,
        unsupported,
    };
    if let Some(rest) = s.strip_prefix("--") {
        let (name, eq) = match rest.find('=') {
            Some(i) => (&rest[..i], Some(i)),
            None => (rest, None),
        };
        let Some(o) = find_long(spec, name) else {
            return Ok(TokenRead::Unknown);
        };
        seen(o);
        let at = eq.map(|i| 2 + i + 1);
        return Ok(match (o.arg, at) {
            (OptArg::Bool | OptArg::Unread, Some(_)) => TokenRead::Unknown,
            (OptArg::Bool, None) => plain(None, None, false),
            (OptArg::Unread, None) => plain(None, None, true),
            (OptArg::Required(v) | OptArg::Optional(v), Some(at)) => {
                plain(Some((at, v)), None, false)
            }
            (OptArg::UnreadValue(v), Some(at)) => plain(Some((at, v)), None, true),
            (OptArg::Required(v), None) => plain(None, Some(v), false),
            (OptArg::UnreadValue(v), None) => plain(None, Some(v), true),
            (OptArg::Optional(_), None) => plain(None, None, false),
        });
    }
    // a short option, or a cluster of them
    let body = &s[1..];
    let mut unsupported = false;
    for (i, c) in body.char_indices() {
        let Some(o) = find_short(spec, c) else {
            return Ok(TokenRead::Unknown);
        };
        seen(o);
        let rest_at = 1 + i + c.len_utf8();
        let has_rest = rest_at < tok.len();
        match o.arg {
            OptArg::Bool | OptArg::Unread => {
                unsupported |= o.arg == OptArg::Unread;
                if !spec.clusters && has_rest {
                    return Ok(TokenRead::Unknown);
                }
            }
            // `tree`: the value is a following word (`read_words` queues
            // one per value letter), and the letters after are options; a
            // value letter before the last is Unread (round 4, finding 1)
            OptArg::Required(_) | OptArg::UnreadValue(_) if spec.values_follow => {
                unsupported |= has_rest || matches!(o.arg, OptArg::UnreadValue(_));
            }
            OptArg::Optional(_) if spec.values_follow => return Ok(TokenRead::Unknown),
            OptArg::Required(v) | OptArg::UnreadValue(v) => {
                return Ok(plain(
                    has_rest.then_some((rest_at, v)),
                    (!has_rest).then_some(v),
                    unsupported || matches!(o.arg, OptArg::UnreadValue(_)),
                ));
            }
            OptArg::Optional(v) => {
                return Ok(plain(has_rest.then_some((rest_at, v)), None, unsupported));
            }
        }
    }
    Ok(plain(None, None, unsupported))
}

/// What D-230's reading found in one unit.
#[derive(Debug, Default)]
pub(crate) struct UnitOptions {
    /// Each argv word's reading, and the list it was read under.
    pub(crate) words: Vec<(WordRead, Option<&'static ModeledOptions>)>,
    /// The listed options found, in order.
    pub(crate) seen: Vec<&'static ModeledOpt>,
    /// The first word that is an unlisted option (or otherwise unreadable).
    pub(crate) unknown: Option<usize>,
    /// The first word holding a listed option whose effect is not followed.
    pub(crate) unsupported: Option<usize>,
    /// The first word holding a base-folder option (`tar -C`, `git -C`).
    pub(crate) base_dir: Option<usize>,
    /// For `git`: the subcommand's index.
    pub(crate) git_sub: Option<usize>,
}

impl UnitOptions {
    /// Whether any option found is one of `flags` (`-x`, `--name`).
    pub(crate) fn has_any(&self, flags: &[&str]) -> bool {
        self.seen.iter().any(|o| flags.iter().any(|f| o.is(f)))
    }

    /// Whether the options found write (`dev`'s known writers; M1-59 round
    /// 2, finding 4, and round 3, finding 7): an option whose value is
    /// written (`sort -o`, `cp -t`, `git diff --output`, `tree -o`), or a
    /// mode that writes the archive (`tar -c`, `tar --delete`).
    pub(crate) fn writes(&self, spec: Option<&ModeledOptions>) -> bool {
        self.seen.iter().any(|o| {
            matches!(
                o.arg,
                OptArg::Required(OptValue::Write | OptValue::Dest)
                    | OptArg::Optional(OptValue::Write | OptValue::Dest)
                    | OptArg::UnreadValue(OptValue::Write | OptValue::Dest)
            )
        }) || spec.is_some_and(|s| self.has_any(s.creates))
    }
}

/// Reads the words `argv[from..to]` under `spec` into `out`.
fn read_words(
    spec: &'static ModeledOptions,
    argv: &[&[u8]],
    from: usize,
    to: usize,
    stop_at_operand: bool,
    out: &mut UnitOptions,
    budget: &mut ComputeBudget,
) -> Result<Option<usize>, Exhausted> {
    let mut pending: std::collections::VecDeque<OptValue> = std::collections::VecDeque::new();
    let mut after_dd = false;
    let mut i = from;
    // an old-style key bundle (`tar cfC - sub x`)
    if spec.key_bundle
        && let Some(first) = argv.get(from)
        && !first.is_empty()
        && !first.starts_with(b"-")
        && from < to
    {
        budget.charge((first.len() as u64).saturating_mul(spec.opts.len() as u64 + 1))?;
        let mut ok = true;
        if let Ok(s) = std::str::from_utf8(first) {
            for c in s.chars() {
                let Some(o) = find_short(spec, c) else {
                    ok = false;
                    break;
                };
                budget.charge_alloc(
                    std::mem::size_of::<OptValue>() + std::mem::size_of::<&ModeledOpt>(),
                )?;
                out.seen.push(o);
                match o.arg {
                    OptArg::Required(v) => pending.push_back(v),
                    OptArg::UnreadValue(v) => {
                        pending.push_back(v);
                        out.unsupported.get_or_insert(from);
                    }
                    OptArg::Unread => {
                        out.unsupported.get_or_insert(from);
                    }
                    OptArg::Bool | OptArg::Optional(_) => {}
                }
                if matches!(o.arg, OptArg::Required(OptValue::BaseDir)) {
                    out.base_dir.get_or_insert(from);
                }
            }
        } else {
            ok = false;
        }
        out.words[from].0 = if ok {
            WordRead::Options { attached: None }
        } else {
            out.unknown.get_or_insert(from);
            WordRead::Unknown
        };
        out.words[from].1 = Some(spec);
        i += 1;
    }
    while i < to {
        let tok = argv[i];
        out.words[i].1 = Some(spec);
        if let Some(v) = pending.pop_front() {
            budget.charge(1)?;
            if v == OptValue::ReadWrite && remote_archive(tok, budget)? {
                out.unsupported.get_or_insert(i);
            }
            out.words[i].0 = WordRead::Value(v);
            i += 1;
            continue;
        }
        if after_dd {
            out.words[i].0 = WordRead::Operand;
            i += 1;
            continue;
        }
        // at most one option per byte: their slots, and (`values_follow`)
        // as many queued values, charged first
        budget.charge_alloc(
            tok.len().max(1)
                * (std::mem::size_of::<&ModeledOpt>() + std::mem::size_of::<OptValue>()),
        )?;
        let before = out.seen.len();
        let seen = &mut out.seen;
        let read = read_token(spec, tok, &mut |o| seen.push(o), budget)?;
        match read {
            TokenRead::Operand => {
                out.words[i].0 = WordRead::Operand;
                if stop_at_operand {
                    return Ok(Some(i));
                }
            }
            TokenRead::EndOfOptions => {
                out.words[i].0 = WordRead::EndOfOptions;
                after_dd = true;
                if stop_at_operand {
                    // `git -- …`: no subcommand
                    return Ok(None);
                }
            }
            TokenRead::Unknown => {
                out.words[i].0 = WordRead::Unknown;
                out.unknown.get_or_insert(i);
            }
            TokenRead::Options {
                attached,
                next,
                unsupported,
            } => {
                out.words[i].0 = WordRead::Options { attached };
                if unsupported {
                    out.unsupported.get_or_insert(i);
                }
                if matches!(attached, Some((_, OptValue::BaseDir)))
                    || next == Some(OptValue::BaseDir)
                {
                    out.base_dir.get_or_insert(i);
                }
                if spec.values_follow && !tok.starts_with(b"--") {
                    // `tree -Lo 1 out`: each value letter takes the next
                    // word, in order (round 4, finding 1)
                    budget.charge(tok.len() as u64 + 1)?;
                    for o in &out.seen[before..] {
                        if let OptArg::Required(v) | OptArg::UnreadValue(v) = o.arg {
                            if v == OptValue::BaseDir {
                                out.base_dir.get_or_insert(i);
                            }
                            pending.push_back(v);
                        }
                    }
                } else if let Some(v) = next {
                    pending.push_back(v);
                }
                // GNU tar reads an archive `host:file` (a `:` before any
                // `/`) as remote, and runs `rsh` for it (round 4 audit)
                if let Some((at, OptValue::ReadWrite)) = attached
                    && remote_archive(&tok[at.min(tok.len())..], budget)?
                {
                    out.unsupported.get_or_insert(i);
                }
            }
        }
        i += 1;
    }
    Ok(None)
}

/// Whether the archive name `v` is GNU tar's remote form `host:file` (a
/// `:` before any `/`; `--force-local` is not listed).
fn remote_archive(v: &[u8], budget: &mut ComputeBudget) -> Result<bool, Exhausted> {
    budget.charge(v.len() as u64 + 1)?;
    Ok(v.iter()
        .position(|&b| b == b':')
        .is_some_and(|c| !v[..c].contains(&b'/')))
}

/// Reads `argv` (the command word first) under `lists`.
pub(crate) fn read_unit(
    argv: &[&[u8]],
    lists: Lists,
    budget: &mut ComputeBudget,
) -> Result<UnitOptions, Exhausted> {
    budget.charge(argv.len() as u64 + 1)?;
    budget.charge_alloc(
        argv.len()
            .saturating_mul(std::mem::size_of::<(WordRead, Option<&ModeledOptions>)>()),
    )?;
    let mut out = UnitOptions {
        words: vec![(WordRead::Unmodeled, None); argv.len()],
        ..UnitOptions::default()
    };
    if let Some(first) = out.words.first_mut() {
        first.0 = WordRead::Command;
    }
    let Lists::Tool(spec) = lists else {
        // git: the global options, the subcommand, then its own list
        let sub = read_words(
            &GIT_GLOBAL_OPTIONS,
            argv,
            1,
            argv.len(),
            true,
            &mut out,
            budget,
        )?;
        out.git_sub = sub;
        if let Some(at) = sub {
            out.words[at] = (WordRead::Command, None);
            budget.charge(argv[at].len() as u64 + 1)?;
            // matched as the program names are (D-231): reading more words
            // never reads fewer
            let sub_spec = if argv[at].eq_ignore_ascii_case(b"diff") {
                Some(&GIT_DIFF_OPTIONS)
            } else if argv[at].eq_ignore_ascii_case(b"push") {
                Some(&GIT_PUSH_OPTIONS)
            } else {
                None
            };
            if let Some(s) = sub_spec {
                read_words(s, argv, at + 1, argv.len(), false, &mut out, budget)?;
            }
        }
        return Ok(out);
    };
    read_words(spec, argv, 1, argv.len(), false, &mut out, budget)?;
    Ok(out)
}

/// D-230's reading of a unit's argv for P2: `None` for a tool without a
/// list (no allocation then).
pub(crate) fn read_words_of(
    argv: &[crate::policy::model::Word],
    budget: &mut ComputeBudget,
) -> Result<Option<UnitOptions>, Exhausted> {
    let Some(first) = argv.first() else {
        return Ok(None);
    };
    let Some(lists) = lists_of(first.literal_bytes(), budget)? else {
        return Ok(None);
    };
    budget.charge(argv.len() as u64 + 1)?;
    budget.charge_alloc(argv.len() * std::mem::size_of::<&[u8]>())?;
    let words: Vec<&[u8]> = argv.iter().map(|w| w.literal_bytes()).collect();
    read_unit(&words, lists, budget).map(Some)
}

/// The access a value of kind `v` is resolved with (§5): read, written, or
/// both; a base folder is read (the unit is Unread for it anyway). `None`
/// for a value that is not a path.
pub(crate) fn value_access(v: OptValue) -> Option<crate::policy::model::AccessMode> {
    use crate::policy::model::AccessMode;
    match v {
        OptValue::Text => None,
        OptValue::Read | OptValue::BaseDir => Some(AccessMode::Read),
        OptValue::Write | OptValue::Dest => Some(AccessMode::Write),
        OptValue::ReadWrite => Some(AccessMode::ReadWrite),
    }
}

/// `dev`'s reading of `argv` (as `dev` holds it), with the lists it was
/// read under: `None` for a tool without a list (no allocation then).
pub(crate) fn read_strings(
    argv: &[String],
    budget: &mut ComputeBudget,
) -> Result<Option<(UnitOptions, Lists)>, Exhausted> {
    let Some(first) = argv.first() else {
        return Ok(None);
    };
    let Some(lists) = lists_of(first.as_bytes(), budget)? else {
        return Ok(None);
    };
    budget.charge(argv.len() as u64 + 1)?;
    budget.charge_alloc(argv.len().saturating_mul(std::mem::size_of::<&[u8]>()))?;
    let words: Vec<&[u8]> = argv.iter().map(|s| s.as_bytes()).collect();
    Ok(Some((read_unit(&words, lists, budget)?, lists)))
}

/// Whether git's word `w` is `--output` (or an abbreviation of it from
/// `--out` on), which writes a file whatever the subcommand.
pub(crate) fn is_git_output_word(w: &[u8]) -> bool {
    let full = &tools::GIT_OUTPUT_FLAG.as_bytes()[2..];
    w.strip_prefix(b"--").is_some_and(|r| {
        let n = r.split(|&b| b == b'=').next().unwrap_or(r);
        n.len() >= 3 && full.starts_with(n)
    })
}

/// `dev`'s known writers (M1-59 round 2, finding 4; round 3, finding 7):
/// whether `argv` writes through its options ([`UnitOptions::writes`]),
/// or, for `git` with any subcommand, through `--output`.
pub(crate) fn writes_by_options(
    argv: &[String],
    budget: &mut ComputeBudget,
) -> Result<bool, Exhausted> {
    let Some((read, lists)) = read_strings(argv, budget)? else {
        return Ok(false);
    };
    match lists {
        Lists::Tool(spec) => Ok(read.writes(Some(spec))),
        Lists::Git => {
            budget.charge(argv.len() as u64 + 1)?;
            Ok(read.writes(None)
                || argv
                    .iter()
                    .skip(1)
                    .any(|w| is_git_output_word(w.as_bytes())))
        }
    }
}

/// `dev`'s "might write" (`words::is_writer`) for a tool with a list: it
/// writes through its options, or an unlisted option may (D-231: one
/// reader; this replaces `dev`'s own `sort -o`/`tree -o` match). `None`
/// for a tool without a list.
pub(crate) fn may_write_by_options(
    argv: &[String],
    budget: &mut ComputeBudget,
) -> Result<Option<bool>, Exhausted> {
    // git (and a tool without a list) keeps `dev`'s own answer
    let Some((read, Lists::Tool(spec))) = read_strings(argv, budget)? else {
        return Ok(None);
    };
    Ok(Some(read.writes(Some(spec)) || read.unknown.is_some()))
}
