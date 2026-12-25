//! Daemon lifecycle (PLAN §3.1, contract §10).

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

/// Held for the daemon's whole life. Taken *before* a stale socket is removed.
#[derive(Debug)]
pub struct InstanceLock {
    _file: std::fs::File,
    socket: PathBuf,
}

impl Drop for InstanceLock {
    fn drop(&mut self) {
        // `_file` drops after `Drop::drop` returns, so the exclusive `flock` is
        // still held while unlinking our socket.
        let _ = std::fs::remove_file(&self.socket);
    }
}

#[derive(Debug, thiserror::Error)]
pub enum LifecycleError {
    #[error("{}", format_already_running(*.0))]
    AlreadyRunning(Option<u32>),
    /// The runtime directory is a symlink, not owned by the user, or not 0700.
    #[error("unsafe runtime directory {0}: {1}")]
    UnsafeDir(PathBuf, String),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
}

fn format_already_running(pid: Option<u32>) -> String {
    match pid {
        Some(pid) => {
            format!("another daemon is already running (pid {pid}), expected only one instance")
        }
        None => {
            "another daemon is already running (lock held, unknown pid), expected only one instance"
                .into()
        }
    }
}

/// `~/Library/Application Support/Atrium` on macOS, `$XDG_RUNTIME_DIR/atrium`
/// (socket, lock) and `$XDG_DATA_HOME/atrium` (store) on Linux. `ATRIUM_HOME`,
/// when set, replaces both roots (tests and development only; release
/// daemons ignore it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paths {
    pub runtime_dir: PathBuf,
    pub data_dir: PathBuf,
    pub socket: PathBuf,
    /// Holds the daemon's `ProcessIdentity` (JSON) while it runs, so an
    /// upgraded app can find and verify it.
    pub lock: PathBuf,
    /// `data_dir/atrium.db` (+ WAL).
    pub store: PathBuf,
    pub snapshots_dir: PathBuf,
    pub logs_dir: PathBuf,
    /// `data_dir/app-identity.json`, used only by development builds.
    pub app_identity: PathBuf,
}

pub fn default_paths() -> std::io::Result<Paths> {
    #[cfg(debug_assertions)]
    if let Some(atrium_home) = std::env::var_os("ATRIUM_HOME").filter(|v| !v.is_empty()) {
        let root = PathBuf::from(atrium_home);
        return Ok(paths_from_roots(root.clone(), root));
    }

    default_platform_paths()
}

/// Creates the directory 0700 if missing; refuses a symlink, another owner
/// or a looser mode.
pub fn secure_dir(dir: &Path) -> Result<(), LifecycleError> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};

    let my_uid = crate::current_euid();

    match std::fs::symlink_metadata(dir) {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if let Some(parent) = dir.parent()
                && !parent.as_os_str().is_empty()
            {
                std::fs::create_dir_all(parent)?;
            }
            match std::fs::DirBuilder::new().mode(0o700).create(dir) {
                Ok(()) => {
                    let dir_fd = std::fs::OpenOptions::new()
                        .read(true)
                        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
                        .open(dir)?;
                    let fd_meta = dir_fd.metadata()?;
                    if fd_meta.uid() != my_uid {
                        return Err(LifecycleError::UnsafeDir(
                            dir.to_path_buf(),
                            format!("owned by uid {}, expected {my_uid}", fd_meta.uid()),
                        ));
                    }
                    dir_fd.set_permissions(std::fs::Permissions::from_mode(0o700))?;
                }
                Err(ce) if ce.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(ce) => return Err(LifecycleError::Io(ce)),
            }
        }
        Err(e) => return Err(LifecycleError::Io(e)),
    }

    let meta = std::fs::symlink_metadata(dir)?;
    if meta.file_type().is_symlink() {
        return Err(LifecycleError::UnsafeDir(
            dir.to_path_buf(),
            "directory is a symlink, expected a 0700 directory".into(),
        ));
    }
    if !meta.is_dir() {
        return Err(LifecycleError::UnsafeDir(
            dir.to_path_buf(),
            "path is not a directory, expected a 0700 directory".into(),
        ));
    }
    if meta.uid() != my_uid {
        return Err(LifecycleError::UnsafeDir(
            dir.to_path_buf(),
            format!("owned by uid {}, expected {my_uid}", meta.uid()),
        ));
    }
    let mode = meta.mode() & 0o7777;
    if mode != 0o700 {
        return Err(LifecycleError::UnsafeDir(
            dir.to_path_buf(),
            format!("permissions {mode:04o}, expected 0700"),
        ));
    }
    Ok(())
}

impl InstanceLock {
    pub fn acquire(paths: &Paths) -> Result<Self, LifecycleError> {
        use std::io::{Read, Seek, SeekFrom, Write};
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};

        secure_dir(&paths.runtime_dir)?;
        if let Some(lock_parent) = paths.lock.parent()
            && !lock_parent.as_os_str().is_empty()
            && lock_parent != paths.runtime_dir
        {
            secure_dir(lock_parent)?;
        }

        let my_uid = crate::current_euid();
        if let Ok(existing) = std::fs::symlink_metadata(&paths.lock) {
            if existing.file_type().is_symlink() {
                return Err(LifecycleError::UnsafeDir(
                    paths.lock.clone(),
                    "lock file is a symlink, expected a 0600 regular file".into(),
                ));
            }
            if !existing.is_file() {
                return Err(LifecycleError::UnsafeDir(
                    paths.lock.clone(),
                    "lock path is not a regular file, expected a 0600 regular file".into(),
                ));
            }
            if existing.uid() != my_uid {
                return Err(LifecycleError::UnsafeDir(
                    paths.lock.clone(),
                    format!(
                        "lock file owned by uid {}, expected {my_uid}",
                        existing.uid()
                    ),
                ));
            }
        }

        let mut file = match std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&paths.lock)
        {
            Ok(f) => f,
            Err(e) if e.raw_os_error() == Some(libc::ELOOP) => {
                return Err(LifecycleError::UnsafeDir(
                    paths.lock.clone(),
                    "lock file is a symlink, expected a 0600 regular file".into(),
                ));
            }
            Err(e) => return Err(LifecycleError::Io(e)),
        };

        let fd_meta = file.metadata()?;
        if !fd_meta.is_file() {
            return Err(LifecycleError::UnsafeDir(
                paths.lock.clone(),
                "lock path is not a regular file, expected a 0600 regular file".into(),
            ));
        }
        if fd_meta.uid() != my_uid {
            return Err(LifecycleError::UnsafeDir(
                paths.lock.clone(),
                format!(
                    "lock file owned by uid {}, expected {my_uid}",
                    fd_meta.uid()
                ),
            ));
        }

        match file.try_lock() {
            Ok(()) => {}
            Err(std::fs::TryLockError::WouldBlock) => {
                let mut buf = Vec::new();
                let _ = file.seek(SeekFrom::Start(0));
                let _ = (&file).take(8192).read_to_end(&mut buf);
                let holder_pid = serde_json::from_slice::<crate::supervise::ProcessIdentity>(&buf)
                    .ok()
                    .map(|id| id.pid);
                return Err(LifecycleError::AlreadyRunning(holder_pid));
            }
            Err(std::fs::TryLockError::Error(e)) => return Err(LifecycleError::Io(e)),
        }

        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;

        let my_identity = crate::supervise::identify(std::process::id())?.ok_or_else(|| {
            std::io::Error::other("cannot determine current daemon ProcessIdentity")
        })?;
        let json = serde_json::to_vec(&my_identity).map_err(std::io::Error::other)?;
        file.set_len(0)?;
        file.seek(SeekFrom::Start(0))?;
        file.write_all(&json)?;
        file.sync_data()?;

        // Stale socket cleanup runs strictly AFTER taking the exclusive lock.
        match std::fs::remove_file(&paths.socket) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(LifecycleError::Io(e)),
        }

        Ok(Self {
            _file: file,
            socket: paths.socket.clone(),
        })
    }
}

fn detached_command(
    executable: &Path,
    args: &[String],
    stdout: std::process::Stdio,
    stderr: std::process::Stdio,
) -> std::process::Command {
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};

    let mut cmd = Command::new(executable);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(stdout)
        .stderr(stderr);

    // SAFETY: `setsid` is async-signal-safe (POSIX.1-2008), takes no arguments,
    // and touches no Rust heap or shared state between `fork` and `exec`.
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }

    cmd
}

fn reap_in_background(mut child: std::process::Child) {
    // Reap in the background if the daemon exits while this caller is still
    // running, without killing the daemon if this caller exits first.
    let _ = std::thread::Builder::new()
        .name("atriumd-reaper".into())
        .spawn(move || {
            let _ = child.wait();
        });
}

