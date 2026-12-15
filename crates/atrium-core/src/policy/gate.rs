//! `SessionGate`: one session's `ToolGate`. Evaluates rev 4 policy using
//! `v4::paths::FsResolver` (its only filesystem access), opens and redeems
//! ledger entries.

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};

use atrium_agents::{ApprovalTicket, BoxFuture, GateDecision, ToolCheck, ToolGate};
use atrium_protocol::agent::{Provider, UnreadNotice};
use atrium_protocol::policy::{
    HARD_DENY_DEFAULTS, PolicyContext, Preset, Rule, RuleMatcher, RuleOrigin, ToolSubject,
};
use atrium_protocol::thread::ThreadId;

use super::limits;
use super::model::{ComputeBudget, FoldRules, FsCaps, ProtectedSet};
use super::v4;
use super::{SessionGate, input_sha256};
use crate::{ApprovalLedger, Binding, PolicyInput, PolicyVerdict, RequestKey, Store};

/// Where a gate reads the current rules from: `(revision, rules)`. `None`
/// when they can't be read; the gate then denies.
pub trait RulesSource: Send + Sync {
    fn snapshot(&self) -> BoxFuture<'_, Option<(u64, Vec<Rule>)>>;
}

/// [`RulesSource`] over the store.
pub struct StoreRules(pub Arc<dyn Store>);

impl RulesSource for StoreRules {
    fn snapshot(&self) -> BoxFuture<'_, Option<(u64, Vec<Rule>)>> {
        Box::pin(async move { self.0.rules().await.ok() })
    }
}

/// What a gate is for: one thread, one incarnation.
#[derive(Debug, Clone)]
pub struct SessionGateConfig {
    pub thread: ThreadId,
    pub incarnation: u32,
    /// Absolute, symlinks resolved.
    pub cwd: PathBuf,
    pub home: PathBuf,
    pub atrium_data_paths: Vec<PathBuf>,
    pub atrium_protected_paths: Vec<PathBuf>,
    pub preset: Preset,
    pub provider: Provider,
    /// M2 stage 1 (S1): the thread's folder, resolved: the worktree's path
    /// (the root for a `Main` worktree). `None` for Home threads.
    pub folder: Option<PathBuf>,
    /// M2 stage 1 (S1): the worktree's gitdir and the common dir, resolved.
    /// Empty for Home threads.
    pub git_dirs: Vec<PathBuf>,
    /// M2 stage 1 (S1). `None` for Home threads.
    pub workspace_id: Option<atrium_protocol::workspace::WorkspaceId>,
}

pub(super) const MAX_HOPS: u8 = 40;

fn expand_home(word: &str, home: &Path, cwd: &Path) -> String {
    let h = home.to_string_lossy();
    let c = cwd.to_string_lossy();
    if let Some(after) = word.strip_prefix('~') {
        let (name, rest) = match after.find('/') {
            Some(i) => (&after[..i], &after[i..]),
            None => (after, ""),
        };
        let user = home.file_name().map(|n| n.to_string_lossy().into_owned());
        if name.is_empty() || user.as_deref() == Some(name) {
            return format!("{h}{rest}");
        }
        if name == "+" || name == "-" {
            return format!("{c}{rest}");
        }
        return word.to_string();
    }
    for (var, val) in [
        ("$HOME", &*h),
        ("${HOME}", &*h),
        ("$PWD", &*c),
        ("${PWD}", &*c),
    ] {
        if let Some(rest) = word.strip_prefix(var)
            && (rest.is_empty() || rest.starts_with('/'))
        {
            return format!("{val}{rest}");
        }
    }
    word.to_string()
}

