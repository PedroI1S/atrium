//! Workspace authority and ordering. Take at most one waiting root lock,
//! then Edit, then (briefly) the hub. Never run git, wait for a root or
//! await anything under the hub. Multi-root removal only tries locks.
//! No other store writer calls back into this module.
#[cfg(test)]
mod admission_tests;
pub(crate) mod config;
mod discovery;
pub(crate) use discovery::summary as tree_summary;
mod registration;
#[cfg(test)]
pub(crate) mod tests;

use std::collections::HashMap;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use atrium_core::{RootRecord, WorkspaceRecord, WorkspaceStore};
use atrium_git::Git;
use atrium_host::supervise::CancelToken;
use atrium_protocol::git::GitOpId;
use atrium_protocol::limits::*;
use atrium_protocol::policy::Preset;
use atrium_protocol::wire::{DaemonCommand, ErrorCode, ServerMessage};
use atrium_protocol::workspace::*;
use serde_json::{Value, json};
use tokio::sync::{Mutex, MutexGuard, OwnedMutexGuard, Semaphore};
use tokio::time::timeout;

use crate::blocks::{self, Action, Recorder};
use crate::conn::Conn;
use crate::{Failure, Inner, Options, Phase, StartError, failure, store_failure};

pub(crate) struct State {
    pub(crate) store: Arc<dyn WorkspaceStore>,
    gate: Mutex<()>,
    registration: Mutex<()>,
    locks: std::sync::Mutex<HashMap<RootId, Weak<Mutex<()>>>>,
    hooks: PathBuf,
    pub(crate) slots_root: PathBuf,
    jobs: Arc<Semaphore>,
    stop: CancelToken,
    /// Cancelled when `stop_all` waits no longer.
    over: CancelToken,
    /// Set when `stop_all` waits no longer: no process is recorded any more.
    closed: AtomicBool,
    // Private stage state stays in the owning module. No callbacks from
    // those modules may keep a strong reference back to Inner.
    pub(crate) worktrees: crate::worktrees::State,
    pub(crate) git_ops: crate::git_ops::State,
    #[allow(dead_code)]
    pub(crate) checks: crate::checks::State,
}

impl State {
    pub(crate) fn new(
        store: Arc<dyn WorkspaceStore>,
        options: &Options,
    ) -> Result<Self, StartError> {
        let hooks = options.paths.data_dir.canonicalize()?.join("empty-hooks");
        #[cfg(target_os = "macos")]
        let cache = options.home.join("Library/Caches/Atrium");
        #[cfg(not(target_os = "macos"))]
        let cache = std::env::var_os("XDG_CACHE_HOME")
            .map(PathBuf::from)
            .filter(|p| {
                p.is_absolute()
                    && std::env::var_os("HOME").as_deref() == Some(options.home.as_os_str())
            })
            .unwrap_or_else(|| options.home.join(".cache"));
        Ok(Self {
            slots_root: crate::resolved(&cache).join("atrium"),
            store,
            gate: Mutex::new(()),
            registration: Mutex::new(()),
            locks: Default::default(),
            hooks,
            jobs: Arc::new(Semaphore::new(MAX_CONNECTIONS)),
            stop: Default::default(),
            over: Default::default(),
            closed: Default::default(),
            worktrees: Default::default(),
            git_ops: Default::default(),
            checks: Default::default(),
        })
    }

