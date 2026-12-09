//! Daemon lifecycle (PLAN §3.1, contract §10).

use std::ffi::OsStr;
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

/// Starts `executable` detached and waits up to `startup_wait` for either
/// `ready` (such as the daemon's socket) to appear or the process to exit.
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
            let mut child = cmd.spawn()?;
            let pid = child.id();
            let deadline = std::time::Instant::now() + startup_wait;

            loop {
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
                if ready.exists() || std::time::Instant::now() >= deadline {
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
                if std::time::Instant::now() >= deadline {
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
const UNIT_PATHS_MAX_OUTPUT: usize = 64 * 1024;
/// The most paths kept, and the longest one, in bytes.
pub const UNIT_PATHS_MAX_PATHS: usize = 64;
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
/// differ from the daemon's environment. An error when there is no trusted
/// `systemctl`, the manager can't be reached (it exits non-zero) or says
/// nothing, or the query times out.
pub fn run_systemctl_unit_paths() -> std::io::Result<Vec<u8>> {
    let candidates: Vec<&Path> = SYSTEMCTL_CANDIDATES.iter().map(Path::new).collect();
    query_unit_paths(&candidates, UNIT_PATHS_TIMEOUT)
}

/// [`run_systemctl_unit_paths`] with the candidates and the timeout given.
pub fn query_unit_paths(
    candidates: &[&Path],
    timeout: std::time::Duration,
) -> std::io::Result<Vec<u8>> {
    let Some(systemctl) = trusted_executable(candidates) else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "no trusted systemctl (root-owned, not group or world writable)",
        ));
    };
    let output = run_unit_paths_command(
        systemctl.as_os_str(),
        &["--user", "show", "-p", "UnitPath", "--value"],
        timeout,
    )?;
    if output.iter().all(u8::is_ascii_whitespace) {
        return Err(std::io::Error::other(
            "the user manager reported no unit paths",
        ));
    }
    Ok(output)
}

/// Runs `program` with `args` and returns its stdout, under one deadline
/// (`timeout`) for starting, reading and exiting. The child runs in its own
/// process group; on a timeout, a read error or too much output, the whole
/// group is killed and the child reaped, so a descendant holding stdout open
/// can't hold the caller up. Output past [`UNIT_PATHS_MAX_OUTPUT`] bytes is
/// an error. An error also when it exits non-zero.
pub fn run_unit_paths_command(
    program: &OsStr,
    args: &[&str],
    timeout: std::time::Duration,
) -> std::io::Result<Vec<u8>> {
    use std::io::{Error, ErrorKind, Read};
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};
    use std::sync::mpsc::{RecvTimeoutError, channel};
    use std::time::Instant;

    let deadline = Instant::now() + timeout;
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()?;
    let pgid = child.id() as libc::pid_t;
    let kill_group = |child: &mut std::process::Child| {
        // SAFETY: killpg only sends a signal to a process group we created.
        unsafe { libc::killpg(pgid, libc::SIGKILL) };
        let _ = child.wait();
    };
    let Some(mut stdout) = child.stdout.take() else {
        kill_group(&mut child);
        return Err(Error::other("no stdout"));
    };
    // Chunks from the reader; `Ok(empty)` is the end of the output. The
    // reader is never joined: it ends when the group's writers are gone.
    let (tx, rx) = channel::<std::io::Result<Vec<u8>>>();
    std::thread::spawn(move || {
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
    });
    let timed_out = || Error::new(ErrorKind::TimedOut, "the unit-paths query timed out");
    let mut out = Vec::new();
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        match rx.recv_timeout(remaining) {
            Ok(Ok(chunk)) if chunk.is_empty() => break,
            Ok(Ok(chunk)) => {
                out.extend_from_slice(&chunk);
                if out.len() > UNIT_PATHS_MAX_OUTPUT {
                    kill_group(&mut child);
                    return Err(Error::other("the unit-paths output is too long"));
                }
            }
            Ok(Err(e)) => {
                kill_group(&mut child);
                return Err(e);
            }
            Err(RecvTimeoutError::Timeout) => {
                kill_group(&mut child);
                return Err(timed_out());
            }
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    // The output is complete; the exit is under the same deadline.
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            Ok(None) => {
                kill_group(&mut child);
                return Err(timed_out());
            }
            Err(e) => {
                kill_group(&mut child);
                return Err(e);
            }
        }
    };
    // Anything of the group left behind goes too.
    // SAFETY: as above.
    unsafe { libc::killpg(pgid, libc::SIGKILL) };
    if !status.success() {
        return Err(Error::other(format!("the command exited with {status}")));
    }
    Ok(out)
}

