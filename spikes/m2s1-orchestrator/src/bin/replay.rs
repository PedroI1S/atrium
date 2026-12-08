//! Replays the tool calls of real Claude Code orchestrator transcripts through
//! the real rev 4 `SessionGate` (question 3 of the M2S1-01 brief).
//!
//! `replay [--folder DIR] [--until ISO] [--exclude ID]... [--json OUT] FILE...`
//!
//! - Each FILE is a transcript (`~/.claude/projects/<project>/<session>.jsonl`
//!   or a `subagents/agent-*.jsonl` beside it).
//! - `--folder` is the thread folder the gate gets as its cwd (default: the
//!   main checkout, `/home/rodrigo/atrium`), as the move-in's orchestrator
//!   thread would have.
//! - Calls after `--until` are ignored (the spike's own session keeps
//!   writing to the transcript).
//!
//! Every call goes through `atrium_agents::claude::tool_check` (the adapter's
//! own mapping) and then through three gates: rev 4 `Normal`, rev 4 `Trusted`
//! and `FullAccess`. The S1 table's Normal and Trusted are derived from them
//! (see the report). Nothing is executed: the gate only resolves paths
//! (read-only `stat`/`canonicalize`).
//!
//! **Privacy.** The output holds only counts, rates and command *shapes*
//! (`lib::command_shape`: first word, a git/cargo subcommand, flag names).
//! No command line, path, file content or value is printed or written.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use atrium_agents::claude::tool_check;
use atrium_agents::{GateDecision, ToolGate};
use atrium_core::policy::SessionGate;
use atrium_protocol::agent::UnreadNotice;
use atrium_protocol::policy::{Preset, ToolSubject};
use m2s1_orchestrator_spike::{MemLedger, command_shape, gate};
use serde_json::{Value, json};

