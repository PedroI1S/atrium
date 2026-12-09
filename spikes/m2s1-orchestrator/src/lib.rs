//! Shared pieces of the M2S1-01 spike: an in-memory approval ledger, the
//! real rev 4 [`SessionGate`] built the way the daemon builds it, and the
//! redaction used for every command shape the spike prints.
//!
//! Nothing here is production code. The ledger mirrors `policy::Ledger`'s
//! checks that matter to the spike (one redeem per ticket, same input hash,
//! same turn) so a turn mismatch shows up as it would in the daemon.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use atrium_agents::{ApprovalTicket, BoxFuture, ToolCheck};
use atrium_core::policy::{RulesSource, SessionGate, SessionGateConfig, input_sha256};
use atrium_core::{ApprovalLedger, Binding, LedgerError, RequestKey};
use atrium_protocol::agent::{ApprovalDecision, Provider};
use atrium_protocol::policy::{Preset, RememberScope, Rule, RuleId};
use atrium_protocol::thread::ThreadId;

// ---------------------------------------------------------------------------
// Ledger
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct Row {
    pub binding: Binding,
    pub status: &'static str,
}

/// An in-memory [`ApprovalLedger`]. Every opened binding stays readable
/// (`rows`), so the spike can see why the gate asked (`unread`,
/// `remember_matcher`).
#[derive(Default)]
pub struct MemLedger {
    next: AtomicU64,
    pub rows: Mutex<HashMap<String, Row>>,
    /// Turns the "daemon" expired (`expire_turn`), in order.
    pub expired_turns: Mutex<Vec<u32>>,
}

impl MemLedger {
    pub fn binding(&self, request_id: &str) -> Option<Binding> {
        self.rows
            .lock()
            .unwrap()
            .get(request_id)
            .map(|r| r.binding.clone())
    }
    pub fn status(&self, request_id: &str) -> Option<&'static str> {
        self.rows.lock().unwrap().get(request_id).map(|r| r.status)
    }
}

impl ApprovalLedger for MemLedger {
    fn open_approval(
        &self,
        _thread: &ThreadId,
        _incarnation: u32,
        binding: Binding,
    ) -> BoxFuture<'_, Result<ApprovalTicket, LedgerError>> {
        Box::pin(async move {
            let id = format!("req-{}", self.next.fetch_add(1, Ordering::SeqCst) + 1);
            let ticket = match binding.unread {
                Some(u) => ApprovalTicket::with_unread(id.clone(), u),
                None => ApprovalTicket::new(id.clone(), binding.remember_matcher.is_some()),
            };
            self.rows.lock().unwrap().insert(
                id,
                Row {
                    binding,
                    status: "pending",
                },
            );
            Ok(ticket)
        })
    }

    fn open_question(
        &self,
        _thread: &ThreadId,
        _incarnation: u32,
        _turn: Option<u32>,
    ) -> BoxFuture<'_, Result<ApprovalTicket, LedgerError>> {
        Box::pin(async move {
            let id = format!("q-{}", self.next.fetch_add(1, Ordering::SeqCst) + 1);
            Ok(ApprovalTicket::new(id, false))
        })
    }

    fn resolve(
        &self,
        key: &RequestKey,
        decision: &ApprovalDecision,
        _remember: Option<RememberScope>,
    ) -> BoxFuture<'_, Result<Option<RuleId>, LedgerError>> {
        let id = key.request_id.clone();
        let to = match decision {
            ApprovalDecision::Allow => "approved",
            ApprovalDecision::Deny { .. } => "denied",
        };
        Box::pin(async move {
            let mut rows = self.rows.lock().unwrap();
            let row = rows.get_mut(&id).ok_or(LedgerError::Unknown)?;
            match row.status {
                "pending" => {
                    row.status = to;
                    Ok(None)
                }
                "expired" => Err(LedgerError::Expired),
                _ => Err(LedgerError::AlreadyResolved),
            }
        })
    }

    fn answer(&self, _key: &RequestKey) -> BoxFuture<'_, Result<(), LedgerError>> {
        Box::pin(async { Ok(()) })
    }

    fn redeem(
        &self,
        key: &RequestKey,
        check: &ToolCheck,
    ) -> BoxFuture<'_, Result<(), LedgerError>> {
        let id = key.request_id.clone();
        let sha = input_sha256(check);
        let turn = check.turn;
        Box::pin(async move {
            let mut rows = self.rows.lock().unwrap();
            let row = rows.get_mut(&id).ok_or(LedgerError::Unknown)?;
            match row.status {
                "approved" => {}
                "pending" => return Err(LedgerError::Unknown),
                "expired" => return Err(LedgerError::Expired),
                _ => return Err(LedgerError::AlreadyResolved),
            }
            // `policy::Ledger::redeem`: same turn and same input, or Mismatch.
            if turn != row.binding.turn || sha != row.binding.input_sha256 {
                return Err(LedgerError::Mismatch);
            }
            row.status = "redeemed";
            Ok(())
        })
    }

    fn withdraw(&self, key: &RequestKey) -> BoxFuture<'_, Result<(), LedgerError>> {
        let id = key.request_id.clone();
        Box::pin(async move {
            if let Some(row) = self.rows.lock().unwrap().get_mut(&id)
                && matches!(row.status, "pending" | "approved")
            {
                row.status = "cancelled";
            }
            Ok(())
        })
    }

    fn expire_turn(&self, _thread: &ThreadId, _incarnation: u32, turn: u32) -> BoxFuture<'_, u64> {
        Box::pin(async move {
            self.expired_turns.lock().unwrap().push(turn);
            let mut n = 0;
            for row in self.rows.lock().unwrap().values_mut() {
                if row.binding.turn == turn && matches!(row.status, "pending" | "approved") {
                    row.status = "expired";
                    n += 1;
                }
            }
            n
        })
    }

    fn expire_incarnation(&self, _thread: &ThreadId, _incarnation: u32) -> BoxFuture<'_, u64> {
        Box::pin(async { 0 })
    }

    fn expire_all(&self) -> BoxFuture<'_, u64> {
        Box::pin(async { 0 })
    }
}