    /// For a command: its own deadline bounds the wait, and a stop ends it.
    /// Serialize the final checks, store transaction and synchronous post.
    /// Release before calling git, the runner, or a long-running task.
    pub(crate) async fn edit_until<'a>(
        &'a self,
        inner: &'a Inner,
        until: Instant,
    ) -> Result<Edit<'a>, Failure> {
        let guard = before(&self.stop, until, async { Ok(self.gate.lock().await) }).await?;
        Ok(Edit {
            inner,
            _guard: guard,
        })
    }

    /// The same for what must be stored whatever the client or a stop does:
    /// a process, the end of an operation or a run, recovery.
    pub(crate) async fn edit<'a>(&'a self, inner: &'a Inner) -> Result<Edit<'a>, Failure> {
        let guard = timeout(COMMAND_DEADLINE, self.gate.lock())
            .await
            .map_err(|_| deadline())?;
        Ok(Edit {
            inner,
            _guard: guard,
        })
    }

    /// The same for who records a process. `stop` ends the wait at once, as
    /// the record would be refused.
    pub(crate) async fn edit_to_start<'a>(
        &'a self,
        inner: &'a Inner,
        stop: &CancelToken,
    ) -> Result<Edit<'a>, Failure> {
        let until = Instant::now() + COMMAND_DEADLINE;
        before(stop, until, self.edit(inner)).await
    }

    /// Cancelled when the daemon stops. The cancel of a command's reads.
    pub(crate) fn stop_token(&self) -> &CancelToken {
        &self.stop
    }
    /// The cancel of a cleanup: a stop doesn't end it, but it doesn't outlive
    /// the time that the stop has for it either.
    pub(crate) fn cleanup_token(&self) -> &CancelToken {
        &self.over
    }
    pub(crate) fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    fn root_lock(&self, id: &RootId) -> Arc<Mutex<()>> {
        let mut locks = self
            .locks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        locks.retain(|_, v| v.strong_count() != 0);
        if let Some(lock) = locks.get(id).and_then(Weak::upgrade) {
            return lock;
        }
        let lock = Arc::new(Mutex::new(()));
        locks.insert(id.clone(), Arc::downgrade(&lock));
        lock
    }
}

/// Only RootWrite constructs a write scope. A method that omits or
/// changes a locked worktree in its ProcessOwner is refused at intent.
pub(crate) struct WriteScope {
    root: RootId,
    tree: Option<WorktreeId>,
}

impl WriteScope {
    pub(crate) fn permits(&self, root: &RootId, tree: Option<&WorktreeId>) -> bool {
        &self.root == root
            && self
                .tree
                .as_ref()
                .is_none_or(|expected| Some(expected) == tree)
    }
}

/// B moves this guard into the operation task. Cancel the GitCtx token and
/// await the git future to completion before dropping the guard (CR-38).
#[must_use]
pub(crate) struct RootWrite {
    _lock: OwnedMutexGuard<()>,
    git: Arc<Git>,
}

impl RootWrite {
    /// `until` bounds both waits, and a stop ends them.
    pub(crate) async fn acquire(
        inner: &Arc<Inner>,
        id: &RootId,
        tree: Option<&WorktreeId>,
        until: Instant,
    ) -> Result<Self, Failure> {
        let lock = inner.ws.root_lock(id).lock_owned();
        let lock = before(&inner.ws.stop, until, async { Ok(lock.await) }).await?;
        // A removal may have won while we waited for this root. Check
        // again under the same gate that protects the store deletion.
        let _edit = inner.ws.edit_until(inner, until).await?;
        available(inner, until)?;
        blocks::write_target(inner, id, tree)?;
        blocks::check(inner, Action::Write(id, tree))?;
        Ok(Self {
            _lock: lock,
            git: Arc::new(git(
                inner,
                Recorder::new(
                    inner,
                    Some(WriteScope {
                        root: id.clone(),
                        tree: tree.cloned(),
                    }),
                ),
            )),
        })
    }
    pub(crate) fn git(&self) -> &Arc<Git> {
        &self.git
    }
}

fn git(inner: &Arc<Inner>, recorder: Arc<Recorder>) -> Git {
    let mut env = vec![("HOME".into(), inner.options.home.as_os_str().to_owned())];
    // Embedded daemons with a private home must not consult the host's
    // system/global git configuration (including XDG overrides).
    if std::env::var_os("HOME").as_deref() != Some(inner.options.home.as_os_str()) {
        env.push(("GIT_CONFIG_GLOBAL".into(), "/dev/null".into()));
        env.push(("GIT_CONFIG_NOSYSTEM".into(), "1".into()));
    }
    Git::new(None, env, inner.ws.hooks.clone(), recorder)
}

pub(crate) fn git_read(inner: &Arc<Inner>) -> Git {
    git(inner, Recorder::new(inner, None))
}