/// Starts `atriumd` detached (new session, stdio to the log file), for the
/// app when it finds no daemon. The log is opened with `O_NOFOLLOW`, created
/// mode 0600, and refused if it exists with another owner or a looser mode.
/// Returns its pid.
///
/// `atriumd` handles `SIGTERM` by exiting once no turn is running, and
/// `SIGINT` by interrupting running turns (resumable) and exiting now.
pub fn spawn_detached(executable: &Path, args: &[String], log: &Path) -> std::io::Result<u32> {
    use std::process::Stdio;

    let stdout_log = open_private_log(log)?;
    let stderr_log = stdout_log.try_clone()?;
    let mut cmd = detached_command(
        executable,
        args,
        Stdio::from(stdout_log),
        Stdio::from(stderr_log),
    );
    let child = cmd.spawn()?;
    let pid = child.id();
    reap_in_background(child);
    Ok(pid)
}

/// Who listens on a socket.
enum Listener {
    /// Nobody yet, or the question couldn't be asked.
    Nobody,
    /// Somebody the system doesn't name: it closed at once (macOS), or its
    /// queue is full (Linux). A daemon that has just started does neither.
    Unnamed,
    Process(u32),
}

/// Asks by connecting.
///
/// Tokio connects without blocking: on Linux, a connection to a daemon that
/// hangs and has a full queue would otherwise wait for as long as it hangs.
/// It runs in a thread of its own because the caller's may already be in a
/// runtime.
fn listener(socket: &Path) -> Listener {
    let ask = || {
        let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
            .enable_io()
            .build()
        else {
            return Listener::Nobody;
        };
        match runtime.block_on(tokio::net::UnixStream::connect(socket)) {
            Ok(stream) => stream
                .peer_cred()
                .ok()
                .and_then(|peer| u32::try_from(peer.pid()?).ok())
                .map_or(Listener::Unnamed, Listener::Process),
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => Listener::Unnamed,
            Err(_) => Listener::Nobody,
        }
    };
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .name("atriumd-ready".into())
            .spawn_scoped(scope, ask)
            .ok()
            .and_then(|asking| asking.join().ok())
            .unwrap_or(Listener::Nobody)
    })
}

/// Tells one socket file from the next at the same path. The time of the last
/// change is there because a new file can get the old one's inode. It moves
/// while the file is being bound, and with a `chmod`, so a daemon that is just
/// coming up can look like two or three.
type SocketFile = (u64, u64, i64, i64);

fn socket_file(socket: &Path) -> Option<SocketFile> {
    use std::os::unix::fs::MetadataExt;

    let meta = std::fs::metadata(socket).ok()?;
    Some((meta.dev(), meta.ino(), meta.ctime(), meta.ctime_nsec()))
}

/// Whether process `pid` listens on `socket`.
///
/// `other` is the file known to be somebody else's. Its owner isn't asked,
/// because each question takes one of the few places that a full daemon has
/// for more connections, and for seconds.
fn listens(pid: u32, socket: &Path, other: &mut Option<SocketFile>) -> bool {
    let file = socket_file(socket);
    if file.is_none() {
        *other = None;
    }
    if file == *other {
        return false;
    }
    match listener(socket) {
        Listener::Nobody => false,
        Listener::Process(listener) if listener == pid => true,
        Listener::Process(_) | Listener::Unnamed => {
            *other = file;
            false
        }
    }
}

/// Starts `executable` detached and waits up to `startup_wait` for it to
/// listen on `ready` (the daemon's socket) or to exit. A socket file that
/// somebody else left or listens on doesn't count.
///
/// If the process exits within `startup_wait`, returns an error with the last
/// lines it wrote to the log (or stderr). If `log` itself cannot be opened,
/// captures stderr through a pipe during `startup_wait` so a start-up refusal
/// is still returned; if the process stays alive without a private log, kills
/// it and returns the log-open error.
pub fn spawn_detached_wait(
    executable: &Path,
    args: &[String],
    log: &Path,
    ready: &Path,
    startup_wait: std::time::Duration,
) -> std::io::Result<u32> {
    use std::process::Stdio;

    const POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(10);
    const MAX_STDERR_BYTES: usize = 8192;
    const MAX_STDERR_LINES: usize = 5;

    match open_private_log(log) {
        Ok(stdout_log) => {
            let start_offset = stdout_log.metadata().map(|m| m.len()).unwrap_or(0);
            let stderr_log = stdout_log.try_clone()?;
            let mut cmd = detached_command(
                executable,
                args,
                Stdio::from(stdout_log),
                Stdio::from(stderr_log),
            );
            // A daemon always binds a new file, so this one isn't the new
            // daemon's, whoever listens on it.
            let mut other = socket_file(ready);
            let mut child = cmd.spawn()?;
            let pid = child.id();
            let deadline = std::time::Instant::now() + startup_wait;

            loop {
                // Read before the process is looked at: one that exited in
                // time is then noticed, however late this thread gets to run.
                let late = std::time::Instant::now() >= deadline;
                match child.try_wait() {
                    Ok(Some(status)) => {
                        let tail = read_new_log_tail(
                            log,
                            start_offset,
                            MAX_STDERR_BYTES,
                            MAX_STDERR_LINES,
                        );
                        let message = if tail.is_empty() {
                            format!("daemon exited during startup ({status})")
                        } else {
                            tail
                        };
                        return Err(std::io::Error::other(message));
                    }
                    Ok(None) => {}
                    Err(err) => {
                        reap_in_background(child);
                        return Err(err);
                    }
                }
                if late || listens(pid, ready, &mut other) {
                    reap_in_background(child);
                    return Ok(pid);
                }
                std::thread::sleep(POLL_INTERVAL);
            }
        }
        Err(log_err) => {
            let mut cmd = detached_command(executable, args, Stdio::null(), Stdio::piped());
            let mut child = cmd.spawn()?;
            let deadline = std::time::Instant::now() + startup_wait;

            loop {
                // As above: its own reason counts if it exited in time.
                let late = std::time::Instant::now() >= deadline;
                match child.try_wait() {
                    Ok(Some(_status)) => {
                        let tail =
                            read_pipe_tail(child.stderr.take(), MAX_STDERR_BYTES, MAX_STDERR_LINES);
                        if !tail.is_empty() {
                            return Err(std::io::Error::other(tail));
                        }
                        return Err(log_err);
                    }
                    Ok(None) => {}
                    Err(err) => {
                        // Never leave a daemon running without a private log file.
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err(err);
                    }
                }
                if late {
                    // Never leave a daemon running without a private log file.
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(std::io::Error::new(
                        log_err.kind(),
                        format!(
                            "daemon was started and then stopped because its log could not be opened: {log_err}"
                        ),
                    ));
                }
                std::thread::sleep(POLL_INTERVAL);
            }
        }
    }
}

fn tail_lines(text: &str, max_lines: usize) -> String {
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim_end)
        .filter(|line| !line.is_empty())
        .collect();
    let start = lines.len().saturating_sub(max_lines);
    lines[start..].join("\n")
}

fn read_new_log_tail(log: &Path, start_offset: u64, max_bytes: usize, max_lines: usize) -> String {
    use std::io::{Read, Seek, SeekFrom};

    let Ok(mut file) = std::fs::File::open(log) else {
        return String::new();
    };
    let end = file.metadata().map(|m| m.len()).unwrap_or(0);
    let from = start_offset.max(end.saturating_sub(max_bytes as u64));
    if file.seek(SeekFrom::Start(from)).is_err() {
        return String::new();
    }
    let mut buf = Vec::new();
    if file.take(max_bytes as u64).read_to_end(&mut buf).is_err() {
        return String::new();
    }
    let text = String::from_utf8_lossy(&buf);
    tail_lines(&text, max_lines)
}

fn read_pipe_tail(
    pipe: Option<std::process::ChildStderr>,
    max_bytes: usize,
    max_lines: usize,
) -> String {
    use std::io::Read;

    let Some(stderr) = pipe else {
        return String::new();
    };
    let mut buf = Vec::new();
    let _ = stderr.take(max_bytes as u64).read_to_end(&mut buf);
    let text = String::from_utf8_lossy(&buf);
    tail_lines(&text, max_lines)
}

/// "Keep agents running after quitting": a launchd LaunchAgent (macOS) or a
/// systemd user unit (Linux) that starts `executable` at login.
///
/// This only writes Atrium's own service file; it never runs `launchctl` or
/// `systemctl` (that could stop the daemon that is running now). The job
/// restarts the daemon only after a crash (`KeepAlive` = `{SuccessfulExit:
/// false}` on launchd, `Restart=on-failure` on systemd). The change takes
/// effect at the next login.
pub fn install_keep_running(executable: &Path) -> std::io::Result<()> {
    let files = current_keep_running_files()?;
    #[cfg(target_os = "macos")]
    {
        install_launchd_agent(&files, executable)
    }
    #[cfg(target_os = "linux")]
    {
        install_systemd_unit(&files, executable)
    }
}

/// Removes Atrium's own service file (and nothing else). Doesn't run
/// `launchctl` or `systemctl`, so a daemon that is running keeps running; the
/// change takes effect at the next login.
pub fn remove_keep_running() -> std::io::Result<()> {
    remove_keep_running_files(&current_keep_running_files()?)
}

