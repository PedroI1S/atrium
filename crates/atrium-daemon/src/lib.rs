//! `atriumd` (PLAN §3.1; contract §4, §5, §6.2, §7, §8, §10).
//!
//! The one process that owns the store, the agent sessions and the approval
//! ledger. It wires the domain crates together behind the wire protocol:
//!
//! ```text
//! adapter ──events──▶ sessions ──append──▶ store
//!                        │ (same lock)       │
//!                        ▼                   ▼ pages
//!                       hub ──live──▶ conn ◀── feeder (replay, catching up)
//!                        │              ▲
//!                        └ thread list, │ responses
//!                          inbox        │
//!        client ──frames──▶ server ──▶ commands ──▶ ledger, store, sessions
//! ```
//!
//! - `server`: the socket, the handshake and roles, each connection's reader.
//! - `conn`: each connection's two outgoing lanes and its subscriptions.
//! - `hub`: who is told what (live subscribers, the inbox, notifications).
//! - `sessions`: starting an incarnation, pumping its events into the store,
//!   closing what it left open.
//! - `commands`: every `DaemonCommand`.
//! - `upkeep`: recovery at start, the storage watch, daily snapshots.
//! - `fake`: the synthetic agent behind `AgentLaunch::Fake`.
//! - M2 stage 1 (contract `m2-stage1.md` §2): `workspaces`, `worktrees`,
//!   `git_ops`, `checks`, `blocks` (M2S1-07a); `streams`, `terminals`
//!   (M2S1-07b). Stubs until those tasks land.
//!
//! **One rule holds the replay/live boundary together:** an append and the
//! publishing of what it stored happen under `Inner::publish`, and a
//! subscription goes live under the same lock, after finding nothing more to
//! read. So every event reaches a subscriber exactly once, from the store or
//! from the hub.

use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::io::{self, Read};
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use atrium_agents::AgentAdapter;
use atrium_core::policy::Ledger;
use atrium_core::store::{SqliteStore, StoreOptions};
use atrium_core::{Store, StoreError};
use atrium_host::lifecycle::{InstanceLock, LifecycleError, Paths, keep_running_files, secure_dir};
use atrium_host::peer::AppIdentity;
use atrium_protocol::agent::Provider;
use atrium_protocol::limits::MAX_CONNECTION_QUEUE_BYTES;
use atrium_protocol::thread::{ThreadId, ThreadSummary};
use atrium_protocol::wire::ErrorCode;
use tokio::sync::{Notify, watch};

mod blocks;
mod checks;
mod codec;
mod commands;
mod conn;
mod fake;
mod git_ops;
mod hub;
mod server;
mod sessions;
mod streams;
mod terminals;
mod upkeep;
mod workspaces;
mod worktrees;

pub use commands::{
    KEEP_RUNNING_SETTING, NOTIFY_APPROVAL_SETTING, NOTIFY_FAILED_SETTING, NOTIFY_QUESTION_SETTING,
};
pub use hub::{Notification, NotifyReason};
pub use upkeep::CommandNotifier;

use hub::Hub;
use sessions::Live;

pub const DAEMON_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Environment variable that disables `atriumd`'s automatic `PATH` extension
/// when set to `"1"`.
pub const NO_PATH_EXTRAS_ENV: &str = "ATRIUM_NO_PATH_EXTRAS";

/// Default `PATH` additions for GUI and service launches whose inherited `PATH`
/// is minimal (`/usr/bin:/bin:/usr/sbin:/sbin`).
///
/// Relative entries are resolved under `$HOME`; absolute entries are used as
/// given. User-local directories come first so a user-installed CLI precedes
/// Homebrew or system directories.
pub const DEFAULT_PATH_EXTRAS: &[&str] = &[
    ".local/bin",
    ".claude/local",
    ".npm-global/bin",
    ".bun/bin",
    ".cargo/bin",
    "/opt/homebrew/bin",
    "/usr/local/bin",
];

/// Maximum time `atriumd` waits for the user's login shell to print `PATH`.
pub const LOGIN_SHELL_PATH_TIMEOUT: Duration = Duration::from_millis(2000);

const PATH_START_MARKER: &[u8] = b"__ATRIUM_PATH_START__";
const PATH_END_MARKER: &[u8] = b"__ATRIUM_PATH_END__";
const MAX_LOGIN_SHELL_OUTPUT: u64 = 64 * 1024;

/// Returns `true` when `shell` refers to `fish`.
pub fn is_fish_shell(shell: &Path) -> bool {
    shell
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case("fish"))
}

/// Command passed to `$SHELL -ilc` to print `PATH` between sentinel markers.
pub fn login_shell_path_command(shell: &Path) -> &'static str {
    if is_fish_shell(shell) {
        // `string join` always emits a trailing newline (`-n` only drops empty
        // items); fish command substitution strips that newline before `printf`.
        "printf '__ATRIUM_PATH_START__%s__ATRIUM_PATH_END__' (string join : -- $PATH)"
    } else {
        "printf '__ATRIUM_PATH_START__%s__ATRIUM_PATH_END__' \"$PATH\""
    }
}

/// Extracts the raw `PATH` bytes wrapped between the sentinel markers, ignoring
/// any shell startup noise (MOTD, prompts) printed before or after.
pub fn extract_marked_path(output: &[u8]) -> Option<OsString> {
    let start = output
        .windows(PATH_START_MARKER.len())
        .position(|w| w == PATH_START_MARKER)?
        + PATH_START_MARKER.len();
    let rest = &output[start..];
    let end = rest
        .windows(PATH_END_MARKER.len())
        .position(|w| w == PATH_END_MARKER)?;
    let slice = &rest[..end];
    if slice.is_empty() {
        return None;
    }
    Some(OsStr::from_bytes(slice).to_os_string())
}

struct LoginShellChild {
    child: Child,
    pgid: Option<rustix::process::Pid>,
    reaped: bool,
}

impl LoginShellChild {
    fn new(child: Child) -> Self {
        let pgid = i32::try_from(child.id())
            .ok()
            .and_then(rustix::process::Pid::from_raw);
        Self {
            child,
            pgid,
            reaped: false,
        }
    }

    /// Checks whether the shell leader has exited without reaping it so its
    /// process group ID stays pinned until `kill_group_and_reap` signals it.
    fn peek_exited(&self) -> io::Result<bool> {
        let Some(pid) = self.pgid else {
            return Ok(false);
        };
        let opts = rustix::process::WaitIdOptions::NOHANG
            | rustix::process::WaitIdOptions::EXITED
            | rustix::process::WaitIdOptions::NOWAIT;
        match rustix::process::waitid(rustix::process::WaitId::Pid(pid), opts) {
            Ok(Some(_)) => Ok(true),
            Ok(None) => Ok(false),
            Err(rustix::io::Errno::INTR) => Ok(false),
            Err(err) => Err(io::Error::from(err)),
        }
    }

    /// Kills the entire process group (and the leader itself) while the leader
    /// is still unreaped, reaps the leader, and waits briefly for the group to
    /// drain so descendants cannot outlive discovery.
    fn kill_group_and_reap(&mut self) -> Option<ExitStatus> {
        if self.reaped {
            return None;
        }
        let own_pgid = rustix::process::getpgrp();
        if let Some(pgid) = self.pgid
            && pgid != own_pgid
        {
            let _ = rustix::process::kill_process_group(pgid, rustix::process::Signal::KILL);
        }
        let _ = self.child.kill();
        let status = self.child.wait().ok();
        self.reaped = true;
        if let Some(pgid) = self.pgid
            && pgid != own_pgid
        {
            let drain_deadline = Instant::now() + Duration::from_millis(500);
            while !matches!(
                rustix::process::test_kill_process_group(pgid),
                Err(rustix::io::Errno::SRCH)
            ) {
                let now = Instant::now();
                if now >= drain_deadline {
                    break;
                }
                std::thread::sleep(Duration::from_millis(5).min(drain_deadline - now));
            }
        }
        status
    }
}

impl Drop for LoginShellChild {
    fn drop(&mut self) {
        if !self.reaped {
            let _ = self.kill_group_and_reap();
        }
    }
}

fn append_capped(buf: &mut Vec<u8>, bytes: &[u8]) {
    let cap = MAX_LOGIN_SHELL_OUTPUT as usize;
    let room = cap.saturating_sub(buf.len());
    if room > 0 {
        buf.extend_from_slice(&bytes[..bytes.len().min(room)]);
    }
}

#[doc(hidden)]
pub fn spawn_login_shell_with_retry<T>(
    deadline: Instant,
    mut now: impl FnMut() -> Instant,
    mut sleep: impl FnMut(Duration),
    mut spawn: impl FnMut() -> io::Result<T>,
) -> Option<T> {
    let mut backoff = Duration::from_millis(1);
    loop {
        if now() >= deadline {
            return None;
        }
        match spawn() {
            Ok(value) => return Some(value),
            Err(err) if err.kind() == io::ErrorKind::ExecutableFileBusy => {
                // On Linux, `execve` returns `ETXTBSY` while another thread's
                // freshly forked child still holds a writable fd to the same
                // inode before its own `execve` closes `O_CLOEXEC` fds. Wait
                // briefly within the caller's deadline for the writer to close.
                let remaining = deadline.saturating_duration_since(now());
                if remaining.is_zero() {
                    return None;
                }
                sleep(backoff.min(remaining));
                backoff = (backoff * 2).min(Duration::from_millis(10));
            }
            Err(_) => return None,
        }
    }
}