fn normalize(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::ParentDir => {
                if !out.pop() && !out.has_root() {
                    out.push("..");
                }
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    if out.as_os_str().is_empty() {
        out.push(".");
    }
    out
}

/// Absolute path with the deepest existing ancestor canonicalized and the
/// rest appended (dangling symlinks are followed by hand).
pub fn fs_resolve(word: &str, cwd: &Path, home: &Path) -> PathBuf {
    let w = expand_home(word, home, cwd);
    let p = Path::new(&w);
    let abs = if p.is_absolute() {
        p.to_path_buf()
    } else {
        cwd.join(p)
    };
    resolve_fs(&abs, 0)
}

/// An absolute `path` resolved exactly as the gate resolves the target of a
/// write (the rev 4 resolver: links followed, dangling ones expanded, `..`
/// applied, the missing rest appended), for the folders that are protected
/// whole by prefix (D-234, CR-26): a write that resolves inside one then
/// can't spell it differently. `None` when the resolver can't establish it
/// (an error, a link chain too deep, a budget): the caller fails closed.
pub fn resolve_protected_prefix(path: &Path) -> Option<PathBuf> {
    let raw = path_to_bytes(path);
    let mut caps = FsCaps::with_default_limits();
    let mut budget = ComputeBudget::with_default_limits();
    let target = v4::paths::resolve_literal(
        &raw,
        b"/",
        b"/",
        super::model::TargetOrigin::SubjectPath { path_index: 0 },
        super::model::AccessMode::Write,
        &v4::paths::FsResolver::new(),
        &mut caps,
        &mut budget,
    )
    .ok()?;
    match target.resolution {
        super::model::TargetResolution::Resolved { canonical, .. } => {
            #[cfg(unix)]
            {
                use std::os::unix::ffi::OsStringExt;
                Some(PathBuf::from(OsString::from_vec(canonical)))
            }
            #[cfg(not(unix))]
            {
                String::from_utf8(canonical).ok().map(PathBuf::from)
            }
        }
        super::model::TargetResolution::Unread(_) => None,
    }
}

/// The first folder on the way to an absolute `path` that denies the user
/// the search permission (`EACCES`), found component by component with the
/// gate's resolver primitives (`lstat`, `readlink`), following symlink
/// targets (a link's target is walked from where the link is, or from `/`).
/// For a unit folder [`resolve_protected_prefix`] couldn't establish: that
/// folder is protected too, so a gated chmod, rename or write on it is
/// refused (D-237). `None` when no such folder is found (a loop, too deep a
/// chain, a missing component, another error): the caller fails closed.
pub fn find_traversal_blocker(path: &Path) -> Option<PathBuf> {
    walk_unit_path(path).0
}

/// Every symbolic link met while walking an absolute `path` (D-238), each at
/// its real location, from the same walk as [`find_traversal_blocker`]: an
/// ancestor link, and each link in a link's target chain. The walk stops
/// where it can't go on (a folder denying the search, a missing component, a
/// loop), keeping the links found so far. A gated `rm`, `mv`, `ln -sf` or
/// write on one could redirect the unit folder, so each is protected as an
/// exact `atrium-self` path.
pub fn unit_path_links(path: &Path) -> Vec<PathBuf> {
    walk_unit_path(path).1
}

/// The first component of an absolute `path` that doesn't exist (D-239), at
/// its real location (links met on the way followed). A gated `mkdir`,
/// `ln -s` or write that creates it could make it a link elsewhere and
/// redirect the unit folder, so it is protected as an `atrium-self` path.
/// `None` when every component exists, or the walk stopped earlier.
pub fn first_missing_component(path: &Path) -> Option<PathBuf> {
    walk_unit_path(path).2
}

/// (blocking folder, links met, first missing component) of a walk.
type UnitWalk = (Option<PathBuf>, Vec<PathBuf>, Option<PathBuf>);

fn walk_unit_path(path: &Path) -> UnitWalk {
    use super::model::{FileType, FsIoError, ResolveError};
    use std::collections::VecDeque;
    use v4::paths::{FsResolver, PathResolver};
    let resolver = FsResolver::new();
    let mut caps = FsCaps::with_default_limits();
    let mut budget = ComputeBudget::with_default_limits();
    let split = |bytes: &[u8]| -> VecDeque<Vec<u8>> {
        bytes
            .split(|&b| b == b'/')
            .filter(|s| !s.is_empty())
            .map(<[u8]>::to_vec)
            .collect()
    };
    let mut queue = split(&path_to_bytes(path));
    let mut current: Vec<u8> = b"/".to_vec();
    let mut hops = 0u8;
    let to_path = |bytes: Vec<u8>| -> PathBuf {
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStringExt;
            PathBuf::from(OsString::from_vec(bytes))
        }
        #[cfg(not(unix))]
        PathBuf::from(String::from_utf8_lossy(&bytes).into_owned())
    };
    let mut links: Vec<PathBuf> = Vec::new();
    while let Some(segment) = queue.pop_front() {
        if segment == b"." {
            continue;
        }
        if segment == b".." {
            while current.len() > 1 && current.last() != Some(&b'/') {
                current.pop();
            }
            if current.len() > 1 {
                current.pop();
            }
            continue;
        }
        let mut next = current.clone();
        if next.last() != Some(&b'/') {
            next.push(b'/');
        }
        next.extend_from_slice(&segment);
        match resolver.lstat(&next, &mut caps, &mut budget) {
            Ok(meta) if meta.file_type == FileType::Symlink => {
                links.push(to_path(next.clone()));
                hops += 1;
                if hops > MAX_HOPS {
                    return (None, links, None);
                }
                let Ok(target) = resolver.read_link(&next, &mut caps, &mut budget) else {
                    return (None, links, None);
                };
                if target.first() == Some(&b'/') {
                    current = b"/".to_vec();
                }
                let mut rest = split(&target);
                rest.extend(queue);
                queue = rest;
            }
            Ok(_) => current = next,
            Err(ResolveError::Io(FsIoError::PermissionDenied)) => {
                return (Some(to_path(current)), links, None);
            }
            Err(ResolveError::NotFound) => return (None, links, Some(to_path(next))),
            Err(_) => return (None, links, None),
        }
    }
    (None, links, None)
}