/// Atrium's own login service files: what [`install_keep_running`] writes
/// and [`remove_keep_running`] removes, and the unit's drop-in folder. The
/// daemon also protects all of them from writes (`atrium-self`, D-050,
/// contract §9), whether they exist or not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeepRunningFiles {
    /// The launchd agent (macOS) or the systemd user unit (Linux).
    pub service: PathBuf,
    /// The `default.target.wants` link that enables the unit (Linux only).
    pub enable_link: Option<PathBuf>,
    /// The unit's drop-in folder, `atriumd.service.d` beside the unit (Linux
    /// only). systemd applies every `*.conf` in it over the unit (an
    /// `ExecStart=` there replaces the daemon), so the daemon protects it as
    /// a whole tree. Atrium never writes it, and [`remove_keep_running`]
    /// leaves it alone: agents can't write it, so only the user can have put
    /// anything there.
    pub drop_in_dir: Option<PathBuf>,
}

impl KeepRunningFiles {
    /// Every path to protect: the service first, then the enabling link and
    /// the drop-in folder (a tree).
    pub fn paths(&self) -> Vec<PathBuf> {
        std::iter::once(self.service.clone())
            .chain(self.enable_link.clone())
            .chain(self.drop_in_dir.clone())
            .collect()
    }
}

/// Where Atrium's login service files are for `home`.
///
/// - macOS: `<home>/Library/LaunchAgents/dev.atrium.daemon.plist`.
/// - Linux: the unit `<config>/systemd/user/atriumd.service`, its link
///   `<config>/systemd/user/default.target.wants/atriumd.service` and its
///   drop-in folder `<config>/systemd/user/atriumd.service.d`, where
///   `<config>` is `xdg_config_home` (the value of `$XDG_CONFIG_HOME`) when it
///   is an absolute path, and `<home>/.config` otherwise.
///
/// [`install_keep_running`] and [`remove_keep_running`] use it with the
/// process's own `HOME` and `XDG_CONFIG_HOME`, so the files the daemon
/// protects and the ones it installs can't drift apart.
pub fn keep_running_files(home: &Path, xdg_config_home: Option<&OsStr>) -> KeepRunningFiles {
    #[cfg(target_os = "macos")]
    {
        let _ = xdg_config_home;
        launchd_files(home)
    }
    #[cfg(target_os = "linux")]
    {
        systemd_files(&linux_config_home(home, xdg_config_home))
    }
}

/// One deadline for the whole unit-paths query: starting the command,
/// reading its output and its exit.
pub const UNIT_PATHS_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);
/// The most output read from it, in bytes.
const UNIT_PATHS_MAX_OUTPUT: usize = 1024 * 1024;
/// The longest path, in bytes. There is no cap on how many are kept (D-234:
/// every one is protected); the output cap above bounds them.
const UNIT_PATHS_MAX_PATH_BYTES: usize = 4096;

/// Where `systemctl` may be: the first of these that [`trusted_executable`]
/// accepts is run. Never looked up through `PATH` (a writable directory
/// early in it would run attacker code at daemon start).
pub const SYSTEMCTL_CANDIDATES: [&str; 2] = ["/usr/bin/systemctl", "/bin/systemctl"];

/// The first of `candidates` that is a regular file owned by root and not
/// writable by its group or by others.
pub fn trusted_executable(candidates: &[&Path]) -> Option<PathBuf> {
    use std::os::unix::fs::MetadataExt;
    candidates
        .iter()
        .find(|path| {
            std::fs::metadata(path)
                .is_ok_and(|m| m.is_file() && m.uid() == 0 && m.mode() & 0o022 == 0)
        })
        .map(|path| path.to_path_buf())
}

/// Asks the running user manager for its unit search paths
/// (`systemctl --user show -p UnitPath --value`: one line of space-separated
/// paths), with the trusted `systemctl` ([`SYSTEMCTL_CANDIDATES`]). The
/// manager's `XDG_CONFIG_DIRS`, `XDG_DATA_DIRS` and `SYSTEMD_UNIT_PATH` may
/// differ from the daemon's environment.
///
/// The endpoint is chosen here, never inherited: the query runs with a
/// cleared environment and only `XDG_RUNTIME_DIR=/run/user/<euid>`,
/// `DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/<euid>/bus` and `LANG=C`,
/// so a redirected bus address can't steer it to another manager (or none).
/// `NotConnected` means there is no manager: `/run/user/<euid>/systemd` isn't
/// a directory of the user's. Once it is there, every failure (no trusted
/// `systemctl`, a non-zero exit, nothing said, a timeout, output too long) is
/// an error of another kind, a failed discovery, which the daemon fails
/// closed on.
pub fn run_systemctl_unit_paths() -> std::io::Result<Vec<u8>> {
    let candidates: Vec<&Path> = SYSTEMCTL_CANDIDATES.iter().map(Path::new).collect();
    // SAFETY: `geteuid` has no preconditions and cannot fail.
    let euid = unsafe { libc::geteuid() };
    query_user_manager(
        Path::new("/run/user"),
        euid,
        trusted_executable(&candidates).as_deref(),
        UNIT_PATHS_TIMEOUT,
    )
}

/// Whether user `uid` has a running manager's runtime folder under
/// `run_root` (`/run/user`): `<run_root>/<uid>/systemd`, a directory (lstat)
/// owned by `uid`.
pub fn user_manager_present(run_root: &Path, uid: u32) -> bool {
    use std::os::unix::fs::MetadataExt;
    std::fs::symlink_metadata(run_root.join(uid.to_string()).join("systemd"))
        .is_ok_and(|m| m.is_dir() && m.uid() == uid)
}

/// [`run_systemctl_unit_paths`] with the runtime root, the user, the
/// `systemctl` to run (`None`: there is no trusted one) and the timeout given.
pub fn query_user_manager(
    run_root: &Path,
    uid: u32,
    systemctl: Option<&Path>,
    timeout: std::time::Duration,
) -> std::io::Result<Vec<u8>> {
    use std::io::{Error, ErrorKind};
    if !user_manager_present(run_root, uid) {
        return Err(Error::new(
            ErrorKind::NotConnected,
            "no user manager runtime folder",
        ));
    }
    // The manager is there: nothing below may read as "no manager".
    let failed = |e: Error| match e.kind() {
        ErrorKind::NotFound | ErrorKind::NotConnected => Error::other(e.to_string()),
        _ => e,
    };
    let Some(systemctl) = systemctl else {
        return Err(Error::other(
            "a user manager is running but there is no trusted systemctl (root-owned, not group or world writable)",
        ));
    };
    let runtime = run_root.join(uid.to_string());
    let mut bus = OsString::from("unix:path=");
    bus.push(runtime.join("bus"));
    let env: [(&str, OsString); 3] = [
        ("XDG_RUNTIME_DIR", runtime.into_os_string()),
        ("DBUS_SESSION_BUS_ADDRESS", bus),
        ("LANG", OsString::from("C")),
    ];
    let output = run_unit_paths_command_env(
        systemctl.as_os_str(),
        &["--user", "show", "-p", "UnitPath", "--value"],
        Some(&env),
        timeout,
    )
    .map_err(failed)?;
    if output.iter().all(u8::is_ascii_whitespace) {
        return Err(Error::other("the user manager reported no unit paths"));
    }
    Ok(output)
}

/// Runs `program` with `args` and returns its stdout, under one deadline
/// (`timeout`) for starting, reading and exiting. The child runs in its own
/// process group. Whatever way this returns, the whole group is killed while
/// the child (the group's leader) is still unreaped, so its process group id
/// can't have been reused, and only then is the child reaped (`Group`'s
/// drop does it on every early return). A descendant holding stdout open
/// therefore can't hold the caller up. Output past [`UNIT_PATHS_MAX_OUTPUT`]
/// bytes is an error (`Other`), as is a non-zero exit (`NotConnected`) and a
/// timeout (`TimedOut`).
pub fn run_unit_paths_command(
    program: &OsStr,
    args: &[&str],
    timeout: std::time::Duration,
) -> std::io::Result<Vec<u8>> {
    run_unit_paths_command_env(program, args, None, timeout)
}