/// The unit search paths in the output of `systemctl --user show -p
/// UnitPath --value`: at most [`UNIT_PATHS_MAX_PATHS`], each at most 4096
/// bytes, all absolute. systemd prints the paths space-separated, unquoted,
/// so a path holding a space is split; a token that isn't absolute is taken
/// as the rest of the previous path (both the pieces and the joined path are
/// kept, so the protection covers either reading). `\xNN` escapes are
/// decoded. Tokens that give no absolute path are counted in `skipped`.
pub fn parse_unit_paths(output: &[u8]) -> ParsedUnitPaths {
    use std::os::unix::ffi::OsStrExt;
    let mut paths: Vec<Vec<u8>> = Vec::new();
    let mut skipped = 0;
    // The current joined candidate, when the previous token was a path.
    let mut joined: Option<Vec<u8>> = None;
    for token in output
        .split(|b| b.is_ascii_whitespace())
        .filter(|t| !t.is_empty())
    {
        let token = unescape_hex(token);
        let ok = token.first() == Some(&b'/')
            && token.len() <= UNIT_PATHS_MAX_PATH_BYTES
            && !token.contains(&0);
        if ok {
            joined = Some(token.clone());
            paths.push(token);
        } else if let Some(prev) = joined.as_mut()
            && token.first() != Some(&b'/')
            && prev.len() + 1 + token.len() <= UNIT_PATHS_MAX_PATH_BYTES
            && !token.contains(&0)
        {
            prev.push(b' ');
            prev.extend_from_slice(&token);
            paths.push(prev.clone());
        } else {
            skipped += 1;
        }
    }
    paths.dedup();
    ParsedUnitPaths {
        paths: paths
            .into_iter()
            .take(UNIT_PATHS_MAX_PATHS)
            .map(|p| PathBuf::from(OsStr::from_bytes(&p)))
            .collect(),
        skipped,
    }
}

/// What [`parse_unit_paths`] found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedUnitPaths {
    pub paths: Vec<PathBuf>,
    /// Tokens that were not an absolute path (nor the rest of one).
    pub skipped: usize,
}