fn spawn_login_shell(
    shell_path: &Path,
    deadline: Instant,
    mut on_attempt: impl FnMut(Result<(), io::ErrorKind>),
) -> Option<(UnixStream, Child)> {
    spawn_login_shell_with_retry(deadline, Instant::now, std::thread::sleep, || {
        let (stdout_rx, stdout_tx) = UnixStream::pair()?;
        let mut cmd = Command::new(shell_path);
        cmd.args(["-ilc", login_shell_path_command(shell_path)])
            .stdin(Stdio::null())
            .stdout(Stdio::from(OwnedFd::from(stdout_tx)))
            .stderr(Stdio::null())
            .process_group(0);
        let result = cmd.spawn();
        on_attempt(result.as_ref().map(|_| ()).map_err(io::Error::kind));
        result.map(|child| (stdout_rx, child))
    })
}

/// Runs `$SHELL -ilc` with a short timeout to discover the user's login-shell
/// `PATH` (for `nvm`, `asdf`, `mise`, or custom init scripts). Never fails
/// startup: returns `None` if `shell` is unset, fails to spawn, exits non-zero,
/// times out, or emits no marked `PATH`.
///
/// The shell runs as leader of its own process group and stdout is collected
/// directly on the calling thread with bounded timeouts (no detached reader
/// thread), killing the whole process group and reaping the leader on every
/// return path.
pub fn discover_login_shell_path(shell: Option<&OsStr>, timeout: Duration) -> Option<OsString> {
    discover_login_shell_path_with_spawn_hook(shell, timeout, |_| {})
}

#[doc(hidden)]
pub fn discover_login_shell_path_with_spawn_hook(
    shell: Option<&OsStr>,
    timeout: Duration,
    on_spawn_attempt: impl FnMut(Result<(), io::ErrorKind>),
) -> Option<OsString> {
    let shell = shell.filter(|s| !s.is_empty())?;
    let shell_path = Path::new(shell);
    let deadline = Instant::now() + timeout;
    let (mut stdout_rx, child) = spawn_login_shell(shell_path, deadline, on_spawn_attempt)?;
    let mut shell_child = LoginShellChild::new(child);

    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let mut stdout_eof = false;
    let mut leader_exited = false;

    loop {
        if !leader_exited {
            match shell_child.peek_exited() {
                Ok(true) => leader_exited = true,
                Ok(false) => {}
                Err(_) => return None,
            }
        }

        if !stdout_eof {
            if leader_exited {
                // Leader already exited: drain any bytes already buffered
                // without blocking on a background descendant retaining stdout.
                let _ = stdout_rx.set_nonblocking(true);
                while buf.len() < MAX_LOGIN_SHELL_OUTPUT as usize {
                    match stdout_rx.read(&mut chunk) {
                        Ok(0) => break,
                        Ok(n) => append_capped(&mut buf, &chunk[..n]),
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                        Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                        Err(_) => break,
                    }
                }
                break;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return None;
            }
            // Clamp to >= 1 ms so SO_RCVTIMEO is never truncated to 0 (infinite).
            let slice = remaining.clamp(Duration::from_millis(1), Duration::from_millis(20));
            let _ = stdout_rx.set_read_timeout(Some(slice));
            match stdout_rx.read(&mut chunk) {
                Ok(0) => stdout_eof = true,
                Ok(n) => append_capped(&mut buf, &chunk[..n]),
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock
                            | io::ErrorKind::TimedOut
                            | io::ErrorKind::Interrupted
                    ) => {}
                Err(_) => stdout_eof = true,
            }
        } else {
            if leader_exited {
                break;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return None;
            }
            std::thread::sleep(remaining.min(Duration::from_millis(10)));
        }
    }

    drop(stdout_rx);
    let status = shell_child.kill_group_and_reap()?;
    if !status.success() {
        return None;
    }
    extract_marked_path(&buf)
}

/// Merges `existing` `PATH` entries with `candidates` that satisfy `exists`.
///
/// Keeps every non-empty entry from `existing` first, in order, then appends
/// each candidate (joining relative entries onto `home`, or skipping them if
/// `home` is empty) that `exists` accepts and is not already present.
/// De-duplicates entries (including trailing-slash variants) while preserving
/// the first occurrence's raw bytes, including non-UTF-8 entries.
pub fn provider_path<'a>(
    existing: Option<&OsStr>,
    home: &Path,
    candidates: impl IntoIterator<Item = &'a str>,
    exists: impl Fn(&Path) -> bool,
) -> OsString {
    provider_path_with_shell(existing, None, home, candidates, exists)
}

/// Like [`provider_path`], also merging absolute directories from `shell_path`
/// (the login shell's `PATH`). Order: `existing` entries first, then
/// `$HOME`-relative `candidates`, then `shell_path` entries, then absolute
/// `candidates`.
pub fn provider_path_with_shell<'a>(
    existing: Option<&OsStr>,
    shell_path: Option<&OsStr>,
    home: &Path,
    candidates: impl IntoIterator<Item = &'a str>,
    exists: impl Fn(&Path) -> bool,
) -> OsString {
    let mut entries: Vec<PathBuf> = Vec::new();
    let mut seen: HashSet<PathBuf> = HashSet::new();

    let mut push_if_new = |resolved: PathBuf, check_exists: bool| {
        if resolved.as_os_str().is_empty() || seen.contains(&resolved) {
            return;
        }
        if std::env::join_paths(std::iter::once(&resolved)).is_err() {
            return;
        }
        if (!check_exists || exists(&resolved)) && seen.insert(resolved.clone()) {
            entries.push(resolved);
        }
    };

    if let Some(raw) = existing {
        for entry in std::env::split_paths(raw) {
            push_if_new(entry, false);
        }
    }

    let has_home = !home.as_os_str().is_empty();
    let mut absolute_candidates: Vec<PathBuf> = Vec::new();
    for candidate in candidates {
        let candidate_path = Path::new(candidate);
        if candidate_path.is_absolute() {
            absolute_candidates.push(candidate_path.to_path_buf());
        } else if has_home {
            push_if_new(home.join(candidate_path), true);
        }
    }

    if let Some(raw) = shell_path {
        for entry in std::env::split_paths(raw) {
            if entry.is_absolute() {
                push_if_new(entry, true);
            }
        }
    }

    for resolved in absolute_candidates {
        push_if_new(resolved, true);
    }

    std::env::join_paths(&entries)
        .unwrap_or_else(|_| existing.map(OsStr::to_os_string).unwrap_or_default())
}

/// Slow commands that may run beside their connections' readers at once.
const MAX_SLOW_COMMANDS: usize = 8;

/// Posts a notification to the desktop. Called off the hot path, at most
/// once per thread per `limits::NOTIFY_MIN_INTERVAL`.
pub trait Notifier: Send + Sync {
    fn notify(&self, notification: &Notification);
}

/// Posts nothing.
#[derive(Debug, Default)]
pub struct NoNotifier;

impl Notifier for NoNotifier {
    fn notify(&self, _: &Notification) {}
}

/// What the daemon accepts as "the app" (contract §4).
#[derive(Debug, Clone)]
pub enum AppIdentitySource {
    /// No identity is known: every `App` connection is refused.
    None,
    /// A fixed identity. Release builds will use it once M8 packaging
    /// compiles the identity in (D-200); today it is a test seam, and
    /// release daemons know no app identity.
    Fixed(AppIdentity),
    /// Development builds: `Paths::app_identity`, read at each `Hello` (the
    /// dev app rewrites it when it is rebuilt). The file must be the user's
    /// and mode 0600.
    File(PathBuf),
}