#[derive(Debug, Clone)]
struct Call {
    file: usize,
    at_ms: u64,
    name: String,
    input: Value,
    /// The transcript's `cwd` for the entry (the Bash tool's persisted cwd).
    cwd: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum V {
    Allow,
    Ask,
    AskUnread,
    AskExhausted,
    Deny,
}

fn v_of(d: &GateDecision, ledger: &MemLedger) -> V {
    match d {
        GateDecision::Allow => V::Allow,
        GateDecision::Deny { .. } => V::Deny,
        GateDecision::Ask { ticket } => {
            match ledger.binding(&ticket.request_id).and_then(|b| b.unread) {
                Some(UnreadNotice::Unread) => V::AskUnread,
                Some(UnreadNotice::Exhausted) => V::AskExhausted,
                None => V::Ask,
            }
        }
    }
}

fn is_ask(v: V) -> bool {
    matches!(v, V::Ask | V::AskUnread | V::AskExhausted)
}

/// `2026-12-07T21:09:05.710Z` → Unix ms (UTC, no leap seconds).
fn parse_ts(s: &str) -> Option<u64> {
    let b = s.as_bytes();
    if b.len() < 19 {
        return None;
    }
    let n = |r: std::ops::Range<usize>| s.get(r)?.parse::<i64>().ok();
    let (y, mo, d) = (n(0..4)?, n(5..7)?, n(8..10)?);
    let (h, mi, se) = (n(11..13)?, n(14..16)?, n(17..19)?);
    let ms = if b.get(19) == Some(&b'.') {
        let frac: String = s[20..].chars().take_while(|c| c.is_ascii_digit()).collect();
        let f = format!("{frac:0<3}");
        f[..3].parse::<i64>().ok()?
    } else {
        0
    };
    // days from civil (Howard Hinnant)
    let y2 = if mo <= 2 { y - 1 } else { y };
    let era = if y2 >= 0 { y2 } else { y2 - 399 } / 400;
    let yoe = y2 - era * 400;
    let mp = (mo + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    Some(((days * 86400 + h * 3600 + mi * 60 + se) * 1000 + ms) as u64)
}

struct Transcript {
    label: String,
    /// Every entry's timestamp (for active time).
    times: Vec<u64>,
}

fn load(path: &Path, idx: usize, until: Option<u64>, calls: &mut Vec<Call>) -> Transcript {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let mut seen = HashSet::new();
    let mut times = Vec::new();
    for line in text.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let Some(at) = v
            .get("timestamp")
            .and_then(Value::as_str)
            .and_then(parse_ts)
        else {
            continue;
        };
        if until.is_some_and(|u| at > u) {
            continue;
        }
        times.push(at);
        if v.get("type").and_then(Value::as_str) != Some("assistant") {
            continue;
        }
        let cwd = v
            .get("cwd")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let Some(blocks) = v.pointer("/message/content").and_then(Value::as_array) else {
            continue;
        };
        for b in blocks {
            if b.get("type").and_then(Value::as_str) != Some("tool_use") {
                continue;
            }
            let id = b.get("id").and_then(Value::as_str).unwrap_or("").to_owned();
            if !seen.insert(id) {
                continue;
            }
            calls.push(Call {
                file: idx,
                at_ms: at,
                name: b
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned(),
                input: b.get("input").cloned().unwrap_or(Value::Null),
                cwd: cwd.clone(),
            });
        }
    }
    times.sort_unstable();
    let label = if path.to_string_lossy().contains("/subagents/") {
        format!("subagent-{idx}")
    } else {
        format!("orchestrator-{idx}")
    };
    Transcript { label, times }
}

/// Active time: the sum of gaps between consecutive entries, each capped at
/// `cap_ms` (a long gap is the session waiting for a person or a worker).
fn active_ms(times: &[u64], cap_ms: u64) -> u64 {
    times.windows(2).map(|w| (w[1] - w[0]).min(cap_ms)).sum()
}

/// Splits sorted times into blocks separated by gaps of at least `gap_ms`.
fn blocks(times: &[u64], gap_ms: u64) -> Vec<(u64, u64)> {
    let mut out = Vec::new();
    let Some(&first) = times.first() else {
        return out;
    };
    let (mut start, mut last) = (first, first);
    for &t in &times[1..] {
        if t - last >= gap_ms {
            out.push((start, last));
            start = t;
        }
        last = t;
    }
    out.push((start, last));
    out
}

/// Syntactic labels for why a line may be outside rev 4's model. An
/// approximation: the gate's own reason is private to `atrium-core`.
fn unread_labels(line: &str) -> Vec<&'static str> {
    let mut l = Vec::new();
    let has = |p: &str| line.contains(p);
    if line.contains("<<") && !line.contains("<<<")
        || line.matches("<<").count() > line.matches("<<<").count()
    {
        l.push("here-document");
    }
    if has("<<<") {
        l.push("here-string");
    }
    if has("$(") || has("`") {
        l.push("command substitution");
    }
    let bytes = line.as_bytes();
    if bytes.windows(2).any(|w| {
        w[0] == b'$'
            && (w[1].is_ascii_alphabetic()
                || w[1] == b'{'
                || w[1] == b'_'
                || w[1].is_ascii_digit()
                || matches!(w[1], b'@' | b'*' | b'#' | b'?' | b'!' | b'$'))
    }) {
        l.push("parameter expansion ($VAR)");
    }
    let words: Vec<&str> = line
        .split(|c: char| c.is_whitespace() || matches!(c, ';' | '|' | '&' | '(' | ')'))
        .filter(|w| !w.is_empty())
        .collect();
    if words.iter().any(|w| {
        matches!(
            *w,
            "for" | "while" | "until" | "if" | "case" | "function" | "do" | "then"
        )
    }) || has("{ ")
        || has(" }")
    {
        l.push("loop or compound");
    }
    if line.trim_start().starts_with('(') || has("; (") || has("&& (") || has("|| (") {
        l.push("subshell");
    }
    let unit_starts: Vec<&str> = line
        .split(['\n', ';', '|', '&'])
        .filter_map(|u| u.split_whitespace().next())
        .collect();
    const RUNNERS: &[&str] = &[
        "awk", "gawk", "sed", "perl", "python", "python3", "node", "ruby", "xargs", "parallel",
        "eval", "source", ".", "npx",
    ];
    if unit_starts
        .iter()
        .any(|w| RUNNERS.contains(&w.rsplit('/').next().unwrap_or(w)))
        || has("-exec")
        || has("-execdir")
    {
        l.push("code runner or wrapper form");
    }
    const PROGRAMS: &[&str] = &["cargo", "pnpm", "npm", "make", "just", "rustup", "uv"];
    if unit_starts.iter().any(|w| {
        let b = w.rsplit('/').next().unwrap_or(w);
        PROGRAMS.contains(&b)
            || w.starts_with("./")
            || w.starts_with("scripts/")
            || w.ends_with(".sh")
            || w.ends_with(".py")
    }) {
        l.push("program (build, script)");
    }
    if words
        .iter()
        .any(|w| matches!(*w, "bash" | "sh" | "zsh" | "dash"))
    {
        l.push("nested shell");
    }
    if has("&>")
        || has("<&")
        || has(">|")
        || bytes
            .windows(2)
            .any(|w| (b'3'..=b'9').contains(&w[0]) && w[1] == b'>')
    {
        l.push("redirect outside the model");
    }
    let amp_alone = bytes.iter().enumerate().any(|(i, &c)| {
        c == b'&'
            && bytes.get(i + 1) != Some(&b'&')
            && (i == 0 || bytes[i - 1] != b'&')
            && bytes.get(i + 1) != Some(&b'>')
            && (i == 0 || bytes[i - 1] != b'>')
    });
    if amp_alone {
        l.push("background &");
    }
    if has(" #") || line.trim_start().starts_with('#') {
        l.push("comment");
    }
    if unit_starts.iter().any(|w| {
        let (name, _) = w.split_once('=').unwrap_or(("", ""));
        !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    }) {
        l.push("leading assignment");
    }
    if !line.is_ascii() {
        l.push("non-ASCII");
    }
    if line.contains('!') {
        l.push("! (history or negation)");
    }
    if line.contains("~")
        && !line
            .split_whitespace()
            .all(|w| !w.contains('~') || w.starts_with("~/") || w == "~")
    {
        l.push("~ inside a word");
    }
    if l.is_empty() {
        l.push("other (glob, quoting, tool form)");
    }
    l
}