fn resolve_fs(p: &Path, hops: u8) -> PathBuf {
    let mut head = p.to_path_buf();
    let mut tail: Vec<OsString> = vec![];
    let base = loop {
        match std::fs::canonicalize(&head) {
            Ok(c) => break c,
            Err(_) => {
                if hops < MAX_HOPS
                    && let Ok(md) = std::fs::symlink_metadata(&head)
                    && md.is_symlink()
                    && let Ok(t) = std::fs::read_link(&head)
                {
                    let target = if t.is_absolute() {
                        t
                    } else {
                        head.parent().unwrap_or(Path::new("/")).join(t)
                    };
                    break resolve_fs(&normalize(&target), hops + 1);
                }
                match head.file_name() {
                    Some(n) => {
                        tail.push(n.to_owned());
                        head.pop();
                    }
                    None => {
                        let n = normalize(&head);
                        if n == head || hops >= MAX_HOPS {
                            break head;
                        }
                        // `missing/..`: start over on the cleaned-up path
                        let mut rebuilt = n;
                        for t in tail.into_iter().rev() {
                            rebuilt.push(t);
                        }
                        return resolve_fs(&rebuilt, hops + 1);
                    }
                }
            }
        }
    };
    let mut out = base;
    for t in tail.into_iter().rev() {
        out.push(t);
    }
    out
}

fn deny_reason(id: &str) -> String {
    let d = HARD_DENY_DEFAULTS.iter().find(|d| d.id == id);
    format!("Always blocked ({id}): {}", d.map_or("", |d| d.description))
}

#[cfg(unix)]
fn path_to_bytes(p: &Path) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;
    p.as_os_str().as_bytes().to_vec()
}

#[cfg(not(unix))]
fn path_to_bytes(p: &Path) -> Vec<u8> {
    p.as_os_str().as_encoded_bytes().to_vec()
}

fn precheck_too_large(check: &ToolCheck) -> bool {
    match &check.subject {
        // §1 step 1, §8 (M1-52 m1): the line and the directory it runs in
        ToolSubject::Command { line, cwd } => {
            line.len() > limits::MAX_BYTES
                || cwd.as_deref().is_some_and(|c| c.len() > limits::MAX_BYTES)
        }
        // the count of paths, their total bytes (M1-52 m1), and the glob
        ToolSubject::Paths { paths, glob, .. } => {
            paths.len() > limits::MAX_USES
                || v4::evaluate::paths_too_large(paths)
                || glob.as_deref().is_some_and(|g| g.len() > limits::MAX_BYTES)
        }
        ToolSubject::Fetch { url } => url.len() > limits::MAX_BYTES,
        ToolSubject::Mcp { .. } | ToolSubject::Unknown => {
            v4::evaluate::json_input_too_large(&check.input)
        }
        ToolSubject::None => false,
    }
}

pub struct Evaluated {
    pub verdict: PolicyVerdict,
    pub remember_matcher: Option<RuleMatcher>,
    pub unread: Option<UnreadNotice>,
}