pub struct Options {
    pub paths: Paths,
    /// The user's home directory: the cwd of Home threads.
    pub home: PathBuf,
    /// Accept `ClientRole::Dev`. Only honoured by debug builds.
    pub dev_socket: bool,
    pub app_identity: AppIdentitySource,
    /// One per provider that can be launched. (`AgentLaunch::Fake` needs none.)
    pub adapters: Vec<Arc<dyn AgentAdapter>>,
    pub notifier: Arc<dyn Notifier>,
    pub store: StoreOptions,
    /// Let the "keep agents running" setting install and remove the login
    /// service. Off in tests, which must not touch the user's services.
    pub manage_service: bool,
    /// Each connection's event-lane bound. A test seam; production uses
    /// [`Options::new`]'s `MAX_CONNECTION_QUEUE_BYTES`.
    pub connection_queue_bytes: usize,
    /// How often the daemon looks whether a daily snapshot is due. A test
    /// seam; production uses [`Options::new`]'s ten minutes.
    pub snapshot_check_every: std::time::Duration,
    /// Wraps the opened store before anything uses it. A test seam;
    /// production uses [`Options::new`]'s `None`.
    #[allow(clippy::type_complexity)]
    pub store_wrapper: Option<Arc<dyn Fn(Arc<dyn Store>) -> Arc<dyn Store> + Send + Sync>>,
    /// The same for the workspaces' store, which `store_wrapper` leaves as
    /// it is. Only in this crate's own tests.
    #[cfg(test)]
    #[allow(clippy::type_complexity)]
    pub(crate) workspaces_wrapper: Option<
        Arc<
            dyn Fn(Arc<dyn atrium_core::WorkspaceStore>) -> Arc<dyn atrium_core::WorkspaceStore>
                + Send
                + Sync,
        >,
    >,
    /// How many connections the daemon has no place for may be answered at
    /// once; past it, one is closed at once, unanswered. A test seam;
    /// production uses [`Options::new`]'s [`MAX_REFUSALS`].
    pub max_refusals: usize,
    /// How long a push or merge preview can be used. A test seam;
    /// production uses [`Options::new`]'s `PREVIEW_TTL`.
    pub preview_ttl: std::time::Duration,
    /// The daemon's own executable, which the protected paths are found
    /// from (it and its app). A test seam; production uses
    /// [`Options::new`]'s `None`, meaning `std::env::current_exe()`.
    pub daemon_executable: Option<PathBuf>,
    /// The `XDG_CONFIG_HOME` that places the Linux service files the daemon
    /// protects ([`atrium_host::lifecycle::keep_running_files`]).
    /// [`Options::new`] reads it from the environment, as the install does;
    /// a test seam, so tests don't depend on the runner's environment.
    pub xdg_config_home: Option<OsString>,
    /// `XDG_DATA_HOME` and `XDG_RUNTIME_DIR`, which place the other
    /// `systemd/user` folders the daemon protects on Linux. Read from the
    /// environment by [`Options::new`]; test seams like the above.
    pub xdg_data_home: Option<OsString>,
    pub xdg_runtime_dir: Option<OsString>,
    /// `XDG_CONFIG_DIRS` and `XDG_DATA_DIRS` of the daemon's environment;
    /// `systemd/user` under each is protected.
    pub xdg_config_dirs: Option<OsString>,
    pub xdg_data_dirs: Option<OsString>,
    /// Asks the user manager for its unit search paths (the output of
    /// `systemctl --user show -p UnitPath --value`), at start. [`Options::new`] runs
    /// the real command on Linux; a test seam, so tests can give paths the
    /// daemon's environment doesn't show. `None` asks nothing.
    #[allow(clippy::type_complexity)]
    pub unit_paths_runner: Option<Arc<dyn Fn() -> io::Result<Vec<u8>> + Send + Sync>>,
}

/// Connections without a place (all `MAX_CONNECTIONS` taken) that are
/// handled at once: told "too many clients", or, for the app, kept until a
/// place frees (gate review N11). Past it, a connection is closed at once.
pub const MAX_REFUSALS: usize = 8;