// ---------------------------------------------------------------------------
// Gate
// ---------------------------------------------------------------------------

/// The daemon's data and protected paths on Linux, approximated (the store,
/// its WAL siblings, snapshots, logs; the runtime dir). They only matter for
/// hard-deny hits on Atrium's own files.
fn atrium_paths(home: &Path) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let data = home.join(".local/share/atrium");
    let store = data.join("atrium.db");
    let mut wal = store.clone().into_os_string();
    wal.push("-wal");
    let mut shm = store.clone().into_os_string();
    shm.push("-shm");
    let mut journal = store.clone().into_os_string();
    journal.push("-journal");
    let data_paths = vec![
        store,
        wal.into(),
        shm.into(),
        journal.into(),
        data.join("snapshots"),
        data.join("logs"),
    ];
    let runtime = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp"))
        .join("atrium");
    (data_paths, vec![runtime, data])
}

/// The real rev 4 gate for one "thread", the way `sessions.rs` builds it
/// (`SessionGate::new` over a ledger and a rules source), with `cwd` as the
/// thread folder.
pub fn gate(preset: Preset, cwd: &Path, home: &Path, ledger: Arc<MemLedger>) -> Arc<SessionGate> {
    gate_with_rules(preset, cwd, home, ledger, Vec::new())
}

/// Fixed thread rules for the gate (the round 3 D-224 probe).
pub struct StaticRules(pub Vec<Rule>);

impl RulesSource for StaticRules {
    fn snapshot(&self) -> BoxFuture<'_, Option<(u64, Vec<Rule>)>> {
        let rules = self.0.clone();
        Box::pin(async move { Some((1, rules)) })
    }
}

/// A thread Allow rule from `prefix ARGV...` or `exact ARGV...`.
pub fn rule_from_spec(n: usize, spec: &str) -> Option<Rule> {
    use atrium_protocol::agent::ToolKind;
    use atrium_protocol::policy::{RuleDecision, RuleMatcher, RuleOrigin, RuleScope};
    let mut w = spec.split_whitespace();
    let kind = w.next()?;
    let argv: Vec<String> = w.map(str::to_owned).collect();
    let matcher = match kind {
        "prefix" => RuleMatcher::CommandPrefix { argv },
        "exact" => RuleMatcher::CommandExact { argv },
        _ => return None,
    };
    Some(Rule {
        id: RuleId(format!("probe-{n}")),
        scope: RuleScope::Thread {
            thread_id: ThreadId("spike".into()),
        },
        tool_kind: ToolKind::Execute,
        tool_name: None,
        matcher,
        path_scope: None,
        decision: RuleDecision::Allow,
        origin: RuleOrigin::Settings,
        created_at_ms: 0,
    })
}