fn evaluate_sync(
    c: &SessionGateConfig,
    check: &ToolCheck,
    rules: &[Rule],
    preset: Preset,
    budget_limits: Option<(u64, usize)>,
    protected_prefixes: &[PathBuf],
    prefixes_incomplete: bool,
) -> Result<Evaluated, String> {
    if precheck_too_large(check) {
        return Ok(Evaluated {
            verdict: PolicyVerdict::Deny {
                reason: "too large to check".into(),
                rule: None,
            },
            remember_matcher: None,
            unread: None,
        });
    }

    let input = PolicyInput {
        check,
        thread: &c.thread,
        provider: c.provider,
        cwd: &c.cwd,
        home: &c.home,
        atrium_data_paths: &c.atrium_data_paths,
        atrium_protected_paths: &c.atrium_protected_paths,
        resolved_paths: &[],
        preset,
        folder: c.folder.as_deref(),
        git_dirs: &c.git_dirs,
        workspace_id: c.workspace_id.as_ref(),
    };

    let resolver = v4::paths::FsResolver::new();
    // One compute and allocation budget for the whole call, created before
    // discovery and shared by every stage (§8; integrated review 1, finding
    // 3); the Deny reserve comes out of it now, so a winning Deny is still
    // found once discovery or evaluation exhausts the rest. The protected
    // set's walks keep their own filesystem caps (§5's walk caps make an
    // Unread, not an Exhausted).
    let mut budget = match budget_limits {
        None => ComputeBudget::with_default_limits(),
        Some((units, alloc)) => ComputeBudget::new(units, alloc),
    };
    budget.reserve_for_deny();
    let mut protected_caps = FsCaps::with_default_limits();
    let home_bytes = path_to_bytes(&c.home);
    let cwd_bytes = path_to_bytes(&c.cwd);
    let data_bytes: Vec<Vec<u8>> = c
        .atrium_data_paths
        .iter()
        .map(|p| path_to_bytes(p))
        .collect();
    let prot_bytes: Vec<Vec<u8>> = c
        .atrium_protected_paths
        .iter()
        .map(|p| path_to_bytes(p))
        .collect();

    // D-234: folders protected whole by resolved prefix. They join the
    // protected names after the set is built, so the builder never lists them
    // or their ancestors: no identity, no gap, only the name match.
    let prefix_bytes: Vec<Vec<u8>> = protected_prefixes
        .iter()
        .map(|p| path_to_bytes(p))
        .collect();
    let mut protected = match v4::paths::sensitive::build_protected_set(
        &home_bytes,
        &cwd_bytes,
        data_bytes.clone(),
        prot_bytes.clone(),
        FoldRules::REV4,
        &resolver,
        &mut protected_caps,
        &mut budget,
    ) {
        Ok(p) => p,
        Err(e) => {
            // The protected set could not be built: no identity is known, so
            // the call is Exhausted (Ask in every setting, §2). A higher step
            // of §1 still decides (§8; P5 review 1, finding 9): one
            // evaluation against the names alone, seeded with the Exhausted
            // part, so a hit found by name or by the best-effort pass, a
            // size limit, or a winning Deny rule decides (review 2,
            // finding 8).
            let names_only = ProtectedSet {
                home: home_bytes,
                cwd: cwd_bytes,
                atrium_data_paths: data_bytes,
                atrium_protected_paths: prot_bytes.into_iter().chain(prefix_bytes).collect(),
                folds: FoldRules::REV4,
                atrium_prefix_count: protected_prefixes.len(),
                ..ProtectedSet::default()
            };
            let eval = v4::evaluate::evaluate_call_exhausted(
                &input,
                rules,
                &names_only,
                &resolver,
                e.reason,
                &mut budget,
            );
            return Ok(Evaluated {
                verdict: eval.verdict,
                remember_matcher: None,
                unread: Some(UnreadNotice::Exhausted),
            });
        }
    };

    if prefixes_incomplete {
        // The folders couldn't all be found (D-234, M1-64 round 3): any
        // write could be into one, so every non-Read target is Unread.
        protected.identity_gaps.push(super::model::IdentityGap {
            reason: super::model::UnreadReason::UnresolvablePath {
                path: b"systemd user unit folders".to_vec(),
            },
            scope: super::model::GapScope::AnyTarget,
            write_only: true,
        });
    }
    protected.atrium_prefix_count = prefix_bytes.len();
    protected.atrium_protected_paths.extend(prefix_bytes);
    let eval =
        v4::evaluate::evaluate_call_with_budget(&input, rules, &protected, &resolver, &mut budget);
    let unread = v4::evaluate::unread_notice_for_outcome(&eval.outcome);
    let remember_matcher = if unread.is_some() {
        None
    } else {
        eval.remember_matcher
    };

    Ok(Evaluated {
        verdict: eval.verdict,
        remember_matcher,
        unread,
    })
}