/// [`run_unit_paths_command`] with the child's environment given: `Some`
/// clears the inherited one and sets only these, `None` inherits.
pub fn run_unit_paths_command_env(
    program: &OsStr,
    args: &[&str],
    env: Option<&[(&str, OsString)]>,
    timeout: std::time::Duration,
) -> std::io::Result<Vec<u8>> {
    use std::io::{Error, ErrorKind, Read};
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};
    use std::sync::mpsc::{RecvTimeoutError, channel};
    use std::time::Instant;

    let deadline = Instant::now() + timeout;
    let mut command = Command::new(program);
    command.args(args);
    if let Some(env) = env {
        command.env_clear();
        for (name, value) in env {
            command.env(name, value);
        }
    }
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()?;
    let stdout = child.stdout.take();
    let mut group = Group {
        pgid: child.id() as libc::pid_t,
        child: Some(child),
    };
    let Some(mut stdout) = stdout else {
        return Err(Error::other("no stdout"));
    };
    // Chunks from the reader; `Ok(empty)` is the end of the output. The
    // reader is never joined: it ends when the group's writers are gone.
    let (tx, rx) = channel::<std::io::Result<Vec<u8>>>();
    std::thread::Builder::new()
        .name("unit-paths-reader".into())
        .spawn(move || {
            let mut buf = [0u8; 4096];
            loop {
                match stdout.read(&mut buf) {
                    Ok(0) => {
                        let _ = tx.send(Ok(Vec::new()));
                        return;
                    }
                    Ok(n) => {
                        if tx.send(Ok(buf[..n].to_vec())).is_err() {
                            return;
                        }
                    }
                    Err(e) if e.kind() == ErrorKind::Interrupted => {}
                    Err(e) => {
                        let _ = tx.send(Err(e));
                        return;
                    }
                }
            }
        })?;
    let timed_out = || Error::new(ErrorKind::TimedOut, "the unit-paths query timed out");
    let mut out = Vec::new();
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        match rx.recv_timeout(remaining) {
            Ok(Ok(chunk)) if chunk.is_empty() => break,
            Ok(Ok(chunk)) => {
                out.extend_from_slice(&chunk);
                if out.len() > UNIT_PATHS_MAX_OUTPUT {
                    return Err(Error::other("the unit-paths output is too long"));
                }
            }
            Ok(Err(e)) => return Err(e),
            Err(RecvTimeoutError::Timeout) => return Err(timed_out()),
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    // The output is complete; the exit is under the same deadline.
    while !group.exited() {
        if Instant::now() >= deadline {
            return Err(timed_out());
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let status = group.finish()?;
    if !status.success() {
        // `systemctl --user` exits non-zero when there is no user manager or
        // bus to ask (WSL often has none): `NotConnected`, which the daemon
        // reads as "no manager", unlike a timeout or too long an output.
        return Err(Error::new(
            ErrorKind::NotConnected,
            format!("the command exited with {status}"),
        ));
    }
    Ok(out)
}

/// A started child and its process group. Dropping it kills the group and
/// reaps the child.
struct Group {
    pgid: libc::pid_t,
    child: Option<std::process::Child>,
}

impl Group {
    /// Whether the child has exited, without reaping it (`WNOWAIT`), so its
    /// pid, which is the group's id, stays taken.
    fn exited(&self) -> bool {
        let Some(child) = &self.child else {
            return true;
        };
        // SAFETY: `siginfo_t` is plain data that `waitid` fills in.
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        // SAFETY: `info` is valid for writes; the pid is our own child.
        let result = unsafe {
            libc::waitid(
                libc::P_PID,
                child.id() as libc::id_t,
                &mut info,
                libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
            )
        };
        // Success with a zero pid means "still running". On an error (the
        // child is gone) there is nothing to wait for.
        #[cfg(target_os = "linux")]
        // SAFETY: reading the pid field `waitid` set.
        let pid = unsafe { info.si_pid() };
        #[cfg(not(target_os = "linux"))]
        let pid = info.si_pid;
        result != 0 || pid != 0
    }

    /// Kills the group while the leader is still unreaped (a zombie holds
    /// the group id), then reaps the leader.
    fn finish(&mut self) -> std::io::Result<std::process::ExitStatus> {
        let Some(mut child) = self.child.take() else {
            return Err(std::io::Error::other("already reaped"));
        };
        // SAFETY: signals the group this call's child leads; the leader is
        // unreaped, so the id can't belong to anything else.
        unsafe { libc::killpg(self.pgid, libc::SIGKILL) };
        child.wait()
    }
}

impl Drop for Group {
    fn drop(&mut self) {
        let _ = self.finish();
    }
}

/// The unit search paths in the output of `systemctl --user show -p
/// UnitPath --value`, decoded from the grammar systemd prints string arrays
/// in (`shell_maybe_quote`, `src/shared/bus-print-properties.c`): words
/// separated by white space, each a run of bare characters, `"..."` (a
/// backslash escapes the next character), `'...'` and `$'...'` (C escapes:
/// `\n \t \\ \' \" \xHH \NNN`), a backslash outside quotes escaping the next
/// character. A word that doesn't decode (an unterminated quote) or isn't an
/// absolute path of at most 4096 bytes with no NUL is skipped, counted in
/// `skipped`. Every path is kept, once (the output is read up to
/// [`UNIT_PATHS_MAX_OUTPUT`] bytes, which bounds their number).
pub fn parse_unit_paths(output: &[u8]) -> ParsedUnitPaths {
    use std::os::unix::ffi::OsStrExt;
    let mut parsed = ParsedUnitPaths {
        paths: Vec::new(),
        skipped: 0,
    };
    let mut seen = std::collections::HashSet::new();
    for readings in shell_words(output) {
        let mut any = false;
        for reading in readings {
            if reading.first() != Some(&b'/')
                || reading.len() > UNIT_PATHS_MAX_PATH_BYTES
                || reading.contains(&0)
            {
                continue;
            }
            any = true;
            let path = PathBuf::from(OsStr::from_bytes(&reading));
            if seen.insert(path.clone()) {
                parsed.paths.push(path);
            }
        }
        if !any {
            parsed.skipped += 1;
        }
    }
    parsed
}

/// What [`parse_unit_paths`] found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedUnitPaths {
    pub paths: Vec<PathBuf>,
    /// Words that didn't decode or weren't an absolute path.
    pub skipped: usize,
}

/// The readings of a word: normally one; an escape that isn't known doubles
/// them (the backslash kept, and dropped), up to [`MAX_READINGS`].
struct Reading(Vec<Vec<u8>>);

const MAX_READINGS: usize = 16;

impl Reading {
    fn push(&mut self, byte: u8) {
        for reading in &mut self.0 {
            reading.push(byte);
        }
    }

    /// An escape that isn't known: both the literal text and the text with
    /// the backslash dropped are readings.
    fn fork(&mut self, literal: &[u8], dropped: &[u8]) {
        if self.0.len() * 2 > MAX_READINGS {
            for reading in &mut self.0 {
                reading.extend_from_slice(literal);
            }
            return;
        }
        let mut other = self.0.clone();
        for reading in &mut self.0 {
            reading.extend_from_slice(literal);
        }
        for reading in &mut other {
            reading.extend_from_slice(dropped);
        }
        self.0.extend(other);
    }
}

/// The words of `input`: each with its readings, none when it doesn't decode.
/// Inside `"..."` a backslash escape is a C escape (`cescape`: `\t \n \a \b
/// \f \r \v \\ \"`, octal `\NNN`, `\xHH`) or a backslash before `$` or a
/// backtick (`shell_maybe_quote`); any other is unknown, so both the literal
/// and the backslash-dropped readings are kept.
fn shell_words(input: &[u8]) -> Vec<Vec<Vec<u8>>> {
    let mut words = Vec::new();
    let mut i = 0;
    while i < input.len() {
        if input[i].is_ascii_whitespace() {
            i += 1;
            continue;
        }
        let mut word = Reading(vec![Vec::new()]);
        let mut valid = true;
        while i < input.len() && !input[i].is_ascii_whitespace() {
            match input[i] {
                b'"' => {
                    i += 1;
                    loop {
                        match input.get(i) {
                            None => {
                                valid = false;
                                break;
                            }
                            Some(b'"') => {
                                i += 1;
                                break;
                            }
                            Some(b'\\') => {
                                let mut j = i + 1;
                                match input.get(j) {
                                    None => {
                                        valid = false;
                                        i += 1;
                                    }
                                    Some(&c @ (b'$' | b'`')) => {
                                        word.push(c);
                                        i += 2;
                                    }
                                    Some(&c) => {
                                        let known = !matches!(c, b'\'' | b'?')
                                            && ansi_c_escape(input, &mut j).is_some();
                                        if known {
                                            let mut k = i + 1;
                                            if let Some(byte) = ansi_c_escape(input, &mut k) {
                                                word.push(byte);
                                            }
                                            i = k;
                                        } else {
                                            word.fork(&[b'\\', c], &[c]);
                                            i += 2;
                                        }
                                    }
                                }
                            }
                            Some(&c) => {
                                word.push(c);
                                i += 1;
                            }
                        }
                    }
                }
                b'\'' => {
                    i += 1;
                    match input[i..].iter().position(|b| *b == b'\'') {
                        Some(n) => {
                            for &c in &input[i..i + n] {
                                word.push(c);
                            }
                            i += n + 1;
                        }
                        None => {
                            valid = false;
                            i = input.len();
                        }
                    }
                }
                b'$' if input.get(i + 1) == Some(&b'\'') => {
                    i += 2;
                    loop {
                        match input.get(i) {
                            None => {
                                valid = false;
                                break;
                            }
                            Some(b'\'') => {
                                i += 1;
                                break;
                            }
                            Some(b'\\') => {
                                i += 1;
                                match ansi_c_escape(input, &mut i) {
                                    Some(byte) => word.push(byte),
                                    None => valid = false,
                                }
                            }
                            Some(&c) => {
                                word.push(c);
                                i += 1;
                            }
                        }
                    }
                }
                b'\\' => match input.get(i + 1) {
                    Some(&c) => {
                        word.push(c);
                        i += 2;
                    }
                    None => {
                        valid = false;
                        i += 1;
                    }
                },
                c => {
                    word.push(c);
                    i += 1;
                }
            }
        }
        words.push(if valid { word.0 } else { Vec::new() });
    }
    words
}

/// One `$'...'` escape whose backslash is just before `*i`; advances `*i`.
fn ansi_c_escape(input: &[u8], i: &mut usize) -> Option<u8> {
    let c = *input.get(*i)?;
    *i += 1;
    let hex = |b: Option<&u8>| b.and_then(|b| (*b as char).to_digit(16));
    match c {
        b'n' => Some(b'\n'),
        b't' => Some(b'\t'),
        b'r' => Some(b'\r'),
        b'a' => Some(7),
        b'b' => Some(8),
        b'f' => Some(12),
        b'v' => Some(11),
        b'e' => Some(27),
        b'\\' | b'\'' | b'"' | b'?' => Some(c),
        b'x' => {
            let high = hex(input.get(*i))?;
            let low = hex(input.get(*i + 1))?;
            *i += 2;
            Some((high * 16 + low) as u8)
        }
        b'0'..=b'7' => {
            let mut value = u32::from(c - b'0');
            for _ in 0..2 {
                match input.get(*i) {
                    Some(d @ b'0'..=b'7') => {
                        value = value * 8 + u32::from(d - b'0');
                        *i += 1;
                    }
                    _ => break,
                }
            }
            u8::try_from(value).ok()
        }
        _ => None,
    }
}

/// [`keep_running_files`] for this process's `HOME` and `XDG_CONFIG_HOME`.
fn current_keep_running_files() -> std::io::Result<KeepRunningFiles> {
    let home = resolve_home_dir()?;
    let xdg_config_home = std::env::var_os("XDG_CONFIG_HOME");
    Ok(keep_running_files(&home, xdg_config_home.as_deref()))
}

fn paths_from_roots(runtime_dir: PathBuf, data_dir: PathBuf) -> Paths {
    Paths {
        socket: runtime_dir.join("daemon.sock"),
        lock: runtime_dir.join("daemon.lock"),
        store: data_dir.join("atrium.db"),
        snapshots_dir: data_dir.join("snapshots"),
        logs_dir: data_dir.join("logs"),
        app_identity: data_dir.join("app-identity.json"),
        runtime_dir,
        data_dir,
    }
}

fn resolve_home_dir() -> std::io::Result<PathBuf> {
    if let Some(h) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(h));
    }
    std::env::home_dir()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "cannot determine user home directory",
            )
        })
}