/// Reads a rules file: one thread Allow rule per line, `prefix ARGV...` or
/// `exact ARGV...`; `#` starts a comment. Returns each rule with its spec
/// sanitized for output (the home directory shown as `~`).
pub fn load_rules(path: &Path, home: &Path) -> Result<Vec<(String, Rule)>, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("rules file unreadable: {}", e.kind()))?;
    let home_s = home.to_string_lossy().into_owned();
    let mut out = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let l = line.split('#').next().unwrap_or("").trim();
        if l.is_empty() {
            continue;
        }
        let rule = rule_from_spec(n, l)
            .ok_or_else(|| format!("rules line {}: expected `prefix|exact ARGV...`", n + 1))?;
        let shown = if home_s.is_empty() {
            l.to_owned()
        } else {
            l.replace(&home_s, "~")
        };
        out.push((shown, rule));
    }
    if out.is_empty() {
        return Err("rules file has no rules".into());
    }
    Ok(out)
}

/// [`gate`] with thread rules.
pub fn gate_with_rules(
    preset: Preset,
    cwd: &Path,
    home: &Path,
    ledger: Arc<MemLedger>,
    rules: Vec<Rule>,
) -> Arc<SessionGate> {
    let (data, protected) = atrium_paths(home);
    Arc::new(SessionGate::new(
        SessionGateConfig {
            thread: ThreadId("spike".into()),
            incarnation: 1,
            cwd: cwd.to_path_buf(),
            home: home.to_path_buf(),
            atrium_data_paths: data,
            atrium_protected_paths: protected,
            preset,
            provider: Provider::Claude,
        },
        ledger,
        Arc::new(StaticRules(rules)),
    ))
}

// ---------------------------------------------------------------------------
// Redaction
// ---------------------------------------------------------------------------

/// A command's shape: its first word (basename), and the flags of the first
/// unit (`-x`, `--long`, values dropped), capped. Never an operand, a path or
/// a value. `git` and `cargo` keep their subcommand, which is not data.
///
/// A leading directory change keeps its place and drops its directory:
/// `cd <dir> && git status --short` → `cd <dir> && git status --short`.
pub fn command_shape(line: &str) -> String {
    let units: Vec<&str> = line
        .split(['\n', ';', '|', '&'])
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.starts_with('#'))
        .filter(|s| {
            // not a bare assignment
            !s.split_whitespace()
                .all(|w| w.contains('=') && !w.starts_with('-'))
        })
        .collect();
    let Some(first) = units.first() else {
        return "<empty>".into();
    };
    let w0 = first.split_whitespace().next().unwrap_or("");
    if matches!(w0, "cd" | "pushd") {
        let rest = units
            .get(1)
            .map(|u| unit_shape(u))
            .unwrap_or_else(|| "<end>".into());
        return format!("{w0} <dir> && {rest}");
    }
    unit_shape(first)
}

fn unit_shape(first_unit: &str) -> String {
    let first_unit = first_unit.trim_start_matches(['(', '{', ' ']);
    let mut words = first_unit.split_whitespace().peekable();
    // Skip leading NAME=value assignments.
    while let Some(w) = words.peek() {
        if w.contains('=') && !w.starts_with('-') && !w.starts_with('=') {
            words.next();
        } else {
            break;
        }
    }
    let Some(cmd) = words.next() else {
        return "<empty>".into();
    };
    let base = cmd.rsplit('/').next().unwrap_or(cmd);
    let safe_word = |w: &str| {
        w.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
            && w.len() <= 24
    };
    let mut out = if safe_word(base) {
        base.to_owned()
    } else {
        "<word>".into()
    };
    let mut sub_taken = false;
    let mut flags: Vec<String> = Vec::new();
    for w in words {
        if let Some(rest) = w.strip_prefix("--") {
            let name = rest.split('=').next().unwrap_or("");
            if safe_word(name) && !name.is_empty() {
                flags.push(format!("--{name}"));
            }
        } else if let Some(rest) = w.strip_prefix('-') {
            if !rest.is_empty()
                && rest.len() <= 4
                && rest.chars().all(|c| c.is_ascii_alphanumeric())
            {
                flags.push(format!("-{rest}"));
            }
        } else if !sub_taken
            && matches!(
                base,
                "git" | "cargo" | "gh" | "pnpm" | "npm" | "scripts/agent-run"
            )
            && w.chars().all(|c| c.is_ascii_lowercase() || c == '-')
            && w.len() <= 16
        {
            out.push(' ');
            out.push_str(w);
            sub_taken = true;
        }
        if flags.len() >= 4 {
            break;
        }
    }
    flags.dedup();
    for f in flags {
        out.push(' ');
        out.push_str(&f);
    }
    out
}

/// Short, stable id for a value the report must not show.
pub fn short_hash(s: &str) -> String {
    use sha2::{Digest, Sha256};
    let d = Sha256::digest(s.as_bytes());
    d.iter().take(4).map(|b| format!("{b:02x}")).collect()
}