/// For an operation that takes no root lock (a pull request). The caller was
/// admitted by `git_ops::track` and still holds what it returned.
pub(crate) fn git_op_read(inner: &Arc<Inner>, op: &GitOpId) -> Git {
    git(inner, Recorder::for_op(inner, op))
}

pub(crate) struct Edit<'a> {
    pub(crate) inner: &'a Inner,
    _guard: MutexGuard<'a, ()>,
}

impl Edit<'_> {
    pub(crate) fn store(&self) -> &dyn WorkspaceStore {
        self.inner.ws.store.as_ref()
    }
    /// Publish before dropping Edit. Use store_then_post where the
    /// message is known before the write, so an error posts nothing.
    pub(crate) fn post(&self, message: ServerMessage) {
        self.inner.hub().ws.post(message);
    }
    pub(crate) async fn store_then_post<T>(
        &self,
        write: impl Future<Output = atrium_core::StoreResult<T>>,
        message: ServerMessage,
    ) -> Result<T, Failure> {
        let result = write.await.map_err(store_failure)?;
        self.post(message);
        Ok(result)
    }

    pub(crate) fn summary(&self, id: &WorkspaceId) -> Result<WorkspaceSummary, Failure> {
        validate_id(&id.0, "ws_")?;
        self.inner
            .hub()
            .ws
            .spaces
            .get(id)
            .cloned()
            .ok_or_else(unknown)
    }
    pub(crate) async fn workspace(&self, id: &WorkspaceId) -> Result<WorkspaceRecord, Failure> {
        validate_id(&id.0, "ws_")?;
        self.store()
            .workspaces()
            .await
            .map_err(store_failure)?
            .into_iter()
            .find(|w| w.workspace_id == *id)
            .ok_or_else(unknown)
    }
}

pub(crate) fn new_id(prefix: &str) -> io::Result<String> {
    let mut bytes = [0; 8];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(format!("{prefix}{:016x}", u64::from_be_bytes(bytes)))
}
pub(crate) fn validate_id(id: &str, prefix: &str) -> Result<(), Failure> {
    if !id.strip_prefix(prefix).is_some_and(|s| hex(s, 16)) {
        return Err(invalid("Invalid identifier"));
    }
    Ok(())
}
fn hex(s: &str, len: usize) -> bool {
    s.len() == len
        && s.bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}
/// What a character takes in a JSON string: S14 counts serialized bytes.
fn json_len(ch: char) -> usize {
    match ch {
        '"' | '\\' | '\n' | '\r' | '\t' | '\u{8}' | '\u{c}' => 2,
        '\0'..='\u{1f}' => 6,
        _ => ch.len_utf8(),
    }
}
const JSON_QUOTES: usize = 2;

/// Whether a text takes at most `max` bytes as JSON. What has a meaning (a
/// path, a name, a message to commit) is never cut (S14): one that doesn't
/// fit is refused if it was given, and left out and counted in a list.
pub(crate) fn fits(text: &str, max: usize) -> bool {
    text.chars().map(json_len).sum::<usize>() + JSON_QUOTES <= max
}

/// [`cut`], but it keeps the end of the text.
pub(crate) fn cut_start(text: &str, max: usize) -> String {
    if fits(text, max) {
        return text.to_owned();
    }
    let mut used = JSON_QUOTES + "…".len();
    let kept = text.char_indices().rev().take_while(|(_, ch)| {
        used += json_len(*ch);
        used <= max
    });
    let start = kept.last().map_or(text.len(), |(offset, _)| offset);
    format!("…{}", &text[start..])
}

/// A display text of at most `max` bytes as JSON. A longer one ends in `…`.
pub(crate) fn cut(text: &str, max: usize) -> String {
    let mut used = JSON_QUOTES;
    let mut end = 0;
    for (offset, ch) in text.char_indices() {
        used += json_len(ch);
        if used > max {
            return if max >= 2 + "…".len() {
                format!("{}…", &text[..end])
            } else {
                String::new()
            };
        }
        if used + "…".len() <= max {
            end = offset + ch.len_utf8();
        }
    }
    text.to_owned()
}
pub(crate) fn invalid(msg: &str) -> Failure {
    failure(ErrorCode::Invalid, msg)
}
pub(crate) fn unknown() -> Failure {
    failure(ErrorCode::UnknownTarget, "Unknown workspace resource")
}
pub(crate) fn deadline() -> Failure {
    failure(ErrorCode::DeadlineExceeded, "Command deadline exceeded")
}