impl Options {
    pub fn new(paths: Paths, home: PathBuf) -> Self {
        Self {
            paths,
            home,
            dev_socket: false,
            app_identity: AppIdentitySource::None,
            adapters: Vec::new(),
            notifier: Arc::new(NoNotifier),
            store: StoreOptions::default(),
            manage_service: false,
            connection_queue_bytes: MAX_CONNECTION_QUEUE_BYTES,
            snapshot_check_every: std::time::Duration::from_secs(10 * 60),
            store_wrapper: None,
            #[cfg(test)]
            workspaces_wrapper: None,
            max_refusals: MAX_REFUSALS,
            preview_ttl: atrium_protocol::limits::PREVIEW_TTL,
            daemon_executable: None,
            xdg_config_home: std::env::var_os("XDG_CONFIG_HOME"),
            xdg_data_home: std::env::var_os("XDG_DATA_HOME"),
            xdg_runtime_dir: std::env::var_os("XDG_RUNTIME_DIR"),
            xdg_config_dirs: std::env::var_os("XDG_CONFIG_DIRS"),
            xdg_data_dirs: std::env::var_os("XDG_DATA_DIRS"),
            unit_paths_runner: cfg!(target_os = "linux").then(|| {
                Arc::new(atrium_host::lifecycle::run_systemctl_unit_paths)
                    as Arc<dyn Fn() -> io::Result<Vec<u8>> + Send + Sync>
            }),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum StartError {
    #[error(transparent)]
    Lifecycle(#[from] LifecycleError),
    #[error("store: {0}")]
    Store(#[from] StoreError),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
}

/// Where the daemon is in its life.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Phase {
    Running,
    /// Asked to stop: it does once no turn and no git operation is running.
    Draining,
    Stopping,
}

/// A refused command: the code clients branch on, and words for people.
pub(crate) type Failure = (ErrorCode, String);

pub(crate) fn failure(code: ErrorCode, message: impl Into<String>) -> Failure {
    (code, message.into())
}

/// An M2 stage 1 command whose task hasn't landed yet (contract skeleton).
pub(crate) fn not_implemented(task: &str) -> Failure {
    failure(ErrorCode::Internal, format!("not implemented yet ({task})"))
}

pub(crate) fn store_failure(error: StoreError) -> Failure {
    let code = match &error {
        StoreError::ReadOnly { .. } => ErrorCode::StorageReadOnly,
        StoreError::UnknownThread(_) => ErrorCode::UnknownThread,
        StoreError::Busy(_) => ErrorCode::Busy,
        _ => ErrorCode::Internal,
    };
    (code, error.to_string())
}

pub(crate) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as u64)
}

pub(crate) struct Inner {
    pub(crate) ws: workspaces::State,
    pub(crate) options: Options,
    pub(crate) store: Arc<dyn Store>,
    pub(crate) ledger: Arc<Ledger>,
    pub(crate) adapters: HashMap<Provider, Arc<dyn AgentAdapter>>,
    hub: Mutex<Hub>,
    /// Held for an append and the publishing of what it stored, and for a
    /// subscription going live (see the module docs).
    pub(crate) publish: tokio::sync::Mutex<()>,
    /// Held from reading a thread's summary to showing it, so the list never
    /// goes back to an older summary when two tasks refresh the same thread.
    refresh: tokio::sync::Mutex<()>,
    sessions: Mutex<HashMap<ThreadId, Arc<Live>>>,
    /// Slow commands (`commands::is_slow`) running beside their
    /// connections' readers, across the daemon.
    pub(crate) slow: Arc<tokio::sync::Semaphore>,
    /// Bounds the tasks that handle connections without a place
    /// (`Options::max_refusals` permits).
    pub(crate) refusals: Arc<tokio::sync::Semaphore>,
    /// Held while the keep-running setting and the login service change.
    pub(crate) service: tokio::sync::Mutex<()>,
    pub(crate) conn_ids: AtomicU64,
    pub(crate) rule_ids: AtomicU64,
    pub(crate) phase: watch::Sender<Phase>,
    /// A turn, a session or a git operation ended.
    pub(crate) quieter: Notify,
    /// Home, with symlinks resolved.
    pub(crate) home: PathBuf,
    /// Atrium's data and protected paths, resolved, for the session gates.
    pub(crate) data_paths: Vec<PathBuf>,
    pub(crate) protected_paths: Vec<PathBuf>,
    /// Folders protected whole by resolved path prefix, never listed (D-234):
    /// every systemd user unit search folder, on Linux.
    pub(crate) protected_prefixes: Vec<PathBuf>,
    /// The manager answered, but its unit folders couldn't be had: fail
    /// closed (every non-Read target is a non-rememberable Ask, except under
    /// FullAccess, D-P005).
    pub(crate) unit_discovery_failed: bool,
    /// Dropped last: it removes the socket.
    _lock: InstanceLock,
}

impl Inner {
    pub(crate) fn hub(&self) -> MutexGuard<'_, Hub> {
        self.hub.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn sessions(&self) -> MutexGuard<'_, HashMap<ThreadId, Arc<Live>>> {
        self.sessions.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The work that a draining daemon finishes before it stops: sessions
    /// with a turn open, and git operations (creations and removals of
    /// worktrees too). New work of either kind is refused meanwhile.
    pub(crate) fn running_turns(&self) -> u32 {
        let turns = self
            .sessions()
            .values()
            .filter(|live| live.turn_running())
            .count();
        (turns + git_ops::running(self)) as u32
    }

    pub(crate) fn phase(&self) -> Phase {
        *self.phase.borrow()
    }

    /// Reads a thread's summary from the store and shows it to the inbox
    /// subscribers, posting the notification the change calls for. Every
    /// change to a listed thread goes through here, one at a time, so what
    /// is shown is always the newest the store had.
    pub(crate) async fn refresh_thread(&self, thread: &ThreadId) {
        let _refreshing = self.refresh.lock().await;
        let Ok(Some(summary)) = self.store.thread(thread).await else {
            return;
        };
        let notification = self.hub().thread_changed(summary, now_ms());
        if let Some(notification) = notification {
            self.options.notifier.notify(&notification);
        }
    }

    /// A thread was created: it joins the list.
    pub(crate) async fn thread_added(&self, summary: ThreadSummary) {
        let _refreshing = self.refresh.lock().await;
        self.hub().thread_added(summary);
    }

    /// A thread was archived: it leaves the list.
    pub(crate) async fn thread_removed(&self, thread: &ThreadId) {
        let _refreshing = self.refresh.lock().await;
        self.hub().thread_removed(thread);
    }

    pub(crate) fn request_stop(&self, force: bool) {
        let changed = self.phase.send_if_modified(|phase| {
            let next = match (*phase, force) {
                (Phase::Stopping, _) => return false,
                (_, true) => Phase::Stopping,
                (Phase::Draining, false) => return false,
                (Phase::Running, false) => Phase::Draining,
            };
            *phase = next;
            true
        });
        if changed && force {
            workspaces::stop_now(self);
        }
        self.quieter.notify_waiters();
    }
}

/// A running daemon.
pub struct Daemon {
    inner: Arc<Inner>,
    serving: Option<tokio::task::JoinHandle<()>>,
}

/// `path` with its links followed. A path that doesn't exist (yet) is its
/// deepest existing ancestor, canonicalized, with the missing rest joined as
/// written: the spelling the session gate resolves a not-yet-created target
/// to (contract §9, "deepest existing ancestor canonicalized"). A path with
/// no readable ancestor stays as given.
fn resolved(path: &Path) -> PathBuf {
    if let Ok(found) = std::fs::canonicalize(path) {
        return found;
    }
    let mut missing = Vec::new();
    let mut current = path;
    while let (Some(parent), Some(name)) = (current.parent(), current.file_name()) {
        missing.push(name);
        if let Ok(mut found) = std::fs::canonicalize(parent) {
            found.extend(missing.iter().rev());
            return found;
        }
        current = parent;
    }
    path.to_path_buf()
}

/// What the daemon's app is (D-050, contract §9): the whole `X.app` when the
/// daemon runs from a macOS bundle (`X.app/Contents/MacOS/atriumd`), and
/// otherwise the `atrium` executable beside the daemon, the pair the app's
/// `bridge::daemon_executable()` starts.
fn app_path(daemon_executable: &Path) -> Option<PathBuf> {
    let folder = daemon_executable.parent()?;
    let named = |path: &Path, name: &str| {
        path.file_name()
            .and_then(OsStr::to_str)
            .is_some_and(|found| found.eq_ignore_ascii_case(name))
    };
    let bundle = Some(folder)
        .filter(|macos| named(macos, "MacOS"))
        .and_then(Path::parent)
        .filter(|contents| named(contents, "Contents"))
        .and_then(Path::parent)
        .filter(|bundle| {
            bundle
                .extension()
                .and_then(OsStr::to_str)
                .is_some_and(|extension| extension.eq_ignore_ascii_case("app"))
        });
    Some(match bundle {
        Some(bundle) => bundle.to_path_buf(),
        None => folder.join("atrium"),
    })
}

/// Everything sessions may never write (`atrium-self`; D-050, contract §9):
/// the runtime and data folders, the daemon, its app, and the login service
/// files "keep agents running" installs, with the systemd unit's drop-in
/// folder `atriumd.service.d` on Linux (a tree, like every protected path).
///
/// The service files are protected whether they exist yet or not: an agent
/// creating the plist, the unit or a drop-in is what must be blocked.
///
/// The app is protected when it is there (its bundle always is, holding the
/// daemon), and also when it is missing beside a daemon whose folder holds at
/// most [`APP_FOLDER_MAX_ENTRIES`] entries: an agent must not plant an
/// `atrium` there for the user to start later (it would then become the
/// trusted dev app). In a larger folder (a build's `target/debug/deps`)
/// a missing app is left out: past the gate's listing budget the gate could
/// not establish that name, which makes every call in every thread Unread
/// and never rememberable (M1-53 verification). Nothing there starts an
/// `atrium`.
///
/// `xdg_config_home` is the `XDG_CONFIG_HOME` the service files are placed
/// by ([`Options::xdg_config_home`]).
///
/// **The order matters: the app and the daemon come last** (M1-56). The
/// gate finds every spelling of these paths by listing their folders, in
/// this order, against one listing budget per protected-set build
/// (`FS_MAX_ENTRIES_READ`, shared with the credential roots). The daemon's
/// folder may be larger than that whole budget (a build's
/// `target/debug/deps`); once its listing has used the budget up, every
/// folder that build has not listed yet fails too, and a protected path
/// missing in such a folder has no identity to scope the gap by, so the gap
/// covers every target and every call is Unread (contract rev 4 §2, §8;
/// D-145 rule 4). The service files are mostly missing (Linux's drop-in
/// folder always is) in folders that exist (`~/Library/LaunchAgents`;
/// `~/.config/systemd/user` once any user unit is there), so they are
/// listed before the daemon's folder can use the budget up. The app and the
/// daemon are in the same folder, and a missing app is only listed in a
/// small one (above). The gate's later roots (the credential stores that
/// ask) still come after the daemon's folder: see M1-56's handoff.
fn protected_paths(
    paths: &Paths,
    home: &Path,
    daemon_executable: Option<&Path>,
    xdg_config_home: Option<&OsStr>,
) -> Vec<PathBuf> {
    let mut found = vec![resolved(&paths.runtime_dir), resolved(&paths.data_dir)];
    // Where this environment's install puts the service files, and on Linux
    // also the default `~/.config` place, which systemd's user manager reads
    // when its own environment has no `XDG_CONFIG_HOME`.
    for files in [
        keep_running_files(home, xdg_config_home),
        keep_running_files(home, None),
    ] {
        for path in files.paths() {
            found.extend(entry_and_target(&path));
        }
    }
    // Last: the daemon's folder may be past the gate's listing budget.
    if let Some(daemon) = daemon_executable {
        let daemon = resolved(daemon);
        if let Some(app) = app_path(&daemon)
            && (std::fs::symlink_metadata(&app).is_ok()
                || app
                    .parent()
                    .is_some_and(|folder| has_at_most_entries(folder, APP_FOLDER_MAX_ENTRIES)))
        {
            found.extend(entry_and_target(&app));
        }
        found.push(daemon);
    }
    let mut seen = HashSet::new();
    found.retain(|path| seen.insert(path.clone()));
    found
}

/// Linux: every folder `systemd --user` reads units and drop-ins from
/// (`systemd.unit(5)`), resolved: the defaults under `$XDG_CONFIG_HOME` and
/// `~/.config`, `$XDG_DATA_HOME` and `~/.local/share`, `$XDG_RUNTIME_DIR`, and
/// every folder the user manager and `XDG_*_DIRS` report (`extra_unit_dirs`).
/// The session gate protects each whole, by path prefix, without listing it
/// or its ancestors (D-234): any file in one can change how `atriumd` starts
/// (`service.d/`, drop-ins, other units it depends on). Missing is fine.
/// Nothing on other platforms.
fn systemd_user_paths(
    home: &Path,
    xdg_config_home: Option<&OsStr>,
    xdg_data_home: Option<&OsStr>,
    xdg_runtime_dir: Option<&OsStr>,
    extra_unit_dirs: &[PathBuf],
) -> (Vec<PathBuf>, bool) {
    if !cfg!(target_os = "linux") {
        return (Vec::new(), false);
    }
    let absolute = |value: Option<&OsStr>| {
        value
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    let config = [absolute(xdg_config_home), Some(home.join(".config"))];
    let data = [absolute(xdg_data_home), Some(home.join(".local/share"))];
    let runtime = absolute(xdg_runtime_dir);
    // Every user search location `systemd.unit(5)` lists for `--user`: unit
    // files, `.control` (D-Bus), `transient` and the three generator folders.
    let mut unit_dirs: Vec<PathBuf> = Vec::new();
    for dir in config.into_iter().flatten() {
        unit_dirs.push(dir.join("systemd/user"));
        unit_dirs.push(dir.join("systemd/user.control"));
    }
    for dir in data.into_iter().flatten() {
        unit_dirs.push(dir.join("systemd/user"));
    }
    if let Some(run) = runtime {
        for sub in [
            "user",
            "user.control",
            "transient",
            "generator",
            "generator.early",
            "generator.late",
        ] {
            unit_dirs.push(run.join("systemd").join(sub));
        }
    }
    // The user manager's own search path, which its environment may make
    // differ from the daemon's: every entry, writable or not (D-234).
    unit_dirs.extend(extra_unit_dirs.iter().cloned());
    // Each is protected whole, by resolved path prefix, and never listed.
    // Resolved by the gate's own resolver, so a write and its prefix can't
    // disagree; one it can't establish stays as written and fails closed.
    //
    // What discovery itself depends on is protected too (D-237): the user
    // manager's runtime folder and its bus socket, so a gated rename,
    // replace, chmod or write there is refused.
    let manager_runtime =
        Path::new("/run/user").join(rustix::process::geteuid().as_raw().to_string());
    unit_dirs.push(manager_runtime.join("systemd"));
    unit_dirs.push(manager_runtime.join("bus"));
    let mut seen = HashSet::new();
    let mut unresolved = false;
    let mut found: Vec<PathBuf> = Vec::new();
    for dir in &unit_dirs {
        // Every link met on the way is protected too (D-238): replacing one
        // could redirect the folder. Found by the same walk, link by link.
        found.extend(atrium_core::policy::unit_path_links(dir));
        // The first component that doesn't exist yet, so it can't be created
        // as a link elsewhere (D-239).
        found.extend(atrium_core::policy::first_missing_component(dir));
        match atrium_core::policy::resolve_protected_prefix(dir) {
            Some(path) => {
                // What configures `atriumd` here may be a link out of the
                // folder (D-239).
                if !config_link_targets(&path, &mut found) {
                    unresolved = true;
                }
                found.push(path);
            }
            // Unresolvable (a folder on the way denies the search, ...): no
            // listing, no gap. Both the normalized spelling as written and
            // the first folder that blocks the walk are prefixes, so a gated
            // chmod, rename or write on either, or under the spelling, is
            // refused. The gap only when the blocker can't be found.
            None => {
                found.push(lexical_normal(dir));
                match atrium_core::policy::find_traversal_blocker(dir) {
                    Some(blocker) => found.push(blocker),
                    None => unresolved = true,
                }
            }
        }
    }
    found.retain(|path| seen.insert(path.clone()));
    (found, unresolved)
}

/// The most entries read from a unit folder's `atriumd.service.d/` or
/// `service.d/`; more fails closed.
const CONFIG_FOLDER_MAX_ENTRIES: usize = 1024;

/// In the unit folder `folder`, only what configures `atriumd` is read
/// (D-239): `atriumd.service`, the entries of `atriumd.service.d/` and the
/// entries of `service.d/`, bounded, with no recursive listing. For each that
/// is a link, the link (with the links on its way) and what it leads to are
/// added to `found`, as `entry_and_target` does for the default folders; a
/// link folder's target is protected whole. `false` when something can't be
/// established (an unreadable or oversized folder, a target the gate's
/// resolver can't establish): the caller fails closed with the gap.
fn config_link_targets(folder: &Path, found: &mut Vec<PathBuf>) -> bool {
    // Nothing to read in a path that isn't a folder (the bus socket among the
    // runtime paths) or doesn't exist; a folder that can't be inspected is
    // a failure.
    match std::fs::metadata(folder) {
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => return true,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return true,
        Err(_) => return false,
    }
    let mut complete = true;
    // `false` when a link's target can't be established.
    let add = |entry: &Path, found: &mut Vec<PathBuf>| -> bool {
        // Only NotFound is an acceptable absence; any other failure to
        // inspect the entry (EACCES, ...) can't be told from a link.
        let is_link = match std::fs::symlink_metadata(entry) {
            Ok(meta) => meta.file_type().is_symlink(),
            Err(error) if error.kind() == io::ErrorKind::NotFound => false,
            Err(_) => return false,
        };
        if !is_link {
            return true;
        }
        found.extend(atrium_core::policy::unit_path_links(entry));
        // The first component missing on the way to the target, as for
        // the unit paths themselves (D-239).
        let missing = atrium_core::policy::first_missing_component(entry);
        let covered = missing.is_some();
        found.extend(missing);
        match atrium_core::policy::resolve_protected_prefix(entry) {
            Some(target) => {
                found.push(target);
                true
            }
            // The resolver can't go past a missing folder, but the missing
            // component is a prefix of the target: protected whole.
            None => covered,
        }
    };
    complete &= add(&folder.join("atriumd.service"), found);
    for name in ["atriumd.service.d", "service.d"] {
        let dropins = folder.join(name);
        complete &= add(&dropins, found);
        match std::fs::read_dir(&dropins) {
            Ok(entries) => {
                let mut count = 0;
                for entry in entries {
                    count += 1;
                    if count > CONFIG_FOLDER_MAX_ENTRIES {
                        complete = false;
                        break;
                    }
                    match entry {
                        Ok(entry) => complete &= add(&entry.path(), found),
                        Err(_) => complete = false,
                    }
                }
            }
            // Absent (or not a folder): nothing configures `atriumd` there.
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) => {}
            Err(_) => complete = false,
        }
    }
    complete
}

/// `path` with `.` and `..` applied lexically (no filesystem access).
fn lexical_normal(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push("/");
                }
            }
            other => out.push(other),
        }
    }
    out
}