/// Where a D-218 line changes directory, approximately.
fn d218_kind(line: &str) -> &'static str {
    if split_leading_cd(line).is_some() {
        return "leading `cd DIR &&`";
    }
    let units: Vec<&str> = line
        .split(['\n', ';', '|', '&', '(', ')', '`'])
        .map(str::trim)
        .collect();
    let cd_unit = units.iter().any(|u| {
        let w = u.split_whitespace().next().unwrap_or("");
        matches!(w, "cd" | "pushd" | "popd" | "chdir")
    });
    if cd_unit {
        if line.trim_start().starts_with("cd ") {
            "leading `cd` (other form)"
        } else {
            "`cd` later in the line"
        }
    } else if line.contains("--chdir") || line.contains("env -C") {
        "`env -C` / `--chdir`"
    } else {
        "text scan only (no `cd` unit; D-219)"
    }
}

/// `cd DIR && REST` with a simple DIR: (DIR, REST).
fn split_leading_cd(line: &str) -> Option<(&str, &str)> {
    let t = line.trim_start();
    let rest = t.strip_prefix("cd ")?;
    let (dir, tail) = rest.split_once("&&")?;
    let dir = dir.trim();
    if dir.is_empty()
        || !dir
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '.' | '_' | '-' | '~'))
    {
        return None;
    }
    Some((dir, tail.trim()))
}

fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    // nearest-rank
    let rank = ((p / 100.0) * sorted.len() as f64).ceil().max(1.0) as usize;
    sorted[rank.min(sorted.len()) - 1]
}