/// Only for waits and reads that can be dropped. A submitted write or a git
/// process still owns its cleanup even after the response deadline. `stop`
/// is [`State::stop_token`], or the token of the operation that waits.
async fn before<T>(
    stop: &CancelToken,
    until: Instant,
    work: impl Future<Output = Result<T, Failure>>,
) -> Result<T, Failure> {
    if Instant::now() >= until {
        return Err(deadline());
    }
    tokio::select! {
        biased;
        () = stop.cancelled() => Err(blocks::stopping()),
        done = tokio::time::timeout_at(until.into(), work) => done.map_err(|_| deadline())?,
    }
}

// One daemon per process. The slot belongs to the thread, including after
// the command or even the runtime that launched it has gone away.
const MAX_LOOKS: usize = 32;
const PER_FOLDER: usize = 8;
static LOOKS: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());

struct Look(PathBuf);

impl Look {
    fn take(path: &Path) -> Result<Self, Failure> {
        let mut all = LOOKS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if all.len() >= MAX_LOOKS {
            return Err(failure(
                ErrorCode::Busy,
                "Too many filesystem reads are still pending",
            ));
        }
        if all.iter().filter(|p| *p == path).count() >= PER_FOLDER {
            return Err(failure(
                ErrorCode::Busy,
                "Too many filesystem reads are still pending for this location",
            ));
        }
        all.push(path.to_owned());
        Ok(Self(path.to_owned()))
    }
}

impl Drop for Look {
    fn drop(&mut self) {
        let mut all = LOOKS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(i) = all.iter().position(|p| *p == self.0) {
            all.swap_remove(i);
        }
    }
}

/// Looks at the disk off the runtime's threads. The look may outlive the
/// wait for it, so `work` only reads, and owns no lock, permit or `Inner`.
/// And it has a thread that isn't the runtime's, which waits at its end for
/// its own: a disk that hangs keeps no daemon from ending. What must be
/// waited for belongs in `spawn_blocking`.
pub(crate) async fn disk<T: Send + 'static>(
    stop: &CancelToken,
    until: Instant,
    work: impl FnOnce() -> Result<T, Failure> + Send + 'static,
) -> Result<T, Failure> {
    disk_at(Path::new(""), stop, until, work).await
}

pub(crate) async fn disk_at<T: Send + 'static>(
    path: &Path,
    stop: &CancelToken,
    until: Instant,
    work: impl FnOnce() -> Result<T, Failure> + Send + 'static,
) -> Result<T, Failure> {
    before(stop, until, async move {
        let slot = Look::take(path)?;
        let (done, found) = tokio::sync::oneshot::channel();
        std::thread::Builder::new()
            .name("disk".into())
            .spawn(move || {
                let found = if Instant::now() >= until {
                    Err(deadline())
                } else {
                    work()
                };
                drop(slot);
                let _ = done.send(found);
            })
            .map_err(internal)?;
        found.await.map_err(internal)?
    })
    .await
}

pub(crate) fn internal(e: impl std::fmt::Display) -> Failure {
    failure(ErrorCode::Internal, e.to_string())
}

fn validate_name(name: &str) -> Result<(), Failure> {
    if name.trim().is_empty()
        || name.chars().count() > MAX_NAME_CHARS
        || name.chars().any(char::is_control)
    {
        return Err(invalid("Invalid workspace name"));
    }
    Ok(())
}

pub(crate) fn subscribe(inner: &Arc<Inner>, conn: &Arc<Conn>, request_id: u64) {
    inner.hub().ws.subscribe(conn, request_id);
}

/// server.rs may drop the waiter (disconnect/stop). The task owns its
/// store writes, post and cleanup. A timeout cancels probes and prevents
/// queued edits from starting. An already submitted transaction is drained.
pub(crate) async fn command(inner: &Arc<Inner>, command: DaemonCommand) -> Result<Value, Failure> {
    run_command(inner, move |inner, until| async move {
        dispatch(&inner, command, until).await
    })
    .await
}