impl SessionGate {
    /// A gate for one session. It evaluates rev 4 itself on the real
    /// filesystem; it takes no `PolicyEngine` (CR-P5-3 option (b), D-182).
    pub fn new(
        config: SessionGateConfig,
        ledger: Arc<dyn ApprovalLedger>,
        rules: Arc<dyn RulesSource>,
    ) -> Self {
        let preset = Mutex::new(config.preset);
        Self {
            config,
            preset,
            ledger,
            rules,
            opened: Mutex::new(HashMap::new()),
            budget_limits: None,
            protected_prefixes: Vec::new(),
            protected_prefixes_incomplete: false,
        }
    }

    /// D-234: protects each folder in `prefixes` whole, by resolved path
    /// prefix: a write that resolves inside one is HardDeny `atrium-self`.
    /// The folders are never listed, and neither are their ancestors, so a
    /// missing, huge or unreadable one costs ordinary calls nothing. Paths are
    /// absolute and resolved, and compared as written (case-sensitive).
    #[must_use]
    pub fn with_protected_prefixes(mut self, prefixes: Vec<PathBuf>) -> Self {
        self.protected_prefixes = prefixes;
        self
    }

    /// The prefixes are incomplete (the unit folders could not be discovered,
    /// as opposed to there being none): every non-Read target is a
    /// non-rememberable Ask, except under FullAccess, which runs it (D-P005).
    #[must_use]
    pub fn with_protected_prefixes_incomplete(mut self, incomplete: bool) -> Self {
        self.protected_prefixes_incomplete = incomplete;
        self
    }

    /// Test only (D-177 item 1): a gate whose calls run on a compute budget
    /// of `units` and `alloc_bytes` instead of the frozen `limits` values, so
    /// §13's properties 3 and 4 run through the gate. Everything else is
    /// [`SessionGate::new`]; production never calls this.
    #[doc(hidden)]
    pub fn with_budget_limits(
        config: SessionGateConfig,
        ledger: Arc<dyn ApprovalLedger>,
        rules: Arc<dyn RulesSource>,
        units: u64,
        alloc_bytes: usize,
    ) -> Self {
        Self {
            budget_limits: Some((units, alloc_bytes)),
            ..Self::new(config, ledger, rules)
        }
    }

    /// Changes the preset for later checks. Approvals opened under another
    /// preset are re-evaluated when redeemed.
    pub fn set_preset(&self, preset: Preset) {
        if let Ok(mut p) = self.preset.lock() {
            *p = preset;
        }
    }

    fn preset(&self) -> Option<Preset> {
        self.preset.lock().ok().map(|p| *p)
    }