#[cfg(target_os = "macos")]
fn default_platform_paths() -> std::io::Result<Paths> {
    let home = resolve_home_dir()?;
    let root = home.join("Library/Application Support/Atrium");
    Ok(paths_from_roots(root.clone(), root))
}

#[cfg(target_os = "linux")]
fn default_platform_paths() -> std::io::Result<Paths> {
    use std::os::unix::fs::MetadataExt;

    let home = resolve_home_dir()?;
    let data_dir = env_abs_dir("XDG_DATA_HOME")
        .unwrap_or_else(|| home.join(".local/share"))
        .join("atrium");

    let uid = crate::current_euid();
    let runtime_dir = if let Some(xdg_runtime) = env_abs_dir("XDG_RUNTIME_DIR") {
        xdg_runtime.join("atrium")
    } else {
        let run_user = PathBuf::from(format!("/run/user/{uid}"));
        match std::fs::symlink_metadata(&run_user) {
            Ok(m) if m.is_dir() && !m.file_type().is_symlink() && m.uid() == uid => {
                run_user.join("atrium")
            }
            _ => data_dir.clone(),
        }
    };

    Ok(paths_from_roots(runtime_dir, data_dir))
}

#[cfg(target_os = "linux")]
fn env_abs_dir(var: &str) -> Option<PathBuf> {
    let raw = std::env::var_os(var).filter(|v| !v.is_empty())?;
    let p = PathBuf::from(raw);
    p.is_absolute().then_some(p)
}

/// `$XDG_CONFIG_HOME` when it is set to an absolute path, else
/// `<home>/.config` (the XDG base directory rule systemd follows).
#[cfg(any(target_os = "linux", test))]
fn linux_config_home(home: &Path, xdg_config_home: Option<&OsStr>) -> PathBuf {
    xdg_config_home
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| home.join(".config"))
}

fn open_private_log(log: &Path) -> std::io::Result<std::fs::File> {
    use std::io::ErrorKind;
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};

    if let Some(parent) = log.parent()
        && !parent.as_os_str().is_empty()
    {
        let is_logs_dir = default_paths().is_ok_and(|p| p.logs_dir == parent);
        if is_logs_dir {
            // The daemon's own logs folder: owner, mode and symlink checked.
            secure_dir(parent).map_err(|e| match e {
                LifecycleError::Io(io) => io,
                other => std::io::Error::new(ErrorKind::PermissionDenied, other.to_string()),
            })?;
        } else if !parent.exists() {
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(parent)?;
        }
    }

    let my_uid = crate::current_euid();

    for _ in 0..2 {
        match std::fs::OpenOptions::new()
            .append(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(log)
        {
            Ok(file) => {
                file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
                return Ok(file);
            }
            Err(e) if e.raw_os_error() == Some(libc::ELOOP) => {
                return Err(std::io::Error::new(
                    ErrorKind::PermissionDenied,
                    "log path is a symlink",
                ));
            }
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {
                let lmeta = std::fs::symlink_metadata(log)?;
                if lmeta.file_type().is_symlink() {
                    return Err(std::io::Error::new(
                        ErrorKind::PermissionDenied,
                        "log path is a symlink",
                    ));
                }
                if !lmeta.is_file() {
                    return Err(std::io::Error::new(
                        ErrorKind::InvalidInput,
                        "log path is not a regular file",
                    ));
                }
                let file = match std::fs::OpenOptions::new()
                    .append(true)
                    .custom_flags(libc::O_NOFOLLOW)
                    .open(log)
                {
                    Ok(f) => f,
                    Err(oe) if oe.kind() == ErrorKind::NotFound => continue,
                    Err(oe) if oe.raw_os_error() == Some(libc::ELOOP) => {
                        return Err(std::io::Error::new(
                            ErrorKind::PermissionDenied,
                            "log path is a symlink",
                        ));
                    }
                    Err(oe) => return Err(oe),
                };
                let meta = file.metadata()?;
                if !meta.is_file() {
                    return Err(std::io::Error::new(
                        ErrorKind::InvalidInput,
                        "log path is not a regular file",
                    ));
                }
                if meta.uid() != my_uid {
                    return Err(std::io::Error::new(
                        ErrorKind::PermissionDenied,
                        format!("log file owned by uid {}, expected {my_uid}", meta.uid()),
                    ));
                }
                let mode = meta.mode() & 0o7777;
                if mode != 0o600 {
                    return Err(std::io::Error::new(
                        ErrorKind::PermissionDenied,
                        format!("log file permissions {mode:04o}, expected 0600"),
                    ));
                }
                return Ok(file);
            }
            Err(e) => return Err(e),
        }
    }

    Err(std::io::Error::other("concurrent modification of log path"))
}

#[cfg(any(target_os = "macos", test))]
const LAUNCHD_LABEL: &str = "dev.atrium.daemon";
#[cfg(any(target_os = "macos", test))]
const LAUNCHD_PLIST_FILE: &str = "dev.atrium.daemon.plist";
#[cfg(any(target_os = "linux", test))]
const SYSTEMD_UNIT_FILE: &str = "atriumd.service";

fn validate_executable_str(executable: &Path) -> std::io::Result<&str> {
    if executable.as_os_str().is_empty() || !executable.is_absolute() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "service executable path must be absolute",
        ));
    }
    let s = executable.to_str().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "service executable path is not valid UTF-8",
        )
    })?;
    if s.contains('\0') || s.contains('\n') || s.contains('\r') {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "service executable path contains control characters",
        ));
    }
    Ok(s)
}

#[cfg(any(target_os = "macos", test))]
fn xml_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