/// Shared cancellation boundary for B/C command handlers. Long operations
/// still need their own task after returning the initial response.
pub(crate) async fn run_command<F>(
    inner: &Arc<Inner>,
    run: impl FnOnce(Arc<Inner>, Instant) -> F + Send + 'static,
) -> Result<Value, Failure>
where
    F: Future<Output = Result<Value, Failure>> + Send + 'static,
{
    let permit = inner
        .ws
        .jobs
        .clone()
        .try_acquire_owned()
        .map_err(|_| failure(ErrorCode::Busy, "Too many workspace commands"))?;
    let inner = inner.clone();
    let until = Instant::now() + COMMAND_DEADLINE;
    let task = tokio::spawn(async move {
        let _permit = permit;
        available(&inner, until)?;
        run(inner, until).await
    });
    tokio::time::timeout_at(until.into(), task)
        .await
        .map_err(|_| deadline())?
        .map_err(internal)?
        .map_err(|(code, msg)| (code, cut(&msg, MAX_TEXT_BYTES)))
}

pub(crate) fn available(inner: &Inner, until: Instant) -> Result<(), Failure> {
    if Instant::now() >= until {
        return Err(deadline());
    }
    if inner.phase() != Phase::Running {
        return Err(blocks::stopping());
    }
    Ok(())
}

async fn dispatch(
    inner: &Arc<Inner>,
    command: DaemonCommand,
    until: Instant,
) -> Result<Value, Failure> {
    use DaemonCommand::*;
    match command {
        AddWorkspace { name, roots } => registration::add(inner, None, name, roots, until).await,
        AddRoot { workspace_id, path } => {
            registration::add(inner, Some(workspace_id), None, vec![path], until).await
        }
        GetConfig {
            workspace_id,
            root_id,
        } => config::command(inner, workspace_id, root_id, None, until).await,
        TrustConfig {
            workspace_id,
            root_id,
            sha256,
        } => config::command(inner, workspace_id, root_id, Some(sha256), until).await,
        _ => {
            let edit = inner.ws.edit_until(inner, until).await?;
            available(inner, until)?;
            match command {
                UpdateWorkspace {
                    workspace_id,
                    name,
                    settings,
                } => {
                    let mut summary = edit.summary(&workspace_id)?;
                    if let Some(n) = &name {
                        validate_name(n)?;
                    }
                    if let Some(s) = &settings
                        && (!matches!(
                            s.default_preset,
                            Preset::Normal | Preset::Careful | Preset::Trusted
                        ) || !(1..=MAX_RUNNER_SLOTS).contains(&s.runner_slots))
                    {
                        return Err(invalid("Invalid workspace settings"));
                    }
                    let ws = edit
                        .store()
                        .update_workspace(&workspace_id, name, settings)
                        .await
                        .map_err(store_failure)?;
                    summary.name = ws.name.clone();
                    summary.settings = ws.settings.clone();
                    summary.updated_at_ms = ws.updated_ms;
                    edit.post(ServerMessage::WorkspaceUpdated {
                        workspace: summary.clone(),
                    });
                    crate::checks::settings_changed(inner, &ws);
                    Ok(json!(summary))
                }
                RemoveRoot {
                    workspace_id,
                    root_id,
                } => registration::remove(&edit, workspace_id, Some(root_id), until).await,
                RemoveWorkspace { workspace_id } => {
                    registration::remove(&edit, workspace_id, None, until).await
                }
                AcknowledgeBlock { block_id } => {
                    blocks::acknowledge(&edit, block_id).await?;
                    Ok(Value::Null)
                }
                _ => unreachable!("workspace dispatch"),
            }
        }
    }
}