    /// Path resolution touches the filesystem, so it runs on the blocking
    /// pool; a panic anywhere in it becomes an error (the caller denies).
    async fn evaluate(
        &self,
        check: &ToolCheck,
        rules: &[Rule],
        preset: Preset,
    ) -> Result<Evaluated, String> {
        let cfg = self.config.clone();
        let check = check.clone();
        let rules = rules.to_vec();
        let limits = self.budget_limits;
        let prefixes = self.protected_prefixes.clone();
        let incomplete = self.protected_prefixes_incomplete;
        tokio::task::spawn_blocking(move || {
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                evaluate_sync(&cfg, &check, &rules, preset, limits, &prefixes, incomplete)
            }))
            .map_err(|_| "internal error while checking".to_string())?
        })
        .await
        .map_err(|e| format!("internal error while checking: {e}"))?
    }

    async fn do_check(&self, check: &ToolCheck) -> Result<GateDecision, String> {
        let (rev, rules) = self.rules.snapshot().await.ok_or("rules unavailable")?;
        let preset = self.preset().ok_or("preset unavailable")?;
        let e = self.evaluate(check, &rules, preset).await?;
        match &e.verdict {
            PolicyVerdict::Allow { .. } => Ok(GateDecision::Allow),
            PolicyVerdict::Deny { reason, .. } => Ok(GateDecision::Deny {
                reason: reason.clone(),
            }),
            PolicyVerdict::HardDeny { id } => Ok(GateDecision::Deny {
                reason: deny_reason(id),
            }),
            PolicyVerdict::Ask => {
                let context = PolicyContext {
                    rules_revision: rev,
                    preset,
                };
                let binding = Binding {
                    turn: check.turn,
                    tool_name: check.name.clone(),
                    tool_kind: check.kind,
                    input_sha256: input_sha256(check),
                    context,
                    title: check.title.clone(),
                    remember_matcher: e.remember_matcher,
                    unread: e.unread,
                };
                let ticket = self
                    .ledger
                    .open_approval(&self.config.thread, self.config.incarnation, binding)
                    .await
                    .map_err(|e| e.to_string())?;
                self.opened
                    .lock()
                    .map_err(|_| "gate state poisoned")?
                    .insert(ticket.request_id.clone(), context);
                Ok(GateDecision::Ask { ticket })
            }
        }
    }

    async fn do_redeem(
        &self,
        ticket: &ApprovalTicket,
        check: &ToolCheck,
    ) -> Result<GateDecision, String> {
        let key = RequestKey {
            thread: self.config.thread.clone(),
            incarnation: self.config.incarnation,
            request_id: ticket.request_id.clone(),
        };
        let (_rev, rules) = self.rules.snapshot().await.ok_or("rules unavailable")?;
        let preset = self.preset().ok_or("preset unavailable")?;
        let known = self
            .opened
            .lock()
            .map_err(|_| "gate state poisoned")?
            .get(&ticket.request_id)
            .copied();
        if known.is_none() {
            return Err("unknown approval".into());
        }
        // Without the rule this approval's own "always…" created.
        let others: Vec<Rule> = rules
            .into_iter()
            .filter(|r| !matches!(&r.origin, RuleOrigin::Approval { request_id } if *request_id == ticket.request_id))
            .collect();
        // Always evaluated, so a symlink swapped since the approval, a deny
        // rule added meanwhile or a changed preset can't reach a blocked
        // place. `Ask` is fine: the user already approved this call.
        let e = self.evaluate(check, &others, preset).await?;
        match e.verdict {
            PolicyVerdict::HardDeny { id } => {
                let _ = self.ledger.withdraw(&key).await;
                return Ok(GateDecision::Deny {
                    reason: deny_reason(id),
                });
            }
            PolicyVerdict::Deny { reason, .. } => {
                let _ = self.ledger.withdraw(&key).await;
                return Ok(GateDecision::Deny { reason });
            }
            PolicyVerdict::Allow { .. } | PolicyVerdict::Ask => {}
        }
        self.ledger
            .redeem(&key, check)
            .await
            .map_err(|e| e.to_string())?;
        if let Ok(mut m) = self.opened.lock() {
            m.remove(&ticket.request_id);
        }
        Ok(GateDecision::Allow)
    }

    /// Withdraws an open ticket as cancelled, freeing its ledger slot and
    /// preventing future redemption. Idempotent: resolved, redeemed, or
    /// unknown tickets are a no-op and never fail the turn.
    pub async fn withdraw(&self, ticket: &ApprovalTicket) {
        let key = RequestKey {
            thread: self.config.thread.clone(),
            incarnation: self.config.incarnation,
            request_id: ticket.request_id.clone(),
        };
        if let Ok(mut m) = self.opened.lock() {
            m.remove(&ticket.request_id);
        }
        let _ = self.ledger.withdraw(&key).await;
    }
}

impl ToolGate for SessionGate {
    fn check<'a>(&'a self, check: &'a ToolCheck) -> BoxFuture<'a, GateDecision> {
        Box::pin(async move {
            self.do_check(check)
                .await
                .unwrap_or_else(|reason| GateDecision::Deny { reason })
        })
    }

    fn redeem<'a>(
        &'a self,
        ticket: &'a ApprovalTicket,
        check: &'a ToolCheck,
    ) -> BoxFuture<'a, GateDecision> {
        Box::pin(async move {
            self.do_redeem(ticket, check)
                .await
                .unwrap_or_else(|reason| GateDecision::Deny { reason })
        })
    }

    fn question_ticket(&self, turn: Option<u32>) -> BoxFuture<'_, Option<ApprovalTicket>> {
        Box::pin(async move {
            self.ledger
                .open_question(&self.config.thread, self.config.incarnation, turn)
                .await
                .ok()
        })
    }

    fn withdraw<'a>(&'a self, ticket: &'a ApprovalTicket) -> BoxFuture<'a, ()> {
        Box::pin(self.withdraw(ticket))
    }
}
