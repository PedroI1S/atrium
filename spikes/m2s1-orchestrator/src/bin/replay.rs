//! Replays the tool calls of real Claude Code orchestrator transcripts through
//! the real rev 4 `SessionGate` (question 3 of the M2S1-01 brief).
//!
//! `replay [--folder DIR] [--until ISO] [--exclude ID]... [--json OUT]
//!         [--accept SETTING] [--max-rate R] [--min-blocks N] [--min-hours H]
//!         [--min-calls N] [--min-workers N] FILE...`
//!
//! Exit status: 0 done (and `--accept` passed); 1 `--accept` failed; 2 bad
//! input (no file, an unreadable, empty or non-JSONL file, no tool calls,
//! an unknown `--accept`); 3 the sample is below the minimum (every rate is
//! "unavailable"). Minimum by default: 3 orchestrator work blocks of at
//! least 15 active minutes, 2 active hours, 300 gate-checked calls, and 2
//! subagent transcripts with at least 50 calls each.
//!
//! `--accept` names a D-223 setting (`S1 Normal + D-218 + D-223`,
//! `S1 Trusted + D-218 + D-223` or `FullAccess + D-218 + D-223`) and passes
//! when the thread's median asks per active hour, for the calls as recorded,
//! is at most `--max-rate` (default 20).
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
//! **D-223** (an Unread command line asks in every setting) is not in the
//! code yet (M1-57 round 4). `d223_levels` derives it: a command line whose
//! rev 4 Normal verdict carries the Unread notice is a non-rememberable Ask
//! in every setting. Its workflow levels L1–L6 re-run rewritten lines
//! through the gate where they can be built (L1: the line without its
//! leading `cd DIR &&`, with DIR as the command's cwd) and otherwise apply
//! the stated assumption of each level (see `LEVELS` and the report).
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
use atrium_protocol::policy::Rule;
use atrium_protocol::policy::{Preset, ToolSubject};
use m2s1_orchestrator_spike::{MemLedger, command_shape, gate_with_rules, load_rules};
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

fn load(
    path: &Path,
    idx: usize,
    until: Option<u64>,
    calls: &mut Vec<Call>,
) -> Result<Transcript, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("input {idx} unreadable: {}", e.kind()))?;
    if text.trim().is_empty() {
        return Err(format!("input {idx} is empty"));
    }
    let mut parsed = 0usize;
    let mut seen = HashSet::new();
    let mut times = Vec::new();
    for line in text.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        parsed += 1;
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
    if parsed == 0 {
        return Err(format!("input {idx} has no JSON lines (not a transcript)"));
    }
    times.sort_unstable();
    let label = if path.to_string_lossy().contains("/subagents/") {
        format!("subagent-{idx}")
    } else {
        format!("orchestrator-{idx}")
    };
    Ok(Transcript { label, times })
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