fn median(sorted: &[f64]) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let n = sorted.len();
    if n % 2 == 1 {
        sorted[n / 2]
    } else {
        (sorted[n / 2 - 1] + sorted[n / 2]) / 2.0
    }
}

struct Gates {
    normal: Arc<SessionGate>,
    trusted: Arc<SessionGate>,
    full: Arc<SessionGate>,
    l_normal: Arc<MemLedger>,
    l_trusted: Arc<MemLedger>,
    l_full: Arc<MemLedger>,
}

fn gates(folder: &Path, home: &Path) -> Gates {
    let (l_normal, l_trusted, l_full) = (
        Arc::new(MemLedger::default()),
        Arc::new(MemLedger::default()),
        Arc::new(MemLedger::default()),
    );
    Gates {
        normal: gate(Preset::Normal, folder, home, l_normal.clone()),
        trusted: gate(Preset::Trusted, folder, home, l_trusted.clone()),
        full: gate(Preset::FullAccess, folder, home, l_full.clone()),
        l_normal,
        l_trusted,
        l_full,
    }
}

/// Paths of credential stores that ask (rev 4 Store hit), by name only: a
/// line naming one is counted apart, because the derived S1 Trusted column
/// can't tell a Store hit from a Clear part.
fn names_store(line: &str) -> bool {
    [
        ".ssh",
        ".aws",
        ".gnupg",
        ".netrc",
        ".config/gh",
        ".docker/config",
        ".kube",
        ".git-credentials",
        "keyring",
        ".npmrc",
        ".cargo/credentials",
        ".pypirc",
    ]
    .iter()
    .any(|s| line.contains(s))
}

#[derive(Default, Clone)]
struct Eval {
    normal: Option<V>,
    trusted: Option<V>,
    full: Option<V>,
    /// S1 Normal (derived): rev 4 Normal, except a Clear, contained,
    /// non-`.git` file-tool write is Allow.
    s1_normal: Option<V>,
    /// S1 Trusted (derived): rev 4 Normal, except a Clear part no rule covers
    /// is Allow (an Ask with no notice that FullAccess allows).
    s1_trusted: Option<V>,
    d218: bool,
    labels: Vec<&'static str>,
}