#[cfg(any(target_os = "macos", test))]
fn render_launchd_plist(executable: &Path) -> std::io::Result<String> {
    let exe_str = validate_executable_str(executable)?;
    let escaped = xml_escape(exe_str);
    Ok(format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n\
         <dict>\n\
             <key>Label</key>\n\
             <string>{LAUNCHD_LABEL}</string>\n\
             <key>ProgramArguments</key>\n\
             <array>\n\
                 <string>{escaped}</string>\n\
             </array>\n\
             <key>RunAtLoad</key>\n\
             <true/>\n\
             <key>KeepAlive</key>\n\
             <dict>\n\
                 <key>SuccessfulExit</key>\n\
                 <false/>\n\
             </dict>\n\
         </dict>\n\
         </plist>\n"
    ))
}

#[cfg(any(target_os = "linux", test))]
fn systemd_quote(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 2);
    out.push('"');
    for ch in input.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '$' => out.push_str("$$"),
            '%' => out.push_str("%%"),
            _ => out.push(ch),
        }
    }
    out.push('"');
    out
}

#[cfg(any(target_os = "linux", test))]
fn render_systemd_unit(executable: &Path) -> std::io::Result<String> {
    let exe_str = validate_executable_str(executable)?;
    let quoted = systemd_quote(exe_str);
    Ok(format!(
        "[Unit]\n\
         Description=Atrium background daemon\n\
         \n\
         [Service]\n\
         Type=simple\n\
         ExecStart={quoted}\n\
         Restart=on-failure\n\
         \n\
         [Install]\n\
         WantedBy=default.target\n"
    ))
}

fn write_atomic_no_symlink(dest: &Path, contents: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(0);

    if let Ok(meta) = std::fs::symlink_metadata(dest)
        && meta.file_type().is_symlink()
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            format!("refusing to overwrite symlink {}", dest.display()),
        ));
    }

    let parent = dest.parent().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "destination has no parent",
        )
    })?;
    std::fs::create_dir_all(parent)?;

    let file_name = dest
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("service");
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = parent.join(format!(".{file_name}.tmp.{}.{seq}", std::process::id()));

    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&tmp)?;
    let write_res = (|| -> std::io::Result<()> {
        f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        f.write_all(contents)?;
        f.sync_data()?;
        Ok(())
    })();
    drop(f);
    if let Err(err) = write_res {
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
    }
    if let Err(err) = std::fs::rename(&tmp, dest) {
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(())
}