/// The unit folders to protect beyond the fixed ones: every absolute path
/// the user manager reports (`manager_output` is `systemctl --user show -p UnitPath --value`;
/// empty when it couldn't be asked), and `systemd/user` under
/// each `XDG_CONFIG_DIRS` and `XDG_DATA_DIRS` entry of the daemon's own
/// environment (their defaults when unset).
fn extra_unit_dirs(
    manager_output: &[u8],
    xdg_config_dirs: Option<&OsStr>,
    xdg_data_dirs: Option<&OsStr>,
) -> (Vec<PathBuf>, usize) {
    let parsed = atrium_host::lifecycle::parse_unit_paths(manager_output);
    if parsed.skipped > 0 {
        eprintln!(
            "atriumd: {} word(s) of the user manager's unit paths did not decode to an absolute path and were skipped",
            parsed.skipped
        );
    }
    let mut out = parsed.paths;
    let defaults = |value: Option<&OsStr>, default: &'static str| -> Vec<PathBuf> {
        let value = value
            .filter(|v| !v.is_empty())
            .unwrap_or(OsStr::new(default));
        std::env::split_paths(value).collect()
    };
    for dir in defaults(xdg_config_dirs, "/etc/xdg")
        .into_iter()
        .chain(defaults(xdg_data_dirs, "/usr/local/share:/usr/share"))
    {
        if dir.is_absolute() {
            out.push(dir.join("systemd/user"));
        }
    }
    (out, parsed.skipped)
}

/// The most entries the daemon's folder may hold for a missing app beside
/// it to be protected (review round 1, finding 2). Well under the gate's
/// listing budget (`FS_MAX_ENTRIES_READ`, 16,384 entries per protected-set
/// build), so the gate can establish that the name is missing.
pub const APP_FOLDER_MAX_ENTRIES: usize = 4096;

/// Whether `folder` holds at most `limit` entries. The read stops after
/// `limit + 1` entries, so it costs at most that many directory entries
/// (once, at daemon start). A folder that can't be read counts as large.
fn has_at_most_entries(folder: &Path, limit: usize) -> bool {
    match std::fs::read_dir(folder) {
        Ok(entries) => entries.take(limit.saturating_add(1)).count() <= limit,
        Err(_) => false,
    }
}

/// Both spellings of a protected file that may be a link: the entry itself
/// (its folder resolved), so the link can't be replaced, and what it leads
/// to. One path when they are the same.
fn entry_and_target(path: &Path) -> Vec<PathBuf> {
    let target = resolved(path);
    match (path.parent(), path.file_name()) {
        (Some(folder), Some(name)) => {
            let entry = resolved(folder).join(name);
            if entry == target {
                vec![target]
            } else {
                vec![entry, target]
            }
        }
        _ => vec![target],
    }
}