pub(crate) async fn recover(inner: &Arc<Inner>) -> Result<(), StartError> {
    // Seed lookups only. No git, config reads or filesystem cleanup
    // until processes and all interrupted operations are accounted for.
    discovery::seed(inner).await?;
    blocks::recover(inner).await?;
    atrium_host::lifecycle::secure_dir(&inner.ws.hooks)?;
    if std::fs::read_dir(&inner.ws.hooks)?
        .next()
        .transpose()?
        .is_some()
    {
        return Err(io::Error::other("empty-hooks is not empty").into());
    }
    let interrupted = crate::git_ops::recover(inner).await?;
    crate::checks::recover(inner).await?;
    crate::worktrees::recover(inner).await?;
    crate::worktrees::recover_locks(inner, interrupted).await?;
    crate::checks::sweep_logs(inner).await?;
    discovery::recover(inner).await?;
    crate::checks::ready(inner).await
}

/// How long a cancelled git process and its group may take to be gone:
/// `atrium-git`'s grace after SIGTERM, and what SIGKILL is given to empty the
/// group. Both are private to their crates.
const GIT_ENDS: Duration = Duration::from_secs(5 + 2);
/// What a cancelled write may need after that: a deadline of its own for the
/// git commands of one cleanup, the last of which may have to be ended too.
const GIT_CLEANS_UP: Duration = COMMAND_DEADLINE.saturating_add(GIT_ENDS);
/// The longest wait of [`stop_all`], for work that ends as soon as it can:
/// 1. the write itself ends (7 s);
/// 2. `atrium-git` cleans up after it: aborts the merge, restores the index
///    or looks whether the checkout was finished. After a removal, the daemon
///    looks at what is left instead (8 + 7 s);
/// 3. the daemon cleans up: takes back a creation, ends a removal, or asks
///    whether a merge left anything (8 + 7 s);
/// 4. `atrium-git` looks whether the branch that step 3 deleted is gone
///    (8 + 7 s);
/// 5. the daemon waits for Edit and stores the outcome and its blocks (8 s).
///
/// So 60 s, which only git that ignores its signals, or a disk that hangs,
/// can use up. Checks need less: `CHECK_KILL_GRACE` and the 2 s of the group.
/// Past it the stored intents are left to the next start.
const STOP_LIMIT: Duration = GIT_ENDS
    .saturating_add(GIT_CLEANS_UP)
    .saturating_add(GIT_CLEANS_UP)
    .saturating_add(GIT_CLEANS_UP)
    .saturating_add(COMMAND_DEADLINE);

/// The wait for a recording that is under way when it closes. One takes longer
/// only if the store hangs, and it is refused then too.
const CLOSE_LIMIT: Duration = Duration::from_secs(1);

pub(crate) async fn stop_all(inner: &Arc<Inner>) {
    stop_within(inner, STOP_LIMIT).await;
}

/// Ends the waits and reads of commands, and cancels every operation: as
/// soon as the phase is `Stopping`, so that none starts anything but its
/// cleanup while the connections are still closing (S3, S14).
pub(crate) fn stop_now(inner: &Inner) {
    inner.ws.stop.cancel();
    crate::git_ops::cancel_all(inner);
}

async fn stop_within(inner: &Arc<Inner>, limit: Duration) {
    stop_now(inner);
    let state = inner.clone();
    // An overdue worker keeps ownership of its git future and lock.
    // Never use a timeout that drops a cleanup future.
    let inner = inner.clone();
    let drain = tokio::spawn(async move {
        let commands = async {
            let _all = inner.ws.jobs.acquire_many(MAX_CONNECTIONS as u32).await;
        };
        tokio::join!(
            commands,
            crate::git_ops::stop_all(&inner),
            crate::worktrees::stop_all(&inner),
            crate::checks::stop_all(&inner)
        );
    });
    if !matches!(timeout(limit, drain).await, Ok(Ok(()))) {
        eprintln!("atriumd: incomplete workspace shutdown, recover durable intents on restart");
    }
    // First the flag, so that no recording under way is passed any more: each
    // asks for it last, whether it can be waited for here or not. Then the
    // token, for who has a process recorded and not started yet.
    state.ws.closed.store(true, Ordering::SeqCst);
    state.ws.over.cancel();
    // Whoever records has Edit, also until a refused record is gone again.
    let _ = timeout(CLOSE_LIMIT, state.ws.gate.lock()).await;
}