/// A pre-D-223 setting: its name and its verdict for an evaluated call.
type Setting = (&'static str, fn(&Eval) -> V);

struct Gates {
    normal: Arc<SessionGate>,
    trusted: Arc<SessionGate>,
    full: Arc<SessionGate>,
    l_normal: Arc<MemLedger>,
    l_trusted: Arc<MemLedger>,
    l_full: Arc<MemLedger>,
}

fn gates(folder: &Path, home: &Path, rules: &[Rule]) -> Gates {
    let (l_normal, l_trusted, l_full) = (
        Arc::new(MemLedger::default()),
        Arc::new(MemLedger::default()),
        Arc::new(MemLedger::default()),
    );
    Gates {
        normal: gate_with_rules(
            Preset::Normal,
            folder,
            home,
            l_normal.clone(),
            rules.to_vec(),
        ),
        trusted: gate_with_rules(
            Preset::Trusted,
            folder,
            home,
            l_trusted.clone(),
            rules.to_vec(),
        ),
        full: gate_with_rules(
            Preset::FullAccess,
            folder,
            home,
            l_full.clone(),
            rules.to_vec(),
        ),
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

// ---------------------------------------------------------------------------
// Round 2: D-223 and workflow levels
// ---------------------------------------------------------------------------

/// Claude's own orchestration tools, `ToolSubject::Unknown` today (change 3
/// of the report). Level 2 assumes the adapter gives them a subject the
/// presets allow.
const ORCH_TOOLS: &[&str] = &[
    "Agent",
    "Task",
    "SendMessage",
    "TaskStop",
    "TaskOutput",
    "BashOutput",
    "KillShell",
    "ToolSearch",
    "TodoWrite",
    "SubagentHandback",
];

/// The units of a line, split on separators, each reduced to its command
/// word and arguments (leading assignments, `env`, `timeout N`, `nice`,
/// `command` and `exec` skipped).
fn units(line: &str) -> Vec<Vec<String>> {
    // Split on unquoted `;`, `|`, `&` and newlines; words on unquoted
    // whitespace, quotes removed. Good enough to find command words.
    let mut out: Vec<Vec<String>> = Vec::new();
    let mut unit: Vec<String> = Vec::new();
    let mut word = String::new();
    let mut in_word = false;
    let mut q: Option<char> = None;
    let flush_word = |unit: &mut Vec<String>, word: &mut String, in_word: &mut bool| {
        if *in_word {
            unit.push(std::mem::take(word));
            *in_word = false;
        }
    };
    for ch in line.chars() {
        match q {
            Some(c) if ch == c => q = None,
            Some(_) => word.push(ch),
            None => match ch {
                '\'' | '"' => {
                    q = Some(ch);
                    in_word = true;
                }
                ';' | '|' | '&' | '\n' => {
                    flush_word(&mut unit, &mut word, &mut in_word);
                    if !unit.is_empty() {
                        out.push(std::mem::take(&mut unit));
                    }
                }
                c if c.is_whitespace() => flush_word(&mut unit, &mut word, &mut in_word),
                c => {
                    word.push(c);
                    in_word = true;
                }
            },
        }
    }
    flush_word(&mut unit, &mut word, &mut in_word);
    if !unit.is_empty() {
        out.push(unit);
    }
    for w in out.iter_mut() {
        loop {
            match w.first().map(String::as_str) {
                Some(x) if x.contains('=') && !x.starts_with('-') && !x.starts_with('=') => {
                    w.remove(0);
                }
                Some("env" | "nice" | "command" | "exec" | "time") => {
                    w.remove(0);
                }
                Some("timeout") => {
                    w.remove(0);
                    if !w.is_empty() {
                        w.remove(0);
                    }
                }
                _ => break,
            }
        }
    }
    out.retain(|w| !w.is_empty());
    out
}

fn base(w: &str) -> &str {
    w.rsplit('/').next().unwrap_or(w)
}

/// What it would take to make a line that is still Unread (after the
/// leading `cd` is gone) read in full, by its most expensive cause. An
/// approximation from the text; the gate's own reason is private.
fn category(line: &str) -> &'static str {
    let us = units(line);
    const PROGRAMS: &[&str] = &[
        "cargo", "pnpm", "npm", "npx", "make", "just", "rustup", "uv", "pip", "pytest",
    ];
    let program = us.iter().any(|u| {
        let c = u[0].as_str();
        PROGRAMS.contains(&base(c))
            || c.starts_with("scripts/")
            || c.starts_with("./")
            || c.ends_with(".sh")
            || (matches!(base(c), "bash" | "sh" | "zsh")
                && u.get(1).is_some_and(|a| !a.starts_with('-')))
            || (matches!(base(c), "python" | "python3" | "node")
                && u.get(1).is_some_and(|a| {
                    a.ends_with(".py") || a.ends_with(".js") || a.ends_with(".mjs")
                }))
    });
    if program {
        return "program (build, test, script file)";
    }
    let inline = line.contains("<<")
        || us.iter().any(|u| {
            matches!(
                base(&u[0]),
                "python" | "python3" | "node" | "perl" | "ruby" | "awk" | "gawk" | "jq"
            ) || (matches!(base(&u[0]), "bash" | "sh" | "zsh") && u.iter().any(|a| a == "-c"))
        });
    if inline {
        return "inline script (heredoc, -c, awk, jq)";
    }
    if us
        .iter()
        .any(|u| base(&u[0]) == "sed" && u.iter().any(|a| a.starts_with("-i")))
    {
        return "in-place edit (sed -i)";
    }
    let labels = unread_labels(line);
    let syntax = labels.iter().any(|l| {
        !matches!(
            *l,
            "other (glob, quoting, tool form)"
                | "code runner or wrapper form"
                | "program (build, script)"
        )
    });
    if syntax {
        return "shell syntax ($VAR, $(…), loops, !, assignments)";
    }
    const READERS: &[&str] = &[
        "cat", "head", "tail", "sed", "grep", "rg", "wc", "ls", "sort", "uniq", "cut", "tr", "nl",
        "diff", "cmp", "stat", "file", "find", "tree", "du", "test", "true",
    ];
    let reads = us.iter().all(|u| {
        let c = base(&u[0]);
        (READERS.contains(&c)
            && !(c == "find" && u.iter().any(|a| a.starts_with("-exec") || *a == "-delete")))
            || (c == "git"
                && u.get(1).is_some_and(|s| {
                    matches!(
                        s.as_str(),
                        "log"
                            | "show"
                            | "diff"
                            | "status"
                            | "blame"
                            | "rev-parse"
                            | "branch"
                            | "ls-files"
                            | "-C"
                    )
                }))
    });
    let writes = line.split_whitespace().any(|w| {
        (w.starts_with('>') || w.contains(">>"))
            && !w.contains("/dev/null")
            && !w.contains("&1")
            && !w.contains("&2")
    });
    if reads && !writes {
        return "reads only (Read/Grep/Glob tools)";
    }
    "other"
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum S {
    Normal,
    Trusted,
    Full,
}
const SETTINGS3: [S; 3] = [S::Normal, S::Trusted, S::Full];
fn s_name(s: S) -> &'static str {
    match s {
        S::Normal => "S1 Normal",
        S::Trusted => "S1 Trusted",
        S::Full => "FullAccess",
    }
}
const NL: usize = 10;
/// L0–L3 hold under D-223. L4–L6 hold under D-223 + D-224 (a prefix or
/// exact rule naming the program covers its Unread (program) part); the
/// probes show `cargo fmt` is Unread for another reason, so no rule covers
/// it. C1–C3 are the alternative without program rules: builds and tests
/// through Atrium Checks instead of Bash.
const LEVELS: [&str; NL] = [
    "L0 as recorded",
    "L1 no leading `cd DIR &&`",
    "L2 + reads through file tools, sed -i through Edit, orchestration tools with a subject",
    "L3 + shell syntax rewritten as literal calls",
    "L4 (D-224) + thread rules naming the programs cover Unread (program), except `cargo fmt`",
    "L5 (D-224) + inline scripts written to a fixed, rule-pinned script file and run as a program",
    "L6 bound (D-224): + remaining `cd` lines split into cd-free calls that L1-L5 allow",
    "C1 (unchanged D-223) L3 + builds, tests, lints and verify scripts run as Atrium Checks",
    "C2 bound (unchanged D-223): C1 + remaining `cd` lines split into cd-free calls that L1-L3/C1 allow",
    "C3 bound (unchanged D-223): C2 + no inline scripts at all (the work done with file tools and literal commands instead)",
];

/// A program line whose programs are all things an `atrium.toml` check can
/// run (S2): build, test and lint tools, and the repo's verify scripts.
/// Python scripts, `scripts/handoff`, other repo scripts and inline scripts
/// are not checks.
fn checkable(line: &str) -> bool {
    const CHECK_TOOLS: &[&str] = &["cargo", "pnpm", "npm", "make", "just"];
    let mut any = false;
    for u in units(line) {
        let c = u[0].as_str();
        let b = base(c);
        let verify = b.starts_with("verify") && (c.starts_with("scripts/") || b.ends_with(".sh"));
        let program = CHECK_TOOLS.contains(&b)
            || ["npx", "rustup", "uv", "pip", "pytest"].contains(&b)
            || c.starts_with("scripts/")
            || c.starts_with("./")
            || c.ends_with(".sh")
            || (matches!(b, "bash" | "sh" | "zsh" | "python" | "python3" | "node")
                && u.get(1).is_some_and(|a| !a.starts_with('-')));
        if !program {
            continue;
        }
        let verify_via_shell =
            matches!(b, "bash" | "sh") && u.get(1).is_some_and(|a| base(a).starts_with("verify"));
        if CHECK_TOOLS.contains(&b) || verify || verify_via_shell {
            any = true;
        } else {
            return false;
        }
    }
    any
}

/// Per call: the verdict under D-218 + D-223 for each S1 setting at each
/// workflow level, and the category of a still-Unread line after level 1.
#[derive(Clone)]
struct Lv {
    v: [[V; NL]; 3],
    category: Option<&'static str>,
    leading_cd: bool,
    /// Still D-218 after level 1 (a `cd` the rewrite doesn't remove).
    l1_d218: bool,
    /// Budget-Exhausted line: the category of its text (after a leading cd).
    exh_category: Option<&'static str>,
    /// A program line that Atrium Checks could run instead (C1).
    checkable: bool,
    /// The line runs `cargo fmt`, which no program rule covers (probes).
    fmt: bool,
}

/// D-223: a command line with an Unread part asks in every setting.
fn d223(v: V, line_unread: bool) -> V {
    if line_unread && !matches!(v, V::Deny | V::AskExhausted) {
        V::AskUnread
    } else {
        v
    }
}

/// S1 derivations from the rev 4 Normal and FullAccess verdicts (see the
/// report): Normal allows a Clear contained file-tool write, Trusted allows
/// any Clear part.
fn s1(n: V, f: V, contained_write: bool) -> [V; 3] {
    let normal = if n == V::Ask && f == V::Allow && contained_write {
        V::Allow
    } else {
        n
    };
    let trusted = if n == V::Ask && f == V::Allow {
        V::Allow
    } else {
        n
    };
    [normal, trusted, f]
}

struct Rate {
    n: usize,
    median: f64,
    p90: f64,
    max: f64,
    aggregate: f64,
}

fn rate_json(r: &Option<Rate>) -> Value {
    match r {
        None => json!("unavailable"),
        Some(r) => json!({
            "n_blocks": r.n,
            "median": (r.median * 10.0).round() / 10.0,
            "p90_nearest_rank": (r.p90 * 10.0).round() / 10.0,
            "max": (r.max * 10.0).round() / 10.0,
            "aggregate": (r.aggregate * 10.0).round() / 10.0,
        }),
    }
}

struct Sample {
    blocks: Vec<(u64, u64, f64)>,
    total_hours: f64,
}

fn thread_rate(
    sample: &Sample,
    calls: &[Call],
    ask: &dyn Fn(usize) -> bool,
    ok: bool,
) -> Option<Rate> {
    if !ok || sample.blocks.is_empty() {
        return None;
    }
    let mut rates = Vec::new();
    for &(s, e, hours) in &sample.blocks {
        let asks = calls
            .iter()
            .enumerate()
            .filter(|(i, c)| c.at_ms >= s && c.at_ms <= e && ask(*i))
            .count();
        rates.push(asks as f64 / hours);
    }
    rates.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let total = (0..calls.len()).filter(|&i| ask(i)).count();
    Some(Rate {
        n: rates.len(),
        median: median(&rates),
        p90: percentile(&rates, 90.0),
        max: *rates.last().unwrap(),
        aggregate: total as f64 / sample.total_hours,
    })
}

#[tokio::main]
async fn main() {
    let mut args = std::env::args().skip(1);
    let mut folder = PathBuf::from("/home/rodrigo/atrium");
    let mut until = None;
    let mut json_out: Option<PathBuf> = None;
    let mut files: Vec<PathBuf> = Vec::new();
    let mut exclude: Vec<String> = Vec::new();
    // Minimum sample (report §3): below it, every rate is "unavailable" and
    // the exit status is 3.
    let mut min_blocks = 3usize;
    let mut min_hours = 2.0f64;
    let mut min_calls = 300usize;
    let mut min_workers = 2usize;
    let mut accept: Option<String> = None;
    let mut max_rate = 20.0f64;
    let mut rules_file: Option<PathBuf> = None;
    while let Some(a) = args.next() {
        let mut next = |what: &str| args.next().unwrap_or_else(|| panic!("{a} needs {what}"));
        match a.as_str() {
            "--folder" => folder = PathBuf::from(next("DIR")),
            "--until" => until = Some(parse_ts(&next("ISO")).expect("--until: bad time")),
            "--json" => json_out = Some(PathBuf::from(next("OUT"))),
            "--exclude" => exclude.push(next("ID")),
            "--min-blocks" => min_blocks = next("N").parse().expect("number"),
            "--min-hours" => min_hours = next("H").parse().expect("number"),
            "--min-calls" => min_calls = next("N").parse().expect("number"),
            "--min-workers" => min_workers = next("N").parse().expect("number"),
            "--accept" => accept = Some(next("SETTING")),
            "--max-rate" => max_rate = next("R").parse().expect("number"),
            "--rules" => rules_file = Some(PathBuf::from(next("FILE"))),
            _ => files.push(PathBuf::from(a)),
        }
    }
    let given = files.len();
    files.retain(|f| {
        !exclude
            .iter()
            .any(|e| f.to_string_lossy().contains(e.as_str()))
    });
    let excluded = given - files.len();
    let home = PathBuf::from(std::env::var("HOME").expect("HOME"));
    if files.is_empty() {
        eprintln!("replay: no input transcripts");
        std::process::exit(2);
    }

    let mut calls = Vec::new();
    let mut transcripts = Vec::new();
    for (i, f) in files.iter().enumerate() {
        match load(f, i, until, &mut calls) {
            Ok(t) => transcripts.push(t),
            Err(e) => {
                eprintln!("replay: {e}");
                std::process::exit(2);
            }
        }
    }
    calls.sort_by_key(|c| c.at_ms);
    // `AskUserQuestion` never reaches the gate as a permission: the adapter
    // allows its hook call and turns it into a question (`adapter.rs`).
    let questions = calls.iter().filter(|c| c.name == "AskUserQuestion").count();
    calls.retain(|c| c.name != "AskUserQuestion");
    if calls.is_empty() {
        eprintln!("replay: the inputs hold no tool calls");
        std::process::exit(2);
    }

    let is_orch = |i: usize| transcripts[i].label.starts_with("orchestrator");
    // Thread rules (D-224): with `--rules`, every gate gets them, so a rule
    // that names the program of an Unread (program) part covers it, measured
    // through the real gate. D-223 stays derived from the Normal verdict: an
    // Unread part no rule covers still asks in every setting. L4 (assumed
    // rule coverage) is then switched off: the rules are measured instead.
    let rules: Vec<(String, Rule)> = match &rules_file {
        None => Vec::new(),
        Some(f) => load_rules(f, &home).unwrap_or_else(|e| {
            eprintln!("replay: {e}");
            std::process::exit(2);
        }),
    };
    let measured_rules = !rules.is_empty();
    let rule_list: Vec<Rule> = rules.iter().map(|(_, r)| r.clone()).collect();
    let g = gates(&folder, &home, &rule_list);
    let folder_str = folder.to_string_lossy().into_owned();
    let mut evals: Vec<Eval> = Vec::with_capacity(calls.len());
    let mut levels: Vec<Lv> = Vec::with_capacity(calls.len());
    let mut cwd_differs = 0usize;
    let mut cd_whatif = BTreeMap::<&'static str, usize>::new();
    let mut cd_whatif_unread = BTreeMap::<&'static str, usize>::new();
    let mut cd_whatif_category = BTreeMap::<&'static str, usize>::new();
    let mut unread_category_l1 = BTreeMap::<&'static str, usize>::new();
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
        if let GateDecision::Deny { reason } = &dn {
            let r: String = reason.chars().take(48).collect();
            *deny_reasons.entry(format!("{}: {r}", c.name)).or_default() += 1;
        }
        let mut e = Eval {
            normal: Some(n),
            trusted: Some(t),
            full: Some(f),
            ..Eval::default()
        };
        // FullAccess allows Clear, Store hits and Unread (rev 4 §2, before
        // D-223): an Ask there that is not Exhausted is D-218 (or a
        // multiply-linked file).
        e.d218 = matches!(f, V::Ask | V::AskUnread);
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
        let [s1n, s1t, _] = s1(n, f, contained_write);
        e.s1_normal = Some(s1n);
        e.s1_trusted = Some(s1t);

        // ---- D-223 and the workflow levels ----
        let is_cmd = matches!(check.subject, ToolSubject::Command { .. });
        let unread = is_cmd && n == V::AskUnread;
        let l0 = [d223(s1n, unread), d223(s1t, unread), d223(f, unread)];
        let mut lv = Lv {
            v: [[V::Allow; NL]; 3],
            category: None,
            leading_cd: false,
            l1_d218: false,
            exh_category: None,
            checkable: false,
            fmt: false,
        };
        let mut l1 = l0;
        let mut line_l1: Option<String> = None;
        let mut l1_unread = unread;
        let mut l1_d218 = e.d218;
        if let ToolSubject::Command { line, .. } = &check.subject {
            if !c.cwd.is_empty() && c.cwd != folder_str {
                cwd_differs += 1;
            }
            if n == V::AskUnread {
                e.labels = unread_labels(line);
            }
            line_l1 = Some(line.clone());
            if e.d218 {
                *d218_kinds.entry(d218_kind(line)).or_default() += 1;
            }
            if e.d218
                && let Some((dir, rest)) = split_leading_cd(line)
            {
                lv.leading_cd = true;
                // The rest of the line, run in DIR: the gate gets DIR as the
                // command's cwd (`ToolSubject::Command { cwd }`), the
                // thread folder stays the same.
                let cwd = if dir.starts_with('/') {
                    PathBuf::from(dir)
                } else if let Some(r) = dir.strip_prefix("~/") {
                    home.join(r)
                } else {
                    folder.join(dir)
                };
                let mut ck = tool_check(Some("replay"), &c.name, &json!({"command": rest}), 1);
                ck.subject = ToolSubject::Command {
                    line: rest.to_owned(),
                    cwd: Some(cwd.to_string_lossy().into_owned()),
                };
                let (wn, wf) = (g.normal.check(&ck).await, g.full.check(&ck).await);
                let (vn, vf) = (v_of(&wn, &g.l_normal), v_of(&wf, &g.l_full));
                let k = match (vn, vf) {
                    (V::Allow, _) => "Allow under Normal",
                    (V::Ask, V::Allow) => "Ask under Normal; Allow under S1 Trusted",
                    (V::AskUnread, V::Allow) => {
                        "Unread: Ask under Normal and Trusted; Allow under FullAccess before D-223"
                    }
                    (V::Deny, _) => "Deny",
                    _ => "still Ask in every setting (D-218 or Exhausted)",
                };
                *cd_whatif.entry(k).or_default() += 1;
                l1_unread = vn == V::AskUnread;
                l1_d218 = matches!(vf, V::Ask | V::AskUnread);
                let [a, b, cc] = s1(vn, vf, false);
                l1 = [d223(a, l1_unread), d223(b, l1_unread), d223(cc, l1_unread)];
                if vn == V::AskUnread {
                    for l in unread_labels(rest) {
                        *cd_whatif_unread.entry(l).or_default() += 1;
                    }
                    *cd_whatif_category.entry(category(rest)).or_default() += 1;
                    if debug {
                        eprintln!(
                            "whatif-unread: {} | {}",
                            category(rest),
                            command_shape(rest)
                        );
                    }
                }
                line_l1 = Some(rest.to_owned());
            }
        }
        if l1_unread && let Some(l) = &line_l1 {
            let cat = category(l);
            lv.category = Some(cat);
            *unread_category_l1.entry(cat).or_default() += 1;
            if debug && (cat == "other" || cat.starts_with("program")) {
                eprintln!("cat {cat}: {:?} {}", unread_labels(l), command_shape(l));
            }
        }
        lv.l1_d218 = l1_d218;
        if n == V::AskExhausted
            && let ToolSubject::Command { line, .. } = &check.subject
        {
            let rest = split_leading_cd(line).map_or(line.as_str(), |(_, r)| r);
            lv.exh_category = Some(category(rest));
        }
        // Level 2: reads through file tools; `sed -i` through Edit;
        // orchestration tools with a subject (change 3).
        let mut l2 = l1;
        let orch = ORCH_TOOLS.contains(&c.name.as_str());
        if orch && l1.iter().all(|v| *v != V::Deny) {
            l2 = [V::Allow; 3];
        }
        if let Some(cat) = lv.category
            && !l1_d218
        {
            match cat {
                "reads only (Read/Grep/Glob tools)" => l2 = [V::Allow; 3],
                // A worker's Edit lands in its worktree, outside the
                // thread folder: S1 Normal asks, Trusted and FullAccess allow.
                "in-place edit (sed -i)" => l2 = [V::Ask, V::Allow, V::Allow],
                _ => {}
            }
        }
        // Level 3: shell syntax rewritten as literal calls, assumed read in
        // full: S1 Normal still asks (not on Home's read-only list).
        let mut l3 = l2;
        if lv.category == Some("shell syntax ($VAR, $(…), loops, !, assignments)") && !l1_d218 {
            l3 = [V::Ask, V::Allow, V::Allow];
        }
        // Level 4: a pinned program rule authorizes Unread (program).
        if let Some(l) = &line_l1 {
            lv.fmt = units(l)
                .iter()
                .any(|u| base(&u[0]) == "cargo" && u.get(1).map(String::as_str) == Some("fmt"));
        }
        let mut l4 = l3;
        if !measured_rules
            && lv.category == Some("program (build, test, script file)")
            && !l1_d218
            && !lv.fmt
        {
            l4 = [V::Allow; 3];
        }
        // Level 5: inline scripts (and the oversized ones that exhaust the
        // budget) become script files run as programs, which the L4 CR
        // authorizes like any program.
        let mut l5 = l4;
        if !l1_d218
            && (lv.category == Some("inline script (heredoc, -c, awk, jq)")
                || matches!(
                    lv.exh_category,
                    Some(
                        "inline script (heredoc, -c, awk, jq)"
                            | "program (build, test, script file)"
                    )
                ))
            && l4.iter().all(|v| *v != V::Deny)
        {
            l5 = [V::Allow; 3];
        }
        // Level 6 (an optimistic bound, not a measurement): the D-218
        // lines L1 can't fix become cd-free calls that the earlier levels
        // allow (S1 Normal keeps its Clear asks).
        // Only what the earlier levels themselves allow, now that the
        // `cd` is gone: a rest read in full (no category) or one of their
        // categories.
        const L3_FIXED: &[&str] = &[
            "reads only (Read/Grep/Glob tools)",
            "in-place edit (sed -i)",
            "shell syntax ($VAR, $(…), loops, !, assignments)",
        ];
        const L5_FIXED: &[&str] = &[
            "program (build, test, script file)",
            "inline script (heredoc, -c, awk, jq)",
        ];
        let not_denied = l5.iter().all(|v| *v != V::Deny);
        let mut l6 = l5;
        if l1_d218
            && not_denied
            && lv
                .category
                .is_none_or(|c| L3_FIXED.contains(&c) || L5_FIXED.contains(&c))
            && !(lv.fmt && lv.category == Some("program (build, test, script file)"))
        {
            l6 = [l5[0], V::Allow, V::Allow];
        }
        // C1 (unchanged D-223): a build/test/lint/verify line runs as an
        // Atrium Check (S2), started from the App (`RunChecks` is a client
        // request; stage 1 gives agents no tool for it), so it never reaches
        // the gate. S1 Normal keeps an Ask for whatever else the line did.
        if lv.category == Some("program (build, test, script file)")
            && let Some(l) = &line_l1
        {
            lv.checkable = checkable(l);
        }
        let mut c1 = l3;
        if lv.checkable && !l1_d218 && l3.iter().all(|v| *v != V::Deny) {
            c1 = [V::Ask, V::Allow, V::Allow];
        }
        let mut c2 = c1;
        if l1_d218
            && c1.iter().all(|v| *v != V::Deny)
            && (lv.category.is_none_or(|c| L3_FIXED.contains(&c)) || lv.checkable)
        {
            c2 = [c1[0], V::Allow, V::Allow];
        }
        // C3 (speculative bound): inline scripts, including the long ones
        // that exhaust the budget, are replaced by file tools and literal
        // commands that C2 allows. Nothing measured supports it.
        let mut c3 = c2;
        if c2.iter().all(|v| *v != V::Deny)
            && (lv.category == Some("inline script (heredoc, -c, awk, jq)")
                || matches!(
                    lv.exh_category,
                    Some(
                        "inline script (heredoc, -c, awk, jq)"
                            | "program (build, test, script file)"
                    )
                ))
            && (!l1_d218
                || lv
                    .category
                    .is_none_or(|c| L3_FIXED.contains(&c) || c.starts_with("inline")))
        {
            c3 = [c2[0], V::Allow, V::Allow];
        }
        for (si, _) in SETTINGS3.iter().enumerate() {
            lv.v[si] = [
                l0[si], l1[si], l2[si], l3[si], l4[si], l5[si], l6[si], c1[si], c2[si], c3[si],
            ];
        }
        evals.push(e);
        levels.push(lv);
    }

    // ---- sample ------------------------------------------------------------
    const CAP: u64 = 5 * 60 * 1000;
    const GAP: u64 = 30 * 60 * 1000;
    let mut all_times: Vec<u64> = transcripts
        .iter()
        .flat_map(|t| t.times.iter().copied())
        .collect();
    all_times.sort_unstable();
    let mut orch_times: Vec<u64> = transcripts
        .iter()
        .enumerate()
        .filter(|(i, _)| is_orch(*i))
        .flat_map(|(_, t)| t.times.iter().copied())
        .collect();
    orch_times.sort_unstable();
    let orch_blocks = blocks(&orch_times, GAP);
    let mut qualifying = Vec::new();
    for &(s, e) in &orch_blocks {
        let in_block: Vec<u64> = all_times
            .iter()
            .copied()
            .filter(|&t| t >= s && t <= e)
            .collect();
        let hours = active_ms(&in_block, CAP) as f64 / 3_600_000.0;
        if hours >= 0.25 {
            qualifying.push((s, e, hours));
        }
    }
    let total_hours = active_ms(&all_times, CAP) as f64 / 3_600_000.0;
    let workers = transcripts
        .iter()
        .enumerate()
        .filter(|(i, _)| !is_orch(*i) && calls.iter().filter(|c| c.file == *i).count() >= 50)
        .count();
    let mut short = Vec::new();
    if qualifying.len() < min_blocks {
        short.push(format!(
            "{} work blocks of >= 15 active min (need {min_blocks})",
            qualifying.len()
        ));
    }
    if total_hours < min_hours {
        short.push(format!("{total_hours:.2} active hours (need {min_hours})"));
    }
    if calls.len() < min_calls {
        short.push(format!(
            "{} gate-checked calls (need {min_calls})",
            calls.len()
        ));
    }
    if workers < min_workers {
        short.push(format!(
            "{workers} subagent transcripts with >= 50 calls (need {min_workers})"
        ));
    }
    let sample_ok = short.is_empty();
    let sample = Sample {
        blocks: qualifying.clone(),
        total_hours,
    };

    // ---- pre-D-223 settings (round 1, unchanged) ----------------------------
    let settings: [Setting; 5] = [
        ("rev4 Normal", |e| e.normal.unwrap()),
        ("rev4 Trusted", |e| e.trusted.unwrap()),
        ("S1 Normal (derived)", |e| e.s1_normal.unwrap()),
        ("S1 Trusted (derived)", |e| e.s1_trusted.unwrap()),
        ("FullAccess", |e| e.full.unwrap()),
    ];
    let reason = |c: &Call, e: &Eval, v: V| -> &'static str {
        if !is_ask(v) {
            ""
        } else if e.d218 {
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
    let mut per_tool: BTreeMap<String, BTreeMap<&str, (usize, usize, usize)>> = BTreeMap::new();
    let mut reasons: BTreeMap<&str, BTreeMap<&str, usize>> = BTreeMap::new();
    let mut by_source: BTreeMap<String, BTreeMap<&str, usize>> = BTreeMap::new();
    let mut shapes: BTreeMap<&str, HashMap<String, (usize, &'static str)>> = BTreeMap::new();
    let mut unread_primary: BTreeMap<&str, usize> = BTreeMap::new();
    let mut unread_present: BTreeMap<&str, usize> = BTreeMap::new();
    let mut unread_total = 0usize;
    let mut store_named = 0usize;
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
            if !is_ask(v) {
                continue;
            }
            let r = reason(c, e, v);
            *reasons.entry(name).or_default().entry(r).or_default() += 1;
            let src = if is_orch(c.file) {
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
            shapes
                .entry(name)
                .or_default()
                .entry(shape)
                .or_insert((0, r))
                .0 += 1;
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
    let mut rates_pre = serde_json::Map::new();
    for (name, f) in &settings {
        let ask = |i: usize| is_ask(f(&evals[i]));
        let d218 = |i: usize| is_ask(f(&evals[i])) && evals[i].d218;
        let orch_only = |i: usize| is_orch(calls[i].file) && is_ask(f(&evals[i]));
        rates_pre.insert(
            (*name).to_owned(),
            json!({
                "thread": rate_json(&thread_rate(&sample, &calls, &ask, sample_ok)),
                "thread_d218_only": rate_json(&thread_rate(&sample, &calls, &d218, sample_ok)),
                "orchestrator_own_calls": rate_json(&thread_rate(&sample, &calls, &orch_only, sample_ok)),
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

    // ---- D-223 and workflow levels ------------------------------------------
    let mut d223_out = serde_json::Map::new();
    let mut accept_result = json!(null);
    for (si, s) in SETTINGS3.iter().enumerate() {
        let mut per_level = serde_json::Map::new();
        for (li, lname) in LEVELS.iter().enumerate() {
            let ask = |i: usize| is_ask(levels[i].v[si][li]);
            let total = (0..calls.len()).filter(|&i| ask(i)).count();
            // Remaining asks by first cause at this level.
            let mut causes = BTreeMap::<&str, usize>::new();
            for i in 0..calls.len() {
                if !ask(i) {
                    continue;
                }
                let v = levels[i].v[si][li];
                let c = &calls[i];
                // Same precedence as the pre-D-223 attribution: D-218 first.
                let cause = if li == 0 && evals[i].d218 {
                    "D-218 directory change"
                } else if li >= 1 && levels[i].l1_d218 && v != V::AskExhausted {
                    "D-218 (`cd` not leading: not removed by L1)"
                } else if v == V::AskUnread {
                    levels[i].category.unwrap_or("Unread (other)")
                } else if v == V::AskExhausted {
                    if ORCH_TOOLS.contains(&c.name.as_str()) || c.name == "Monitor" {
                        "tool subject Unknown (Exhausted)"
                    } else if levels[i].exh_category == Some("inline script (heredoc, -c, awk, jq)")
                    {
                        "Exhausted (budget): inline script"
                    } else if levels[i].exh_category == Some("program (build, test, script file)") {
                        "Exhausted (budget): program with a long here-document"
                    } else {
                        "Exhausted (budget): other"
                    }
                } else {
                    "Clear, not authorized by the preset"
                };
                *causes.entry(cause).or_default() += 1;
            }
            let own = |i: usize| is_orch(calls[i].file) && ask(i);
            per_level.insert(
                (*lname).to_owned(),
                json!({
                    "asks": total,
                    "asks_orchestrator_own_calls": (0..calls.len()).filter(|&i| own(i)).count(),
                    "rate": rate_json(&thread_rate(&sample, &calls, &ask, sample_ok)),
                    "rate_orchestrator_own_calls": rate_json(&thread_rate(&sample, &calls, &own, sample_ok)),
                    "remaining_by_cause": causes,
                }),
            );
        }
        let key = format!("{} + D-218 + D-223", s_name(*s));
        if accept.as_deref() == Some(key.as_str()) {
            let r = thread_rate(
                &sample,
                &calls,
                &|i: usize| is_ask(levels[i].v[si][0]),
                sample_ok,
            );
            accept_result = match r {
                None => json!({"setting": key, "status": "unavailable", "why": short}),
                Some(r) => json!({
                    "setting": key, "max_rate": max_rate, "median": (r.median * 10.0).round() / 10.0,
                    "status": if r.median <= max_rate { "pass" } else { "fail" },
                }),
            };
        }
        d223_out.insert(key, json!(per_level));
    }
    if let Some(a) = &accept
        && accept_result.is_null()
    {
        eprintln!(
            "replay: --accept must name one of: S1 Normal + D-218 + D-223, S1 Trusted + D-218 + D-223, FullAccess + D-218 + D-223 (got {a:?})"
        );
        std::process::exit(2);
    }

    let out = json!({
        "input": {
            "transcripts_given": given,
            "thread_rules": rules.iter().map(|(spec, _)| spec.clone()).collect::<Vec<_>>(),
            "rule_coverage": if measured_rules { "measured: rules applied through the real gate; L4's assumption is off" } else { "none: no --rules; L4 assumes rule coverage" },
            "excluded_by_id": excluded,
            "until": until,
            "transcripts": transcripts.iter().enumerate().map(|(i, t)| json!({
                "label": t.label,
                "entries": t.times.len(),
                "active_hours": (active_ms(&t.times, CAP) as f64 / 3_600_000.0 * 100.0).round() / 100.0,
                "calls": calls.iter().filter(|c| c.file == i).count(),
                "bash_calls": calls.iter().filter(|c| c.file == i && c.name == "Bash").count(),
            })).collect::<Vec<_>>(),
            "ask_user_question_calls_skipped": questions,
        },
        "sample": {
            "ok": sample_ok,
            "short_of": short,
            "minimum": {"blocks": min_blocks, "active_hours": min_hours, "calls": min_calls, "worker_transcripts_with_50_calls": min_workers},
            "orchestrator_blocks": orch_blocks.len(),
            "qualifying_blocks": qualifying.iter().map(|(_, _, h)| (h * 100.0).round() / 100.0).collect::<Vec<_>>(),
            "thread_active_hours": (total_hours * 100.0).round() / 100.0,
            "worker_transcripts": workers,
            "percentile": "nearest rank: p90 = value at rank ceil(0.9 n); with n <= 10 that is the highest block",
        },
        "calls": calls.len(),
        "bash_calls": calls.iter().filter(|c| c.name == "Bash").count(),
        "bash_cwd_not_folder": cwd_differs,
        "pre_d223": {
            "per_tool": per_tool.iter().map(|(t, m)| (t.clone(), json!(m.iter().map(|(s, (n, a, d))| ((*s).to_owned(), json!({"calls": n, "asks": a, "denies": d}))).collect::<serde_json::Map<_, _>>()))).collect::<serde_json::Map<_, _>>(),
            "ask_reasons": reasons.iter().map(|(s, m)| ((*s).to_owned(), json!(m))).collect::<serde_json::Map<_, _>>(),
            "ask_reasons_by_source": by_source,
            "rates_asks_per_active_hour": rates_pre,
            "top_shapes": settings.iter().map(|(s, _)| ((*s).to_owned(), json!(top(s)))).collect::<serde_json::Map<_, _>>(),
            "unread_bash_asks_not_d218": unread_total,
            "unread_primary_label": unread_primary,
            "unread_label_present": unread_present,
            "s1_trusted_allows_naming_a_store_path": store_named,
        },
        "d218_kinds": d218_kinds,
        "deny_reasons_rev4_normal": deny_reasons,
        "leading_cd_whatif": {
            "outcome": cd_whatif,
            "still_unread_labels_present": cd_whatif_unread,
            "still_unread_by_category": cd_whatif_category,
        },
        "unread_lines_after_l1_by_category": unread_category_l1,
        "d223_levels": d223_out,
        "checks_alternative": {
            "assumption": "C1/C2: a line whose programs are all build/test/lint tools (cargo, pnpm, npm, make, just) or repo verify scripts runs as an Atrium Check started from the App, so it never reaches the gate; each such line is one check run a person starts",
            "lines_moved_c1": (0..calls.len()).filter(|&i| levels[i].checkable && !levels[i].l1_d218).count(),
            "lines_moved_c2": (0..calls.len()).filter(|&i| levels[i].checkable).count(),
            "check_runs_per_active_hour_c2": rate_json(&thread_rate(&sample, &calls, &|i: usize| levels[i].checkable, sample_ok)),
        },
        "acceptance": accept_result,
    });
    let text = serde_json::to_string_pretty(&out).unwrap();
    if let Some(p) = json_out {
        std::fs::write(p, &text).expect("write json");
    }
    println!("{text}");
    if !sample_ok {
        eprintln!(
            "replay: sample too small, rates unavailable: {}",
            short.join("; ")
        );
        std::process::exit(3);
    }
    match accept_result.get("status").and_then(Value::as_str) {
        Some("fail") => std::process::exit(1),
        Some("unavailable") => std::process::exit(3),
        _ => {}
    }
}