impl Daemon {
    /// Takes the instance lock, opens the store, recovers what a previous
    /// daemon left running, and only then starts accepting clients.
    pub async fn start(options: Options) -> Result<Self, StartError> {
        let paths = options.paths.clone();
        secure_dir(&paths.runtime_dir)?;
        secure_dir(&paths.data_dir)?;
        secure_dir(&paths.logs_dir)?;
        // Before the stale socket is removed (contract §10).
        let lock = InstanceLock::acquire(&paths)?;
        let store: Arc<SqliteStore> =
            Arc::new(SqliteStore::open(&paths.store, options.store.clone()).await?);
        // M1 test wrappers only implement the M1 store interface.
        let rows = store.workspaces();
        #[cfg(test)]
        let rows = match &options.workspaces_wrapper {
            Some(wrap) => wrap(rows),
            None => rows,
        };
        let ws = workspaces::State::new(rows, &options)?;
        let store: Arc<dyn Store> = match &options.store_wrapper {
            Some(wrap) => wrap(store),
            None => store,
        };
        let ledger = Arc::new(Ledger::new(store.requests()));

        let home = resolved(&options.home);
        let beside_store = |suffix: &str| {
            let mut name = resolved(&paths.store).into_os_string();
            name.push(suffix);
            PathBuf::from(name)
        };
        let data_paths = vec![
            resolved(&paths.store),
            beside_store("-wal"),
            beside_store("-shm"),
            beside_store("-journal"),
            resolved(&paths.snapshots_dir),
            resolved(&paths.logs_dir),
        ];
        let daemon_executable = match &options.daemon_executable {
            Some(path) => Some(path.clone()),
            None => std::env::current_exe().ok(),
        };
        // The user manager's real unit search path (it may differ from this
        // process's environment), asked of systemd at start; the defaults stay
        // protected when there is no manager to ask (no `systemctl`, no user
        // bus: nothing can load a unit). A manager that was there but whose
        // answer couldn't be had (timeout, output too long, a failed read, a
        // word that isn't a path) fails closed: every non-Read target is a
        // non-rememberable Ask (M1-64 round 3), except under FullAccess, which
        // runs it (D-P005).
        let mut unit_discovery_failed = false;
        let manager_output = match options.unit_paths_runner.clone() {
            Some(run) => match tokio::task::spawn_blocking(move || run()).await {
                Ok(Ok(output)) => output,
                Ok(Err(error)) => {
                    eprintln!("atriumd: the user manager's unit paths are unknown: {error}");
                    unit_discovery_failed = !matches!(
                        error.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::NotConnected
                    );
                    Vec::new()
                }
                Err(error) => {
                    eprintln!("atriumd: the user manager's unit paths are unknown: {error}");
                    unit_discovery_failed = true;
                    Vec::new()
                }
            },
            None => Vec::new(),
        };
        let (extra_unit_dirs, skipped) = extra_unit_dirs(
            &manager_output,
            options.xdg_config_dirs.as_deref(),
            options.xdg_data_dirs.as_deref(),
        );
        unit_discovery_failed |= skipped > 0;
        let protected_paths = protected_paths(
            &paths,
            &home,
            daemon_executable.as_deref(),
            options.xdg_config_home.as_deref(),
        );
        let (protected_prefixes, unresolved) = systemd_user_paths(
            &home,
            options.xdg_config_home.as_deref(),
            options.xdg_data_home.as_deref(),
            options.xdg_runtime_dir.as_deref(),
            &extra_unit_dirs,
        );
        // A folder the gate's resolver couldn't establish fails closed too.
        unit_discovery_failed |= unresolved;
        let adapters = options
            .adapters
            .iter()
            .map(|adapter| (adapter.provider(), adapter.clone()))
            .collect();
        let (phase, _) = watch::channel(Phase::Running);
        let refusals = Arc::new(tokio::sync::Semaphore::new(options.max_refusals));
        let inner = Arc::new(Inner {
            ws,
            options,
            store,
            ledger,
            adapters,
            hub: Mutex::new(Hub::default()),
            publish: tokio::sync::Mutex::new(()),
            refresh: tokio::sync::Mutex::new(()),
            sessions: Mutex::new(HashMap::new()),
            slow: Arc::new(tokio::sync::Semaphore::new(MAX_SLOW_COMMANDS)),
            refusals,
            service: tokio::sync::Mutex::new(()),
            conn_ids: AtomicU64::new(1),
            rule_ids: AtomicU64::new(1),
            phase,
            quieter: Notify::new(),
            home,
            data_paths,
            protected_paths,
            protected_prefixes,
            unit_discovery_failed,
            _lock: lock,
        });

        // Before any client is accepted or any session starts (contract §5).
        upkeep::recover(&inner).await?;
        // M2 stage 1 (contract m2-stage1.md S13; M2S1-07a, M2S1-07b).
        workspaces::recover(&inner).await?;
        terminals::recover(&inner).await?;
        commands::reconcile_service(&inner).await;
        let threads = inner.store.threads().await?;
        let settings = inner.store.settings().await?;
        {
            let mut hub = inner.hub();
            hub.load(threads);
            hub.load_notify_settings(&settings);
        }

        let listener = server::bind(&inner.options.paths.socket)?;
        tokio::spawn(upkeep::watch_storage(inner.clone()));
        tokio::spawn(upkeep::snapshot_daily(inner.clone()));
        let serving = tokio::spawn({
            let inner = inner.clone();
            async move {
                server::serve(inner.clone(), listener).await;
                // Signal each owner immediately, then wait for all closing writes.
                tokio::join!(
                    sessions::stop_all(&inner),
                    workspaces::stop_all(&inner),
                    terminals::stop_all(&inner),
                );
            }
        });
        Ok(Self {
            inner,
            serving: Some(serving),
        })
    }

    pub fn socket(&self) -> &Path {
        &self.inner.options.paths.socket
    }

    /// Connections without a place being handled now: never more than
    /// `Options::max_refusals` (gate review N11).
    pub fn refusals_in_flight(&self) -> usize {
        self.inner
            .options
            .max_refusals
            .saturating_sub(self.inner.refusals.available_permits())
    }

    /// `force: false` stops once no turn is running (`SIGTERM`); `true`
    /// stops sessions now, resumable (`SIGINT`).
    pub fn stop(&self, force: bool) {
        self.inner.request_stop(force);
    }

    /// Returns once the daemon has stopped: it was asked to (by
    /// [`Daemon::stop`] or `ShutdownDaemon`) and, unless forced, no turn was
    /// running; its connections are closed and its sessions ended. Call
    /// [`Daemon::stopped`] next, which lets go of the socket and the lock.
    pub async fn served(&mut self) {
        if let Some(serving) = self.serving.as_mut() {
            let _ = serving.await;
            self.serving = None;
        }
    }