fn remove_if_exists(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// The launchd agent under `home`.
#[cfg(any(target_os = "macos", test))]
fn launchd_files(home: &Path) -> KeepRunningFiles {
    KeepRunningFiles {
        service: home.join("Library/LaunchAgents").join(LAUNCHD_PLIST_FILE),
        enable_link: None,
        drop_in_dir: None,
    }
}

/// The systemd user unit, its `default.target.wants` link and its drop-in
/// folder under `config_home`.
#[cfg(any(target_os = "linux", test))]
fn systemd_files(config_home: &Path) -> KeepRunningFiles {
    let user_dir = config_home.join("systemd/user");
    KeepRunningFiles {
        service: user_dir.join(SYSTEMD_UNIT_FILE),
        enable_link: Some(
            user_dir
                .join("default.target.wants")
                .join(SYSTEMD_UNIT_FILE),
        ),
        drop_in_dir: Some(user_dir.join(format!("{SYSTEMD_UNIT_FILE}.d"))),
    }
}

#[cfg(any(target_os = "macos", test))]
fn install_launchd_agent(files: &KeepRunningFiles, executable: &Path) -> std::io::Result<()> {
    let plist = render_launchd_plist(executable)?;
    write_atomic_no_symlink(&files.service, plist.as_bytes())
}

#[cfg(any(target_os = "linux", test))]
fn install_systemd_unit(files: &KeepRunningFiles, executable: &Path) -> std::io::Result<()> {
    let unit = render_systemd_unit(executable)?;
    write_atomic_no_symlink(&files.service, unit.as_bytes())?;

    if let Some(link_path) = &files.enable_link {
        if let Some(wants_dir) = link_path.parent() {
            std::fs::create_dir_all(wants_dir)?;
        }
        remove_if_exists(link_path)?;
        std::os::unix::fs::symlink(&files.service, link_path)?;
    }
    Ok(())
}

/// Removes the enabling link first, then the service file.
fn remove_keep_running_files(files: &KeepRunningFiles) -> std::io::Result<()> {
    if let Some(link_path) = &files.enable_link {
        remove_if_exists(link_path)?;
    }
    remove_if_exists(&files.service)
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    /// The one test that runs the real `systemctl` (skipped when there is no
    /// trusted one or the host has no user manager to ask).
    #[cfg(target_os = "linux")]
    #[test]
    fn the_real_systemctl_lists_absolute_unit_paths() {
        match run_systemctl_unit_paths() {
            Ok(output) => {
                let parsed = parse_unit_paths(&output);
                assert!(
                    !parsed.paths.is_empty(),
                    "{}",
                    String::from_utf8_lossy(&output)
                );
                assert!(parsed.paths.iter().all(|p| p.is_absolute()));
            }
            Err(e) => eprintln!("skipped: systemctl can't be asked here: {e}"),
        }
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("atrium-unit-paths-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    /// How long a test waits for what a busy machine may take long to do.
    /// The scripts' `sleep 300` outlasts it, so a process that is gone by
    /// then was killed, and a call that has returned didn't wait for it.
    const PATIENCE: std::time::Duration = std::time::Duration::from_secs(60);

    /// `run`, again while a script just written is "text file busy" (another
    /// test thread forked holding its write fd).
    fn retry_busy(mut run: impl FnMut() -> std::io::Result<Vec<u8>>) -> std::io::Result<Vec<u8>> {
        let started = std::time::Instant::now();
        loop {
            match run() {
                Err(e)
                    if e.kind() == std::io::ErrorKind::ExecutableFileBusy
                        && started.elapsed() < PATIENCE =>
                {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                other => return other,
            }
        }
    }

    fn run_retry(program: &Path, timeout: std::time::Duration) -> std::io::Result<Vec<u8>> {
        retry_busy(|| run_unit_paths_command(program.as_os_str(), &[], timeout))
    }

    /// Waits until no process runs as `pid` (a zombie doesn't count: a killed
    /// descendant may wait for its new parent to reap it).
    fn gone(pid: u32) -> bool {
        let started = std::time::Instant::now();
        while started.elapsed() < PATIENCE {
            if matches!(crate::supervise::identify(pid), Ok(None)) {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        false
    }

    /// The pid a script wrote to `file`, if it got to write the whole line.
    fn written_pid(file: &Path) -> Option<u32> {
        let line = std::fs::read_to_string(file).ok()?;
        line.strip_suffix('\n')?.parse().ok()
    }

    /// Runs `program`, which never lets the call end by itself, with a short
    /// timeout: the call must time out, without waiting for the program.
    /// Returns the pid the program wrote to `pid_file`. On a busy machine it
    /// may be killed before it gets that far, which shows nothing about what
    /// it leaves behind, so it then gets twice the time.
    fn times_out(program: &Path, pid_file: &Path, mut timeout: std::time::Duration) -> u32 {
        while timeout < PATIENCE {
            let _ = std::fs::remove_file(pid_file);
            let started = std::time::Instant::now();
            let error = run_retry(program, timeout).expect_err("a timeout");
            let took = started.elapsed();
            assert_eq!(error.kind(), std::io::ErrorKind::TimedOut, "{error}");
            assert!(took < timeout + PATIENCE, "{took:?} for {timeout:?}");
            if let Some(pid) = written_pid(pid_file) {
                return pid;
            }
            timeout *= 2;
        }
        panic!("{} never wrote its pid", program.display());
    }

    /// A command that outlasts the timeout is killed and reported as timed
    /// out, within the bound.
    #[test]
    fn a_unit_paths_command_that_outlasts_the_timeout_is_killed() {
        let dir = temp_dir("slow");
        let pid_file = dir.join("pid");
        let slow = script(
            &dir,
            "slow.sh",
            &format!("echo $$ > '{}'\nexec sleep 300", pid_file.display()),
        );
        let pid = times_out(&slow, &pid_file, std::time::Duration::from_millis(300));
        assert!(gone(pid), "the child {pid} is still running");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Round 3, finding 3: the parent exits at once while a descendant holds
    /// stdout open. The call returns within the bound, and the descendant is
    /// gone.
    #[test]
    fn a_descendant_holding_stdout_does_not_hold_the_query_up() {
        let dir = temp_dir("descendant");
        let pid_file = dir.join("pid");
        // The descendant reads the end of `gate` once the parent, its only
        // writer, has exited, and writes its pid after that. So a pid in the
        // file says that the parent was gone while stdout was still held.
        let parent = script(
            &dir,
            "parent.sh",
            &format!(
                "cd '{}' || exit 9\nrm -f gate\nmkfifo gate || exit 9\n\
                 sh -c 'read x < gate; echo $$ > pid; exec sleep 300' &\n\
                 exec 3> gate\nexit 0",
                dir.display()
            ),
        );
        let pid = times_out(&parent, &pid_file, std::time::Duration::from_millis(400));
        assert!(gone(pid), "the descendant {pid} is still running");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The normal path: the command prints, closes stdout and exits in time,
    /// leaving a descendant that holds no pipe. The group is still killed
    /// before the leader is reaped, so the descendant goes too.
    #[test]
    fn a_lingering_descendant_is_killed_on_the_normal_path() {
        let dir = temp_dir("linger");
        let pid_file = dir.join("pid");
        let parent = script(
            &dir,
            "parent.sh",
            &format!(
                "sleep 300 >/dev/null 2>&1 &\necho $! > '{}'\necho /a",
                pid_file.display()
            ),
        );
        let out = run_retry(&parent, PATIENCE).unwrap();
        assert_eq!(out, b"/a\n");
        let pid = written_pid(&pid_file).expect("written before the output");
        assert!(gone(pid), "the descendant {pid} is still running");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A command that prints and exits returns its output; one that exits
    /// non-zero or prints too much is an error.
    #[test]
    fn a_unit_paths_command_returns_its_output_or_an_error() {
        use std::io::ErrorKind;
        let dir = temp_dir("output");
        let ok = script(&dir, "ok.sh", "echo /a /b");
        assert_eq!(run_retry(&ok, PATIENCE).unwrap(), b"/a /b\n");
        let bad = script(&dir, "bad.sh", "echo /a\nexit 3");
        let error = run_retry(&bad, PATIENCE).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::NotConnected, "{error}");
        // Over the limit, and then neither more output nor an end: the call
        // stops at the limit, or it would time out.
        let big = script(
            &dir,
            "big.sh",
            &format!(
                "head -c {} /dev/zero\nexec sleep 300",
                2 * UNIT_PATHS_MAX_OUTPUT
            ),
        );
        let error = run_retry(&big, PATIENCE).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Other, "{error}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// M1-64 round 4, finding 1: the manager endpoint is chosen, not
    /// inherited. With a manager runtime folder, the (fake) `systemctl` runs
    /// with a cleared environment and exactly the chosen endpoint; without
    /// one there is no manager (`NotConnected`); with one, every failure is
    /// a failed discovery, never `NotConnected` or `NotFound`.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_manager_endpoint_is_chosen_and_failures_with_a_manager_are_failures() {
        use std::io::ErrorKind;
        // SAFETY: `geteuid` has no preconditions and cannot fail.
        let uid = unsafe { libc::geteuid() };
        let timeout = PATIENCE;
        let root = temp_dir("endpoint");
        // No runtime folder: no manager, whatever is passed.
        let absent = query_user_manager(&root, uid, None, timeout).unwrap_err();
        assert_eq!(absent.kind(), ErrorKind::NotConnected);
        assert!(!user_manager_present(&root, uid));
        // A file named `systemd` is not a manager's folder either.
        std::fs::create_dir_all(root.join(uid.to_string())).unwrap();
        std::fs::write(root.join(uid.to_string()).join("systemd"), "").unwrap();
        assert!(!user_manager_present(&root, uid));
        std::fs::remove_file(root.join(uid.to_string()).join("systemd")).unwrap();
        std::fs::create_dir_all(root.join(uid.to_string()).join("systemd")).unwrap();
        assert!(user_manager_present(&root, uid));
        // Present, no trusted systemctl: a failure.
        let none = query_user_manager(&root, uid, None, timeout).unwrap_err();
        assert!(!matches!(
            none.kind(),
            ErrorKind::NotFound | ErrorKind::NotConnected
        ));
        // Present: the environment is the chosen one alone.
        let fake = script(
            &root,
            "systemctl",
            "echo \"[$XDG_RUNTIME_DIR][$DBUS_SESSION_BUS_ADDRESS][$LANG][$HOME][$USER]\"",
        );
        let output = retry_busy(|| query_user_manager(&root, uid, Some(&fake), timeout)).unwrap();
        let runtime = root.join(uid.to_string());
        assert_eq!(
            String::from_utf8_lossy(&output).trim(),
            format!("[{0}][unix:path={0}/bus][C][][]", runtime.display())
        );
        // Present, the command fails: a failure, not "no manager".
        let bad = script(&root, "bad", "exit 1");
        let failed =
            retry_busy(|| query_user_manager(&root, uid, Some(&bad), timeout)).unwrap_err();
        assert!(!matches!(
            failed.kind(),
            ErrorKind::NotFound | ErrorKind::NotConnected | ErrorKind::ExecutableFileBusy
        ));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Round 3, finding 2: only a root-owned, not group or world writable
    /// regular file is run. A file of the test's user is refused (skipped as
    /// root, who owns it).
    #[test]
    fn only_a_root_owned_executable_is_trusted() {
        use std::os::unix::fs::MetadataExt;
        let dir = temp_dir("trust");
        let mine = script(&dir, "systemctl", "echo /a");
        if std::fs::metadata(&mine).unwrap().uid() != 0 {
            assert_eq!(trusted_executable(&[&mine]), None);
        }
        assert_eq!(
            trusted_executable(&[Path::new("/nonexistent/systemctl")]),
            None
        );
        assert_eq!(trusted_executable(&[&dir]), None, "a folder");
        let sh = Path::new("/bin/sh");
        if trusted_executable(&[sh]).is_some() {
            assert_eq!(
                trusted_executable(&[Path::new("/nonexistent/x"), sh]),
                Some(sh.to_path_buf())
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Round 3, finding 2: a `systemctl` earlier in `PATH` is never run; the
    /// query uses the absolute, trusted candidates only. Run in a subprocess
    /// (this test binary again, with `PATH` given through `Command::env`), so
    /// no test changes this process's environment.
    #[test]
    fn a_systemctl_earlier_in_path_is_never_run() {
        const DIR: &str = "ATRIUM_PATH_TEST_DIR";
        if let Some(dir) = std::env::var_os(DIR) {
            // The subprocess: both queries, then the marker check.
            let none = query_user_manager(
                Path::new("/nonexistent"),
                0,
                None,
                std::time::Duration::from_secs(1),
            );
            assert!(none.is_err());
            if let Ok(output) = run_systemctl_unit_paths() {
                assert!(!String::from_utf8_lossy(&output).contains("/evil"));
            }
            assert!(!Path::new(&dir).join("ran").exists(), "the PATH one ran");
            return;
        }
        let dir = temp_dir("path");
        let marker = dir.join("ran");
        script(
            &dir,
            "systemctl",
            &format!("touch '{}'\necho /evil", marker.display()),
        );
        let mut paths = vec![dir.clone()];
        paths.extend(std::env::split_paths(
            &std::env::var_os("PATH").unwrap_or_default(),
        ));
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "lifecycle::unit_tests::a_systemctl_earlier_in_path_is_never_run",
                "--test-threads=1",
            ])
            .env(DIR, &dir)
            .env("PATH", std::env::join_paths(paths).unwrap())
            .status()
            .unwrap();
        assert!(status.success(), "the subprocess failed");
        assert!(!marker.exists(), "the systemctl in PATH was run");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An empty answer (no manager) is an error, so the daemon logs it.
    #[test]
    fn an_empty_manager_answer_is_an_error() {
        use std::os::unix::fs::MetadataExt;
        let dir = temp_dir("empty");
        let quiet = script(&dir, "quiet.sh", "echo");
        let out = run_retry(&quiet, PATIENCE).unwrap();
        assert!(out.iter().all(u8::is_ascii_whitespace));
        // The same answer from a manager that is there.
        let uid = std::fs::metadata(&dir).unwrap().uid();
        std::fs::create_dir_all(dir.join(uid.to_string()).join("systemd")).unwrap();
        assert!(user_manager_present(&dir, uid));
        let error = retry_busy(|| query_user_manager(&dir, uid, Some(&quiet), PATIENCE))
            .expect_err("nothing was reported");
        assert_eq!(error.kind(), std::io::ErrorKind::Other, "{error}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn paths(output: &str) -> ParsedUnitPaths {
        parse_unit_paths(output.as_bytes())
    }

    fn p(path: &str) -> PathBuf {
        PathBuf::from(path)
    }

    /// systemd prints string arrays with `shell_maybe_quote`: words with a
    /// space, quote, backslash, `$` or glob character are double-quoted with
    /// backslashes before `"`, `\`, `` ` `` and `$`.
    #[test]
    fn unit_paths_output_is_decoded_as_systemd_quotes_it() {
        assert_eq!(
            paths("/a/b /etc/systemd/user\n").paths,
            [p("/a/b"), p("/etc/systemd/user")]
        );
        // Quoted: a space, a quote, a backslash, a dollar.
        let got =
            paths(r#"/etc/systemd/user "/home/my user/units" "/q/a\"b" "/q/a\\b" "/q/c\$d" /last"#);
        assert_eq!(
            got.paths,
            [
                p("/etc/systemd/user"),
                p("/home/my user/units"),
                p("/q/a\"b"),
                p("/q/a\\b"),
                p("/q/c$d"),
                p("/last"),
            ]
        );
        assert_eq!(got.skipped, 0);
        // The review's examples: a repeated space and a space before a slash.
        assert_eq!(paths(r#""/custom/a  b""#).paths, [p("/custom/a  b")]);
        assert_eq!(paths(r#""/custom/a /b""#).paths, [p("/custom/a /b")]);
        // Single quotes, `$'...'` escapes and a backslash outside quotes.
        assert_eq!(paths("'/s/a b'").paths, [p("/s/a b")]);
        assert_eq!(paths(r"$'/s/a\x20b\n'").paths, [p("/s/a b\n")]);
        assert_eq!(paths(r"/s/a\ b").paths, [p("/s/a b")]);
        // Control characters inside double quotes are C escapes.
        assert_eq!(
            paths(r#""/c/a\tb" "/c/a\nb" "/c/a\101b" "/c/a\x41b" "/c/a\102b" "/c/\a\b\f\r\v""#)
                .paths,
            [
                p("/c/a\tb"),
                p("/c/a\nb"),
                p("/c/aAb"),
                p("/c/aBb"),
                p("/c/\x07\x08\x0c\r\x0b"),
            ]
        );
        // An escape that isn't known keeps both readings.
        assert_eq!(paths(r#""/c/a\qb""#).paths, [p("/c/a\\qb"), p("/c/aqb")]);
        // Adjacent pieces make one word.
        assert_eq!(paths(r#"/x/"a b"/y"#).paths, [p("/x/a b/y")]);
    }

    #[test]
    fn unit_paths_output_skips_what_is_not_a_path() {
        // Relative, empty quotes, too long, NUL, unterminated quote.
        let long = format!("/{}", "a".repeat(5000));
        let text = format!("relative/x \"\" {long} \"/with\0nul\" \"/open");
        let got = parse_unit_paths(text.as_bytes());
        assert!(got.paths.is_empty(), "{got:?}");
        assert_eq!(got.skipped, 5);
        let got = paths("/ok \"/open");
        assert_eq!((got.paths, got.skipped), (vec![p("/ok")], 1));
    }

    #[test]
    fn every_unit_path_is_kept_however_many() {
        let many: String = (0..1500).map(|k| format!("/p{k} ")).collect();
        let got = paths(&many);
        assert_eq!(got.paths.len(), 1500);
        // Repeats are one.
        let repeated: String = (0..500).map(|_| "/same ".to_owned()).collect();
        assert_eq!(paths(&repeated).paths, [p("/same")]);
    }

    #[test]
    fn launchd_plist_and_systemd_unit_preserve_unrelated_files() {
        let tmp = std::env::temp_dir().join(format!(
            "atrium-lifecycle-unit-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&tmp).unwrap();

        let fake_home = tmp.join("home");
        let existing_plist = fake_home.join("Library/LaunchAgents/com.example.other.plist");
        std::fs::create_dir_all(existing_plist.parent().unwrap()).unwrap();
        std::fs::write(&existing_plist, "keep me").unwrap();

        let exe = Path::new("/Applications/Atrium & Co.app/Contents/MacOS/atriumd");
        install_launchd_agent(&launchd_files(&fake_home), exe).unwrap();
        let plist_path = fake_home
            .join("Library/LaunchAgents")
            .join(LAUNCHD_PLIST_FILE);
        let text = std::fs::read_to_string(&plist_path).unwrap();
        assert!(text.contains("<string>dev.atrium.daemon</string>"));
        assert!(text.contains("/Applications/Atrium &amp; Co.app/Contents/MacOS/atriumd"));
        assert_eq!(std::fs::read_to_string(&existing_plist).unwrap(), "keep me");

        remove_keep_running_files(&launchd_files(&fake_home)).unwrap();
        assert!(!plist_path.exists());
        remove_keep_running_files(&launchd_files(&fake_home)).unwrap();
        assert_eq!(std::fs::read_to_string(&existing_plist).unwrap(), "keep me");

        let fake_cfg = tmp.join("config");
        let other_unit = fake_cfg.join("systemd/user/other.service");
        let other_want = fake_cfg.join("systemd/user/default.target.wants/other.service");
        std::fs::create_dir_all(other_want.parent().unwrap()).unwrap();
        std::fs::write(&other_unit, "[Unit]\nDescription=Other\n").unwrap();
        std::os::unix::fs::symlink(&other_unit, &other_want).unwrap();

        install_systemd_unit(
            &systemd_files(&fake_cfg),
            Path::new("/opt/atrium bin/atriumd"),
        )
        .unwrap();
        let unit_path = fake_cfg.join("systemd/user").join(SYSTEMD_UNIT_FILE);
        let want_path = fake_cfg
            .join("systemd/user/default.target.wants")
            .join(SYSTEMD_UNIT_FILE);
        let unit_text = std::fs::read_to_string(&unit_path).unwrap();
        assert!(unit_text.contains("ExecStart=\"/opt/atrium bin/atriumd\""));
        assert!(
            want_path
                .symlink_metadata()
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(std::fs::read_link(&want_path).unwrap(), unit_path);
        assert!(other_unit.exists());
        assert!(
            other_want
                .symlink_metadata()
                .unwrap()
                .file_type()
                .is_symlink()
        );

        // The user's own drop-in stays: removing keep-running removes only
        // the files Atrium wrote.
        let override_conf = fake_cfg.join("systemd/user/atriumd.service.d/override.conf");
        std::fs::create_dir_all(override_conf.parent().unwrap()).unwrap();
        std::fs::write(&override_conf, "[Service]\nNice=5\n").unwrap();

        remove_keep_running_files(&systemd_files(&fake_cfg)).unwrap();
        assert!(unit_path.symlink_metadata().is_err());
        assert!(want_path.symlink_metadata().is_err());
        assert!(override_conf.exists());
        remove_keep_running_files(&systemd_files(&fake_cfg)).unwrap();
        assert!(other_unit.exists());
        assert!(
            other_want
                .symlink_metadata()
                .unwrap()
                .file_type()
                .is_symlink()
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// The service files' names (contract §10; gate review N4): what the
    /// daemon protects is what "keep agents running" installs.
    #[test]
    fn service_file_paths_are_the_launchd_agent_and_the_systemd_unit() {
        let home = Path::new("/h/u");
        assert_eq!(
            launchd_files(home).paths(),
            vec![PathBuf::from(
                "/h/u/Library/LaunchAgents/dev.atrium.daemon.plist"
            )]
        );
        assert_eq!(
            systemd_files(Path::new("/c")).paths(),
            vec![
                PathBuf::from("/c/systemd/user/atriumd.service"),
                PathBuf::from("/c/systemd/user/default.target.wants/atriumd.service"),
                PathBuf::from("/c/systemd/user/atriumd.service.d"),
            ]
        );
        // The drop-in folder is the unit's own (systemd's `<unit>.d`), beside
        // the unit; launchd has none.
        assert_eq!(
            systemd_files(Path::new("/c")).drop_in_dir,
            Some(PathBuf::from("/c/systemd/user/atriumd.service.d"))
        );
        assert_eq!(launchd_files(home).drop_in_dir, None);
        // `$XDG_CONFIG_HOME` counts only when absolute.
        assert_eq!(
            linux_config_home(home, Some(OsStr::new("/x/cfg"))),
            PathBuf::from("/x/cfg")
        );
        for unusable in [None, Some(""), Some("relative/cfg")] {
            assert_eq!(
                linux_config_home(home, unusable.map(OsStr::new)),
                PathBuf::from("/h/u/.config"),
                "{unusable:?}"
            );
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn keep_running_files_on_macos_is_the_launch_agent_whatever_xdg_says() {
        let home = Path::new("/h/u");
        let want = KeepRunningFiles {
            service: PathBuf::from("/h/u/Library/LaunchAgents/dev.atrium.daemon.plist"),
            enable_link: None,
            drop_in_dir: None,
        };
        assert_eq!(keep_running_files(home, None), want);
        assert_eq!(keep_running_files(home, Some(OsStr::new("/x/cfg"))), want);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn keep_running_files_on_linux_follows_xdg_config_home() {
        let home = Path::new("/h/u");
        assert_eq!(
            keep_running_files(home, None),
            KeepRunningFiles {
                service: PathBuf::from("/h/u/.config/systemd/user/atriumd.service"),
                enable_link: Some(PathBuf::from(
                    "/h/u/.config/systemd/user/default.target.wants/atriumd.service"
                )),
                drop_in_dir: Some(PathBuf::from("/h/u/.config/systemd/user/atriumd.service.d")),
            }
        );
        assert_eq!(
            keep_running_files(home, Some(OsStr::new("/x/cfg"))),
            KeepRunningFiles {
                service: PathBuf::from("/x/cfg/systemd/user/atriumd.service"),
                enable_link: Some(PathBuf::from(
                    "/x/cfg/systemd/user/default.target.wants/atriumd.service"
                )),
                drop_in_dir: Some(PathBuf::from("/x/cfg/systemd/user/atriumd.service.d")),
            }
        );
    }
}