#[tokio::main]
async fn main() {
    let mut args = std::env::args().skip(1);
    let mut folder = PathBuf::from("/home/rodrigo/atrium");
    let mut until = None;
    let mut json_out: Option<PathBuf> = None;
    let mut files: Vec<PathBuf> = Vec::new();
    let mut exclude: Vec<String> = Vec::new();
    while let Some(a) = args.next() {
        match a.as_str() {
            "--folder" => folder = PathBuf::from(args.next().expect("--folder DIR")),
            "--until" => until = parse_ts(&args.next().expect("--until ISO")),
            "--json" => json_out = Some(PathBuf::from(args.next().expect("--json OUT"))),
            "--exclude" => exclude.push(args.next().expect("--exclude ID")),
            _ => files.push(PathBuf::from(a)),
        }
    }
    files.retain(|f| {
        !exclude
            .iter()
            .any(|e| f.to_string_lossy().contains(e.as_str()))
    });
    let home = PathBuf::from(std::env::var("HOME").expect("HOME"));

    let mut calls = Vec::new();
    let mut transcripts = Vec::new();
    for (i, f) in files.iter().enumerate() {
        transcripts.push(load(f, i, until, &mut calls));
    }
    calls.sort_by_key(|c| c.at_ms);

    let g = gates(&folder, &home);
    let folder_str = folder.to_string_lossy().into_owned();
    let mut evals: Vec<Eval> = Vec::with_capacity(calls.len());
    let mut cwd_differs = 0usize;
    // What-if: a leading `cd DIR && REST` given to the gate as REST with DIR
    // as the cwd (`git -C`, absolute paths): how many asks would remain.
    let mut cd_whatif = BTreeMap::<&'static str, usize>::new();
    let mut cd_whatif_unread = BTreeMap::<&'static str, usize>::new();
    // `AskUserQuestion` never reaches the gate as a permission: the adapter
    // allows its hook call and turns it into a question (`adapter.rs`).
    let questions = calls.iter().filter(|c| c.name == "AskUserQuestion").count();
    calls.retain(|c| c.name != "AskUserQuestion");
    let debug = std::env::var_os("SPIKE_DEBUG_SHAPES").is_some();
    let mut d218_kinds = BTreeMap::<&'static str, usize>::new();
    let mut deny_reasons = BTreeMap::<String, usize>::new();
    for c in &calls {
        let check = tool_check(Some("replay"), &c.name, &c.input, 1);
        let (dn, dt, df) = (
            g.normal.check(&check).await,
            g.trusted.check(&check).await,
            g.full.check(&check).await,
        );
        let (n, t, f) = (
            v_of(&dn, &g.l_normal),
            v_of(&dt, &g.l_trusted),
            v_of(&df, &g.l_full),
        );
        if debug
            && let (GateDecision::Deny { .. }, Some(l)) =
                (&dn, c.input.get("command").and_then(Value::as_str))
        {
            eprintln!("deny: {}", command_shape(l));
        }
        if let GateDecision::Deny { reason } = &dn {
            // Policy reasons only (hard-deny ids, "too large to check").
            let r: String = reason.chars().take(48).collect();
            *deny_reasons.entry(format!("{}: {r}", c.name)).or_default() += 1;
        }
        let mut e = Eval {
            normal: Some(n),
            trusted: Some(t),
            full: Some(f),
            ..Eval::default()
        };
        // FullAccess allows Clear, Store hits and Unread (rev 4 §2): an Ask
        // there that is not Exhausted is D-218 (or a multiply-linked file).
        e.d218 = matches!(f, V::Ask | V::AskUnread);
        // S1 Normal: a Clear contained file-tool write is Allow.
        let contained_write = matches!(
            c.name.as_str(),
            "Edit" | "Write" | "MultiEdit" | "NotebookEdit"
        ) && match &check.subject {
            ToolSubject::Paths { paths, .. } => paths.iter().all(|p| {
                let abs = if Path::new(p).is_absolute() {
                    PathBuf::from(p)
                } else {
                    folder.join(p)
                };
                let s = abs.to_string_lossy().into_owned();
                (s == folder_str || s.starts_with(&format!("{folder_str}/")))
                    && !abs.components().any(|x| x.as_os_str() == ".git")
            }),
            _ => false,
        };
        e.s1_normal = Some(if n == V::Ask && f == V::Allow && contained_write {
            V::Allow
        } else {
            n
        });
        e.s1_trusted = Some(if n == V::Ask && f == V::Allow {
            V::Allow
        } else {
            n
        });
        if let ToolSubject::Command { line, .. } = &check.subject {
            if !c.cwd.is_empty() && c.cwd != folder_str {
                cwd_differs += 1;
            }
            if n == V::AskUnread {
                e.labels = unread_labels(line);
                if debug && !e.d218 && e.labels == ["other (glob, quoting, tool form)"] {
                    eprintln!("other-unread: {}", command_shape(line));
                }
            }
            if e.d218 {
                let k = d218_kind(line);
                *d218_kinds.entry(k).or_default() += 1;
                if debug && k.starts_with("text scan") {
                    eprintln!("d218-text-only: {}", command_shape(line));
                }
            }
            if e.d218
                && let Some((dir, rest)) = split_leading_cd(line)
            {
                let cwd = if dir.starts_with('/') {
                    PathBuf::from(dir)
                } else {
                    folder.join(dir)
                };
                let l = Arc::new(MemLedger::default());
                let gw = gate(Preset::Normal, &cwd, &home, l.clone());
                let mut input = c.input.clone();
                input["command"] = Value::String(rest.to_owned());
                let ck = tool_check(Some("replay"), &c.name, &input, 1);
                let v = v_of(&gw.check(&ck).await, &l);
                let gf = gate(
                    Preset::FullAccess,
                    &cwd,
                    &home,
                    Arc::new(MemLedger::default()),
                );
                let vf = gf.check(&ck).await;
                let k = match (v, matches!(vf, GateDecision::Allow)) {
                    (V::Allow, _) => "Allow under Normal",
                    (V::Ask, true) => "Ask under Normal; Allow under S1 Trusted",
                    (V::AskUnread, _) => "Ask (Unread) under Normal and Trusted",
                    (V::Ask, false) | (V::AskExhausted, _) => "still Ask in every setting",
                    (V::Deny, _) => "Deny",
                };
                *cd_whatif.entry(k).or_default() += 1;
                if v == V::AskUnread {
                    for l in unread_labels(rest) {
                        *cd_whatif_unread.entry(l).or_default() += 1;
                    }
                    if debug {
                        eprintln!(
                            "whatif-unread: {:?} {}",
                            unread_labels(rest),
                            command_shape(rest)
                        );
                    }
                }
            }
        }
        evals.push(e);
    }

    // ---- aggregates --------------------------------------------------------
    let settings: [(&str, fn(&Eval) -> V); 5] = [
        ("rev4 Normal", |e| e.normal.unwrap()),
        ("rev4 Trusted", |e| e.trusted.unwrap()),
        ("S1 Normal (derived)", |e| e.s1_normal.unwrap()),
        ("S1 Trusted (derived)", |e| e.s1_trusted.unwrap()),
        ("FullAccess", |e| e.full.unwrap()),
    ];

    // Per tool, per setting: calls and asks.
    let mut per_tool: BTreeMap<String, BTreeMap<&str, (usize, usize, usize)>> = BTreeMap::new();
    for (c, e) in calls.iter().zip(&evals) {
        for (name, f) in &settings {
            let v = f(e);
            let entry = per_tool
                .entry(c.name.clone())
                .or_default()
                .entry(name)
                .or_default();
            entry.0 += 1;
            if is_ask(v) {
                entry.1 += 1;
            }
            if v == V::Deny {
                entry.2 += 1;
            }
        }
    }

    // Reasons for asks under each setting (precedence: D-218, Exhausted or
    // unknown subject, Unread, Clear not authorized by the preset).
    let reason = |c: &Call, e: &Eval, v: V| -> &'static str {
        if !is_ask(v) {
            return "";
        }
        if e.d218 {
            "D-218 directory change"
        } else if v == V::AskExhausted {
            if matches!(
                tool_check(None, &c.name, &c.input, 1).subject,
                ToolSubject::Unknown
            ) {
                "tool subject Unknown (Exhausted)"
            } else {
                "Exhausted (budget)"
            }
        } else if v == V::AskUnread {
            "Unread"
        } else {
            "Clear, not authorized by the preset"
        }
    };
    let mut reasons: BTreeMap<&str, BTreeMap<&str, usize>> = BTreeMap::new();
    let mut by_source: BTreeMap<String, BTreeMap<&str, usize>> = BTreeMap::new();
    let mut unread_primary: BTreeMap<&str, usize> = BTreeMap::new();
    let mut unread_present: BTreeMap<&str, usize> = BTreeMap::new();
    let mut unread_total = 0usize;
    let mut shapes: BTreeMap<&str, HashMap<String, (usize, &'static str)>> = BTreeMap::new();
    let mut store_named = 0usize;
    for (c, e) in calls.iter().zip(&evals) {
        for (name, f) in &settings {
            let v = f(e);
            if !is_ask(v) {
                continue;
            }
            let r = reason(c, e, v);
            *reasons.entry(name).or_default().entry(r).or_default() += 1;
            let src = if transcripts[c.file].label.starts_with("orchestrator") {
                "orchestrator"
            } else {
                "subagents"
            };
            *by_source
                .entry(format!("{name} / {src}"))
                .or_default()
                .entry(r)
                .or_default() += 1;
            let shape = match c.name.as_str() {
                "Bash" => format!(
                    "Bash: {}",
                    command_shape(c.input.get("command").and_then(Value::as_str).unwrap_or(""))
                ),
                other => other.to_owned(),
            };
            let s = shapes
                .entry(name)
                .or_default()
                .entry(shape)
                .or_insert((0, r));
            s.0 += 1;
        }
        if e.normal == Some(V::AskUnread) && c.name == "Bash" && !e.d218 {
            unread_total += 1;
            if let Some(p) = e.labels.first() {
                *unread_primary.entry(p).or_default() += 1;
            }
            for l in &e.labels {
                *unread_present.entry(l).or_default() += 1;
            }
        }
        if e.s1_trusted == Some(V::Allow)
            && e.normal == Some(V::Ask)
            && c.input
                .get("command")
                .and_then(Value::as_str)
                .is_some_and(names_store)
        {
            store_named += 1;
        }
    }

    // Rates. Units: (a) each orchestrator work block (entries with < 30 min
    // gaps), with its subagents' calls in the same window (the whole thread
    // as Atrium would see it), (b) the orchestrator's own calls per block,
    // (c) each subagent transcript.
    const CAP: u64 = 5 * 60 * 1000;
    const GAP: u64 = 30 * 60 * 1000;
    let mut rates = serde_json::Map::new();
    let orch: Vec<usize> = transcripts
        .iter()
        .enumerate()
        .filter(|(_, t)| t.label.starts_with("orchestrator"))
        .map(|(i, _)| i)
        .collect();
    let mut all_times: Vec<u64> = transcripts
        .iter()
        .flat_map(|t| t.times.iter().copied())
        .collect();
    all_times.sort_unstable();
    let mut orch_times: Vec<u64> = orch
        .iter()
        .flat_map(|&i| transcripts[i].times.iter().copied())
        .collect();
    orch_times.sort_unstable();
    let orch_blocks = blocks(&orch_times, GAP);
    for (name, f) in &settings {
        let mut thread_rates = Vec::new();
        let mut orch_rates = Vec::new();
        let mut d218_thread = Vec::new();
        let mut block_rows = Vec::new();
        for &(s, e) in &orch_blocks {
            let in_block: Vec<u64> = all_times
                .iter()
                .copied()
                .filter(|&t| t >= s && t <= e)
                .collect();
            let hours = active_ms(&in_block, CAP) as f64 / 3_600_000.0;
            if hours < 0.25 {
                continue;
            }
            let o_in: Vec<u64> = orch_times
                .iter()
                .copied()
                .filter(|&t| t >= s && t <= e)
                .collect();
            let o_hours = active_ms(&o_in, CAP) as f64 / 3_600_000.0;
            let (mut asks, mut oasks, mut d218) = (0usize, 0usize, 0usize);
            for (c, ev) in calls.iter().zip(&evals) {
                if c.at_ms < s || c.at_ms > e {
                    continue;
                }
                let v = f(ev);
                if is_ask(v) {
                    asks += 1;
                    if ev.d218 {
                        d218 += 1;
                    }
                    if orch.contains(&c.file) {
                        oasks += 1;
                    }
                }
            }
            thread_rates.push(asks as f64 / hours);
            d218_thread.push(d218 as f64 / hours);
            if o_hours >= 0.25 {
                orch_rates.push(oasks as f64 / o_hours);
            }
            block_rows.push(json!({
                "active_hours": (hours * 100.0).round() / 100.0,
                "asks": asks, "orchestrator_asks": oasks, "d218_asks": d218,
            }));
        }
        let mut sub_rates = Vec::new();
        for (i, t) in transcripts.iter().enumerate() {
            if !t.label.starts_with("subagent") {
                continue;
            }
            let hours = active_ms(&t.times, CAP) as f64 / 3_600_000.0;
            if hours < 0.1 {
                continue;
            }
            let asks = calls
                .iter()
                .zip(&evals)
                .filter(|(c, e)| c.file == i && is_ask(f(e)))
                .count();
            sub_rates.push(asks as f64 / hours);
        }
        for v in [
            &mut thread_rates,
            &mut orch_rates,
            &mut sub_rates,
            &mut d218_thread,
        ] {
            v.sort_by(|a, b| a.partial_cmp(b).unwrap());
        }
        let r = |v: &Vec<f64>| json!({"n": v.len(), "median": (median(v) * 10.0).round() / 10.0, "p90": (percentile(v, 90.0) * 10.0).round() / 10.0});
        rates.insert(
            (*name).to_owned(),
            json!({
                "thread_blocks": r(&thread_rates),
                "thread_blocks_d218_only": r(&d218_thread),
                "orchestrator_blocks": r(&orch_rates),
                "subagent_transcripts": r(&sub_rates),
                "blocks": block_rows,
            }),
        );
    }

    let top = |name: &str| -> Vec<Value> {
        let mut v: Vec<(String, (usize, &str))> = shapes
            .get(name)
            .map(|m| m.iter().map(|(k, v)| (k.clone(), *v)).collect())
            .unwrap_or_default();
        v.sort_by(|a, b| b.1.0.cmp(&a.1.0).then(a.0.cmp(&b.0)));
        v.into_iter()
            .take(15)
            .map(|(k, (n, r))| json!({"shape": k, "asks": n, "first_reason": r}))
            .collect()
    };

    let total_hours: f64 = active_ms(&all_times, CAP) as f64 / 3_600_000.0;
    let out = json!({
        "transcripts": transcripts.iter().enumerate().map(|(i, t)| json!({
            "label": t.label,
            "entries": t.times.len(),
            "active_hours": (active_ms(&t.times, CAP) as f64 / 3_600_000.0 * 100.0).round() / 100.0,
            "calls": calls.iter().filter(|c| c.file == i).count(),
            "bash_calls": calls.iter().filter(|c| c.file == i && c.name == "Bash").count(),
        })).collect::<Vec<_>>(),
        "orchestrator_blocks": orch_blocks.len(),
        "thread_active_hours": (total_hours * 100.0).round() / 100.0,
        "calls": calls.len(),
        "bash_calls": calls.iter().filter(|c| c.name == "Bash").count(),
        "bash_cwd_not_folder": cwd_differs,
        "per_tool": per_tool.iter().map(|(t, m)| (t.clone(), json!(m.iter().map(|(s, (n, a, d))| ((*s).to_owned(), json!({"calls": n, "asks": a, "denies": d}))).collect::<serde_json::Map<_,_>>()))).collect::<serde_json::Map<_,_>>(),
        "ask_reasons": reasons.iter().map(|(s, m)| ((*s).to_owned(), json!(m))).collect::<serde_json::Map<_,_>>(),
        "ask_reasons_by_source": by_source,
        "calls_by_source": {
            "orchestrator": calls.iter().filter(|c| transcripts[c.file].label.starts_with("orchestrator")).count(),
            "subagents": calls.iter().filter(|c| !transcripts[c.file].label.starts_with("orchestrator")).count(),
        },
        "unread_bash_asks_not_d218": unread_total,
        "unread_primary_label": unread_primary,
        "unread_label_present": unread_present,
        "s1_trusted_allows_naming_a_store_path": store_named,
        "cd_whatif": cd_whatif,
        "d218_kinds": d218_kinds,
        "cd_whatif_unread_labels_present": cd_whatif_unread,
        "deny_reasons_rev4_normal": deny_reasons,
        "ask_user_question_calls_skipped": questions,
        "rates_asks_per_active_hour": rates,
        "top_shapes": settings.iter().map(|(s, _)| ((*s).to_owned(), json!(top(s)))).collect::<serde_json::Map<_,_>>(),
    });
    let text = serde_json::to_string_pretty(&out).unwrap();
    if let Some(p) = json_out {
        std::fs::write(p, &text).expect("write json");
    }
    println!("{text}");
}