    /// Waits until the daemon has been asked to stop and has stopped:
    /// connections closed, sessions ended and their closing events stored,
    /// the socket removed.
    pub async fn stopped(mut self) {
        self.served().await;
        // The lock (and with it the socket) goes when the last task holding
        // the state lets go. Nothing is left running by now, but a task that
        // has finished may not have been dropped yet.
        let mut inner = self.inner;
        for _ in 0..200 {
            match Arc::try_unwrap(inner) {
                Ok(last) => {
                    drop(last);
                    return;
                }
                Err(shared) => inner = shared,
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        eprintln!("atriumd: something still held the daemon's state at exit");
    }
}

/// Runs `work`, then lets the runtime go. Dropping it would wait without a
/// limit for a look at a disk that doesn't answer (`workspaces::disk`), which
/// a stop leaves behind. The process ends next, and the kernel with it frees
/// what such a look still holds.
pub fn run_to_end<T>(runtime: tokio::runtime::Runtime, work: impl Future<Output = T>) -> T {
    let result = runtime.block_on(work);
    runtime.shutdown_timeout(std::time::Duration::from_secs(2));
    result
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::collections::HashSet;
    use std::ffi::OsStr;
    use std::io;
    use std::os::unix::ffi::OsStrExt;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    use super::{
        DEFAULT_PATH_EXTRAS, extract_marked_path, is_fish_shell, login_shell_path_command,
        provider_path, provider_path_with_shell, spawn_login_shell_with_retry,
    };

    #[test]
    fn provider_path_keeps_existing_first_and_appends_in_order() {
        let home = Path::new("/home/alice");
        let allowed: HashSet<&Path> = [
            Path::new("/home/alice/.local/bin"),
            Path::new("/home/alice/.cargo/bin"),
            Path::new("/opt/homebrew/bin"),
        ]
        .into_iter()
        .collect();

        let merged = provider_path(
            Some(OsStr::new("/custom/bin:/usr/bin")),
            home,
            DEFAULT_PATH_EXTRAS.iter().copied(),
            |path| allowed.contains(path),
        );

        let parts: Vec<PathBuf> = std::env::split_paths(&merged).collect();
        assert_eq!(
            parts,
            vec![
                PathBuf::from("/custom/bin"),
                PathBuf::from("/usr/bin"),
                PathBuf::from("/home/alice/.local/bin"),
                PathBuf::from("/home/alice/.cargo/bin"),
                PathBuf::from("/opt/homebrew/bin"),
            ]
        );
    }

    #[test]
    fn provider_path_skips_missing_dirs() {
        let merged = provider_path(
            Some(OsStr::new("/usr/bin:/bin")),
            Path::new("/home/alice"),
            DEFAULT_PATH_EXTRAS.iter().copied(),
            |_| false,
        );
        assert_eq!(merged, OsStr::new("/usr/bin:/bin"));
    }

    #[test]
    fn provider_path_deduplicates_including_trailing_slashes() {
        let home = Path::new("/home/alice");
        let merged = provider_path(
            Some(OsStr::new(
                "/home/alice/.local/bin/:/opt/homebrew/bin:/home/alice/.local/bin:/usr/bin/:/usr/bin",
            )),
            home,
            DEFAULT_PATH_EXTRAS.iter().copied(),
            |_| true,
        );

        let parts: Vec<PathBuf> = std::env::split_paths(&merged).collect();
        assert_eq!(
            parts,
            vec![
                PathBuf::from("/home/alice/.local/bin/"),
                PathBuf::from("/opt/homebrew/bin"),
                PathBuf::from("/usr/bin/"),
                PathBuf::from("/home/alice/.claude/local"),
                PathBuf::from("/home/alice/.npm-global/bin"),
                PathBuf::from("/home/alice/.bun/bin"),
                PathBuf::from("/home/alice/.cargo/bin"),
                PathBuf::from("/usr/local/bin"),
            ]
        );
    }

    #[test]
    fn provider_path_handles_unset_and_empty_path() {
        let home = Path::new("/home/alice");
        let only_local = |path: &Path| path == Path::new("/home/alice/.local/bin");

        let from_none = provider_path(None, home, DEFAULT_PATH_EXTRAS.iter().copied(), only_local);
        assert_eq!(from_none, OsStr::new("/home/alice/.local/bin"));

        let from_empty = provider_path(
            Some(OsStr::new("")),
            home,
            DEFAULT_PATH_EXTRAS.iter().copied(),
            only_local,
        );
        assert_eq!(from_empty, OsStr::new("/home/alice/.local/bin"));

        let from_colons = provider_path(
            Some(OsStr::new(":/usr/bin::/bin:")),
            home,
            DEFAULT_PATH_EXTRAS.iter().copied(),
            only_local,
        );
        assert_eq!(
            from_colons,
            OsStr::new("/usr/bin:/bin:/home/alice/.local/bin")
        );

        let all_empty = provider_path(None, home, DEFAULT_PATH_EXTRAS.iter().copied(), |_| false);
        assert_eq!(all_empty, OsStr::new(""));
    }

    #[test]
    fn provider_path_preserves_non_utf8_entries() {
        let existing = OsStr::from_bytes(b"/opt/\xff/bin:/usr/bin:/opt/\xff/bin/");
        let merged = provider_path(
            Some(existing),
            Path::new("/home/alice"),
            DEFAULT_PATH_EXTRAS.iter().copied(),
            |path| path == Path::new("/home/alice/.local/bin"),
        );

        assert_eq!(
            merged.as_bytes(),
            b"/opt/\xff/bin:/usr/bin:/home/alice/.local/bin"
        );
    }

    #[test]
    fn provider_path_skips_home_candidates_when_home_empty() {
        let merged = provider_path(
            Some(OsStr::new("/usr/bin")),
            Path::new(""),
            DEFAULT_PATH_EXTRAS.iter().copied(),
            |_| true,
        );
        assert_eq!(
            merged,
            OsStr::new("/usr/bin:/opt/homebrew/bin:/usr/local/bin")
        );
    }

    #[test]
    fn provider_path_with_shell_merges_and_deduplicates_in_order() {
        let home = Path::new("/home/alice");
        let existing = OsStr::new("/custom/bin:/usr/bin");
        let shell = OsStr::new(
            "/home/alice/.nvm/versions/node/v22/bin:relative/dir:/usr/bin:/opt/homebrew/bin:/home/alice/.local/bin",
        );
        let merged = provider_path_with_shell(
            Some(existing),
            Some(shell),
            home,
            DEFAULT_PATH_EXTRAS.iter().copied(),
            |p| {
                matches!(
                    p.to_str(),
                    Some(
                        "/home/alice/.local/bin"
                            | "/home/alice/.nvm/versions/node/v22/bin"
                            | "/opt/homebrew/bin"
                            | "/usr/local/bin"
                    )
                )
            },
        );
        let parts: Vec<PathBuf> = std::env::split_paths(&merged).collect();
        assert_eq!(
            parts,
            vec![
                PathBuf::from("/custom/bin"),
                PathBuf::from("/usr/bin"),
                PathBuf::from("/home/alice/.local/bin"),
                PathBuf::from("/home/alice/.nvm/versions/node/v22/bin"),
                PathBuf::from("/opt/homebrew/bin"),
                PathBuf::from("/usr/local/bin"),
            ]
        );
    }

    #[test]
    fn fish_shell_detection_and_marker_extraction() {
        assert!(is_fish_shell(Path::new("/opt/homebrew/bin/fish")));
        assert!(is_fish_shell(Path::new("fish")));
        assert!(!is_fish_shell(Path::new("/bin/zsh")));
        assert!(!is_fish_shell(Path::new("/bin/bash")));

        let fish_cmd = login_shell_path_command(Path::new("/opt/homebrew/bin/fish"));
        assert_eq!(
            fish_cmd,
            "printf '__ATRIUM_PATH_START__%s__ATRIUM_PATH_END__' (string join : -- $PATH)"
        );
        assert!(login_shell_path_command(Path::new("/bin/zsh")).contains("$PATH"));

        let noisy = b"Welcome to fish!\n__ATRIUM_PATH_START__/nvm/bin:/opt/\xff/bin__ATRIUM_PATH_END__\nbye\n";
        assert_eq!(
            extract_marked_path(noisy).as_deref(),
            Some(OsStr::from_bytes(b"/nvm/bin:/opt/\xff/bin"))
        );
        assert_eq!(
            extract_marked_path(b"__ATRIUM_PATH_START____ATRIUM_PATH_END__"),
            None
        );
        assert_eq!(extract_marked_path(b"no markers here"), None);
    }

    #[test]
    fn spawn_login_shell_with_retry_returns_none_when_deadline_expires_before_retry() {
        // 1. Final backoff consumes the remaining budget (`1ms + 2ms == 3ms`):
        // even though the next spawn would succeed (simulating the writer
        // closing during that sleep), no shell may start once the deadline
        // has been reached.
        let base = Instant::now();
        let deadline = base + Duration::from_millis(3);
        let elapsed = Cell::new(Duration::ZERO);
        let mut sleeps = Vec::new();
        let mut attempts = 0usize;
        let result = spawn_login_shell_with_retry(
            deadline,
            || base + elapsed.get(),
            |d| {
                sleeps.push(d);
                elapsed.set(elapsed.get() + d);
            },
            || {
                attempts += 1;
                if attempts <= 2 {
                    Err(io::Error::from(io::ErrorKind::ExecutableFileBusy))
                } else {
                    Ok("started-after-deadline")
                }
            },
        );
        assert_eq!(result, None);
        assert_eq!(attempts, 2);
        assert_eq!(
            sleeps,
            vec![Duration::from_millis(1), Duration::from_millis(2)]
        );
        assert_eq!(elapsed.get(), Duration::from_millis(3));

        // 2. Clock oversleeps past the deadline before a retry: next spawn is
        // skipped even if it would succeed.
        let base = Instant::now();
        let deadline = base + Duration::from_millis(10);
        let elapsed = Cell::new(Duration::ZERO);
        let mut attempts = 0usize;
        let result = spawn_login_shell_with_retry(
            deadline,
            || base + elapsed.get(),
            |_d| elapsed.set(Duration::from_millis(10)),
            || {
                attempts += 1;
                if attempts == 1 {
                    Err(io::Error::from(io::ErrorKind::ExecutableFileBusy))
                } else {
                    Ok("started-after-oversleep")
                }
            },
        );
        assert_eq!(result, None);
        assert_eq!(attempts, 1);

        // 3. Deadline already reached before the first attempt: never spawns.
        let base = Instant::now();
        let mut attempts = 0usize;
        let result = spawn_login_shell_with_retry(
            base,
            || base,
            |_| panic!("unexpected sleep when already expired"),
            || {
                attempts += 1;
                Ok("should-not-start")
            },
        );
        assert_eq!(result, None);
        assert_eq!(attempts, 0);

        // 4. Non-ETXTBSY error returns immediately without retrying or sleeping.
        let base = Instant::now();
        let deadline = base + Duration::from_secs(1);
        let mut attempts = 0usize;
        let mut sleeps = Vec::new();
        let result = spawn_login_shell_with_retry(
            deadline,
            || base,
            |d| sleeps.push(d),
            || {
                attempts += 1;
                Err::<&str, _>(io::Error::from(io::ErrorKind::NotFound))
            },
        );
        assert_eq!(result, None);
        assert_eq!(attempts, 1);
        assert!(sleeps.is_empty());
    }

    // -----------------------------------------------------------------------
    // Protected paths (gate review N4 / O1.1: D-050, contract §9)
    // -----------------------------------------------------------------------

    /// D-234: every unit search folder is a prefix, defaults and reported
    /// ones alike, whoever owns it; none is dropped, however many.
    #[cfg(target_os = "linux")]
    #[test]
    fn every_unit_folder_is_a_protected_prefix() {
        use super::systemd_user_paths;
        let folder = tempfile::tempdir().expect("tempdir");
        let home = folder.path().join("home");
        let extra: Vec<PathBuf> = std::iter::once(PathBuf::from("/usr/lib/systemd/user"))
            .chain((0..1500).map(|k| folder.path().join(format!("u{k}/systemd/user"))))
            .collect();
        let (found, unresolved) = systemd_user_paths(&home, None, None, None, &extra);
        assert!(!unresolved);
        for want in [
            home.join(".config/systemd/user"),
            home.join(".config/systemd/user.control"),
            home.join(".local/share/systemd/user"),
            PathBuf::from("/usr/lib/systemd/user"),
            folder.path().join("u1499/systemd/user"),
        ] {
            assert!(found.contains(&want), "{want:?}");
        }
        // Also the manager's runtime folder and bus (D-237), and the first
        // component missing from each path (D-239: `u<k>` here, and the
        // `home` folder for the defaults), which is protected too.
        assert!(found.contains(&folder.path().join("u1499")));
        assert!(found.contains(&home));
        assert_eq!(found.len(), 5 + extra.len() + 1500 + 1);
    }

    /// The bounded count behind the missing-app rule (review round 1,
    /// finding 2): at most `limit` entries, counted up to `limit + 1`.
    #[test]
    fn a_folder_is_small_up_to_the_limit_and_unreadable_counts_as_large() {
        use super::has_at_most_entries;
        let folder = tempfile::tempdir().expect("tempdir");
        assert!(has_at_most_entries(folder.path(), 0), "empty");
        for name in ["a", "b", "c"] {
            std::fs::write(folder.path().join(name), "").expect("a file");
        }
        assert!(has_at_most_entries(folder.path(), 3));
        assert!(has_at_most_entries(folder.path(), 4));
        assert!(!has_at_most_entries(folder.path(), 2));
        assert!(!has_at_most_entries(folder.path(), 0));
        assert!(!has_at_most_entries(&folder.path().join("missing"), 10));
    }

    #[test]
    fn the_app_is_its_bundle_or_the_executable_beside_the_daemon() {
        use super::app_path;
        assert_eq!(
            app_path(Path::new("/Applications/Atrium.app/Contents/MacOS/atriumd")),
            Some(PathBuf::from("/Applications/Atrium.app"))
        );
        // Any case of the bundle's parts, as on a case-insensitive volume.
        assert_eq!(
            app_path(Path::new("/Apps/Atrium Dev.APP/contents/macos/atriumd")),
            Some(PathBuf::from("/Apps/Atrium Dev.APP"))
        );
        // Not a bundle: the `atrium` beside the daemon.
        for (daemon, app) in [
            ("/opt/atrium/bin/atriumd", "/opt/atrium/bin/atrium"),
            ("/x/Contents/MacOS/atriumd", "/x/Contents/MacOS/atrium"),
            ("/x/Atrium.app/MacOS/atriumd", "/x/Atrium.app/MacOS/atrium"),
            (
                "/x/Atrium.app/Contents/bin/atriumd",
                "/x/Atrium.app/Contents/bin/atrium",
            ),
        ] {
            assert_eq!(
                app_path(Path::new(daemon)),
                Some(PathBuf::from(app)),
                "{daemon}"
            );
        }
    }

    #[test]
    fn a_missing_path_resolves_through_its_deepest_existing_folder() {
        use super::resolved;
        let folder = tempfile::tempdir().expect("tempdir");
        let real = std::fs::canonicalize(folder.path()).expect("canonical");
        std::fs::create_dir(real.join("real")).expect("dir");
        std::os::unix::fs::symlink(real.join("real"), real.join("link")).expect("link");
        // Written through the link and not created yet.
        assert_eq!(
            resolved(&folder.path().join("link/a/b.plist")),
            real.join("real/a/b.plist")
        );
        // An existing path is canonical as before.
        assert_eq!(resolved(&folder.path().join("link")), real.join("real"));
        // A dangling link names itself, its folder resolved.
        std::os::unix::fs::symlink(real.join("nowhere"), real.join("real/dangling")).expect("link");
        assert_eq!(
            resolved(&folder.path().join("link/dangling")),
            real.join("real/dangling")
        );
    }

    #[test]
    fn protected_paths_name_the_service_files_before_they_exist_and_the_app_unless_missing_in_a_large_folder()
     {
        use super::{APP_FOLDER_MAX_ENTRIES, protected_paths};
        let folder = tempfile::tempdir().expect("tempdir");
        let root = std::fs::canonicalize(folder.path()).expect("canonical");
        let home = root.join("home");
        std::fs::create_dir(&home).expect("home");
        let paths = atrium_host::lifecycle::Paths {
            runtime_dir: root.join("run"),
            data_dir: root.join("data"),
            socket: root.join("run/daemon.sock"),
            lock: root.join("run/daemon.lock"),
            store: root.join("data/atrium.db"),
            snapshots_dir: root.join("data/snapshots"),
            logs_dir: root.join("data/logs"),
            app_identity: root.join("data/app-identity.json"),
        };
        let bin = root.join("bin");
        std::fs::create_dir(&bin).expect("bin");
        let daemon = bin.join("atriumd");
        std::fs::write(&daemon, "").expect("daemon");
        // No app beside the daemon in a small folder: the missing app is
        // protected, so an agent can't plant one there.
        let protected = protected_paths(&paths, &home, Some(&daemon), None);
        assert!(protected.contains(&bin.join("atrium")), "{protected:?}");
        assert!(protected.contains(&daemon), "{protected:?}");
        // No app beside a daemon in a folder past the count: left out (the
        // gate could not establish the missing name, and every call would be
        // Unread).
        let big = root.join("big");
        std::fs::create_dir(&big).expect("big");
        for k in 0..APP_FOLDER_MAX_ENTRIES {
            std::fs::File::create(big.join(format!("f{k:05}"))).expect("a file");
        }
        let big_daemon = big.join("atriumd");
        std::fs::write(&big_daemon, "").expect("daemon");
        let protected = protected_paths(&paths, &home, Some(&big_daemon), None);
        assert!(!protected.contains(&big.join("atrium")), "{protected:?}");
        assert!(protected.contains(&big_daemon), "{protected:?}");
        // The same large folder once the app is there: protected.
        std::fs::write(big.join("atrium"), "").expect("app");
        let protected = protected_paths(&paths, &home, Some(&big_daemon), None);
        assert!(protected.contains(&big.join("atrium")), "{protected:?}");
        // With the app there.
        std::fs::write(bin.join("atrium"), "").expect("app");
        // Through the unresolved spelling of the temp folder (`/tmp` and
        // `/var` are links on macOS).
        let protected = protected_paths(&paths, &folder.path().join("home"), Some(&daemon), None);
        let has = |path: PathBuf| {
            assert!(protected.contains(&path), "{path:?} in {protected:?}");
        };
        has(root.join("run"));
        has(root.join("data"));
        has(daemon.clone());
        has(bin.join("atrium"));
        #[cfg(target_os = "macos")]
        has(home.join("Library/LaunchAgents/dev.atrium.daemon.plist"));
        #[cfg(target_os = "linux")]
        {
            has(home.join(".config/systemd/user/atriumd.service"));
            has(home.join(".config/systemd/user/default.target.wants/atriumd.service"));
            has(home.join(".config/systemd/user/atriumd.service.d"));
        }

        // An `XDG_CONFIG_HOME` given through the options (not read from this
        // process's environment here): its place and the default
        // `~/.config` place are both protected on Linux; macOS ignores it.
        let xdg = root.join("xdg");
        let protected = protected_paths(&paths, &home, Some(&daemon), Some(xdg.as_os_str()));
        #[cfg(target_os = "macos")]
        {
            assert!(
                protected.contains(&home.join("Library/LaunchAgents/dev.atrium.daemon.plist")),
                "{protected:?}"
            );
            assert!(
                !protected.iter().any(|path| path.starts_with(&xdg)),
                "{protected:?}"
            );
        }
        #[cfg(target_os = "linux")]
        for config in [xdg.clone(), home.join(".config")] {
            for rel in [
                "systemd/user/atriumd.service",
                "systemd/user/default.target.wants/atriumd.service",
                "systemd/user/atriumd.service.d",
            ] {
                assert!(
                    protected.contains(&config.join(rel)),
                    "{rel} under {config:?} in {protected:?}"
                );
            }
        }

        // In a bundle, the whole bundle.
        let macos = root.join("Atrium.app/Contents/MacOS");
        std::fs::create_dir_all(&macos).expect("bundle");
        let bundled = macos.join("atriumd");
        std::fs::write(&bundled, "").expect("daemon");
        let protected = protected_paths(&paths, &home, Some(&bundled), None);
        assert!(
            protected.contains(&root.join("Atrium.app")),
            "{protected:?}"
        );
        assert!(protected.contains(&bundled), "{protected:?}");
    }

    /// M1-56: the app and the daemon come after every other protected path,
    /// so a daemon folder past the gate's listing budget can't use it up
    /// before the service files' folders are listed.
    #[test]
    fn protected_paths_put_the_app_and_the_daemon_last() {
        use super::protected_paths;
        let folder = tempfile::tempdir().expect("tempdir");
        let root = std::fs::canonicalize(folder.path()).expect("canonical");
        let home = root.join("home");
        std::fs::create_dir(&home).expect("home");
        let paths = atrium_host::lifecycle::Paths {
            runtime_dir: root.join("run"),
            data_dir: root.join("data"),
            socket: root.join("run/daemon.sock"),
            lock: root.join("run/daemon.lock"),
            store: root.join("data/atrium.db"),
            snapshots_dir: root.join("data/snapshots"),
            logs_dir: root.join("data/logs"),
            app_identity: root.join("data/app-identity.json"),
        };
        let bin = root.join("bin");
        std::fs::create_dir(&bin).expect("bin");
        let daemon = bin.join("atriumd");
        std::fs::write(&daemon, "").expect("daemon");
        let app = bin.join("atrium");
        let xdg = root.join("xdg");
        for xdg_config_home in [None, Some(xdg.as_os_str())] {
            let protected = protected_paths(&paths, &home, Some(&daemon), xdg_config_home);
            let n = protected.len();
            assert!(n > 2, "{protected:?}");
            assert_eq!(
                protected[n - 2..],
                [app.clone(), daemon.clone()],
                "{protected:?}"
            );
            assert!(
                protected[..n - 2]
                    .iter()
                    .all(|path| !path.starts_with(&bin)),
                "{protected:?}"
            );
        }
    }
}