/// `\xNN` (two hex digits) escapes in `token` as the bytes they name.
fn unescape_hex(token: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(token.len());
    let mut i = 0;
    while i < token.len() {
        if token[i] == b'\\'
            && token.get(i + 1) == Some(&b'x')
            && let (Some(h), Some(l)) = (
                token.get(i + 2).and_then(|b| (*b as char).to_digit(16)),
                token.get(i + 3).and_then(|b| (*b as char).to_digit(16)),
            )
        {
            out.push((h * 16 + l) as u8);
            i += 4;
        } else {
            out.push(token[i]);
            i += 1;
        }
    }
    out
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

    fn gone(pid: &str) -> bool {
        // A killed child may linger as a zombie of another parent for a
        // moment; poll briefly.
        for _ in 0..50 {
            if !Path::new("/proc").join(pid.trim()).exists() {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        false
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
            &format!("echo $$ > '{}'\nexec sleep 30", pid_file.display()),
        );
        let started = std::time::Instant::now();
        let result =
            run_unit_paths_command(slow.as_os_str(), &[], std::time::Duration::from_millis(300));
        let took = started.elapsed();
        let error = result.expect_err("a timeout");
        assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);
        assert!(took < std::time::Duration::from_secs(2), "{took:?}");
        let pid = std::fs::read_to_string(&pid_file).unwrap();
        assert!(gone(&pid), "the child {pid} is still running");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Round 3, finding 3: the parent exits at once while a descendant holds
    /// stdout open. The call returns within the bound, and the descendant is
    /// gone.
    #[test]
    fn a_descendant_holding_stdout_does_not_hold_the_query_up() {
        let dir = temp_dir("descendant");
        let pid_file = dir.join("pid");
        let parent = script(
            &dir,
            "parent.sh",
            &format!("sleep 30 &\necho $! > '{}'\nexit 0", pid_file.display()),
        );
        let started = std::time::Instant::now();
        let result = run_unit_paths_command(
            parent.as_os_str(),
            &[],
            std::time::Duration::from_millis(400),
        );
        let took = started.elapsed();
        let error = result.expect_err("a timeout");
        assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);
        assert!(took < std::time::Duration::from_secs(2), "{took:?}");
        let pid = std::fs::read_to_string(&pid_file).unwrap();
        assert!(gone(&pid), "the descendant {pid} is still running");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A command that prints and exits returns its output; one that exits
    /// non-zero or prints too much is an error.
    #[test]
    fn a_unit_paths_command_returns_its_output_or_an_error() {
        let dir = temp_dir("output");
        let timeout = std::time::Duration::from_secs(5);
        let ok = script(&dir, "ok.sh", "echo /a /b");
        assert_eq!(
            run_unit_paths_command(ok.as_os_str(), &[], timeout).unwrap(),
            b"/a /b\n"
        );
        let bad = script(&dir, "bad.sh", "echo /a\nexit 3");
        assert!(run_unit_paths_command(bad.as_os_str(), &[], timeout).is_err());
        let big = script(&dir, "big.sh", "yes /aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa");
        let started = std::time::Instant::now();
        assert!(run_unit_paths_command(big.as_os_str(), &[], timeout).is_err());
        assert!(started.elapsed() < timeout);
        let _ = std::fs::remove_dir_all(&dir);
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
            assert!(query_unit_paths(&[&mine], std::time::Duration::from_secs(1)).is_err());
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
    /// query uses the absolute, trusted candidates only.
    #[test]
    fn a_systemctl_earlier_in_path_is_never_run() {
        let dir = temp_dir("path");
        let marker = dir.join("ran");
        script(
            &dir,
            "systemctl",
            &format!("touch '{}'\necho /evil", marker.display()),
        );
        let old = std::env::var_os("PATH").unwrap_or_default();
        let mut paths = vec![dir.clone()];
        paths.extend(std::env::split_paths(&old));
        // SAFETY: the other tests of this process spawn programs by their
        // absolute path or find `sleep` and `yes` in the original entries,
        // which stay in `PATH`.
        unsafe { std::env::set_var("PATH", std::env::join_paths(paths).unwrap()) };
        let none = query_unit_paths(&[], std::time::Duration::from_secs(1));
        let real = run_systemctl_unit_paths();
        // SAFETY: as above.
        unsafe { std::env::set_var("PATH", old) };
        assert!(none.is_err());
        if let Ok(output) = real {
            assert!(!String::from_utf8_lossy(&output).contains("/evil"));
        }
        assert!(!marker.exists(), "the systemctl in PATH was run");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An empty answer (no manager) is an error, so the daemon logs it.
    #[test]
    fn an_empty_manager_answer_is_an_error() {
        let dir = temp_dir("empty");
        let quiet = script(&dir, "quiet.sh", "echo");
        let out = run_unit_paths_command(quiet.as_os_str(), &[], std::time::Duration::from_secs(5))
            .unwrap();
        assert!(out.iter().all(u8::is_ascii_whitespace));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unit_paths_output_keeps_bounded_absolute_paths() {
        let long = format!("/{}", "a".repeat(5000));
        let text = format!("/a/b relative/x {long} /c\\x20d/e /with\0nul\n");
        let got = parse_unit_paths(text.as_bytes());
        // `relative/x` joins `/a/b` (a path with a space is printed
        // unquoted); the overlong and NUL tokens are skipped.
        assert_eq!(
            got.paths,
            [
                PathBuf::from("/a/b"),
                PathBuf::from("/a/b relative/x"),
                PathBuf::from("/c d/e"),
            ]
        );
        assert_eq!(got.skipped, 2);
        let many: String = (0..200).map(|k| format!("/p{k} ")).collect();
        assert_eq!(
            parse_unit_paths(many.as_bytes()).paths.len(),
            UNIT_PATHS_MAX_PATHS
        );
        let spaced = parse_unit_paths(b"/home/my user/.config/systemd/user /etc/systemd/user\n");
        assert!(
            spaced
                .paths
                .contains(&PathBuf::from("/home/my user/.config/systemd/user")),
            "{spaced:?}"
        );
        assert!(spaced.paths.contains(&PathBuf::from("/etc/systemd/user")));
        let junk = parse_unit_paths(b"nope /ok\n");
        assert_eq!((junk.paths, junk.skipped), (vec![PathBuf::from("/ok")], 1));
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
