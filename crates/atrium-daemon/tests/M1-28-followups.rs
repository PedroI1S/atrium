//! M1-28 follow-ups for `atrium-daemon` (M1-22 login-shell `PATH` discovery).
//!
//! Never runs a real provider CLI or real user shell: uses a fake `$SHELL` in a
//! temp folder, and a stub `claude` and `codex` that come first in the `PATH`
//! of every daemon.

mod common;

use std::cell::Cell;
use std::ffi::{OsStr, OsString};
use std::fs::File;
#[cfg(target_os = "linux")]
use std::fs::OpenOptions;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{PoisonError, RwLock};
use std::time::{Duration, Instant};

#[cfg(target_os = "linux")]
use atrium_daemon::discover_login_shell_path_with_spawn_hook;
use atrium_daemon::{NO_PATH_EXTRAS_ENV, discover_login_shell_path, spawn_login_shell_with_retry};
use atrium_protocol::agent::Provider;
use atrium_protocol::policy::Preset;
use atrium_protocol::wire::{DaemonCommand, ProviderProbe};
use common::{SOON, Wire, folder};
use tokio::net::UnixStream;

/// Prevents Linux `ETXTBSY` across parallel test threads: no thread forks a
/// subprocess (which duplicates open file descriptors until the child calls
/// `execve`) while another thread has an executable script open for writing.
static EXEC_WRITE_LOCK: RwLock<()> = RwLock::new(());

fn discover_path(shell: Option<&OsStr>, timeout: Duration) -> Option<OsString> {
    let _guard = EXEC_WRITE_LOCK
        .read()
        .unwrap_or_else(PoisonError::into_inner);
    discover_login_shell_path(shell, timeout)
}

#[cfg(target_os = "linux")]
fn discover_path_with_hook(
    shell: Option<&OsStr>,
    timeout: Duration,
    on_spawn_attempt: impl FnMut(Result<(), io::ErrorKind>),
) -> Option<OsString> {
    let _guard = EXEC_WRITE_LOCK
        .read()
        .unwrap_or_else(PoisonError::into_inner);
    discover_login_shell_path_with_spawn_hook(shell, timeout, on_spawn_attempt)
}

struct DaemonProcess {
    child: Option<Child>,
    stderr_path: PathBuf,
}

impl DaemonProcess {
    fn spawn(
        atrium_home: &Path,
        home: &Path,
        path: &Path,
        shell: Option<&Path>,
        stderr_path: &Path,
        disable_path_extras: bool,
    ) -> Self {
        let stderr_file = File::create(stderr_path).expect("create stderr file");
        let mut command = Command::new(env!("CARGO_BIN_EXE_atriumd"));
        command
            .arg("--dev-socket")
            .env("ATRIUM_HOME", atrium_home)
            .env("HOME", home)
            .env("PATH", path)
            .env_remove("CLAUDE_CONFIG_DIR")
            .env_remove("CODEX_HOME")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::from(stderr_file));
        match shell {
            Some(s) => {
                command.env("SHELL", s);
            }
            None => {
                command.env_remove("SHELL");
            }
        }
        if disable_path_extras {
            command.env(NO_PATH_EXTRAS_ENV, "1");
        } else {
            command.env_remove(NO_PATH_EXTRAS_ENV);
        }
        let child = {
            let _guard = EXEC_WRITE_LOCK
                .read()
                .unwrap_or_else(PoisonError::into_inner);
            command.spawn().expect("spawn atriumd")
        };
        Self {
            child: Some(child),
            stderr_path: stderr_path.to_path_buf(),
        }
    }

    async fn wait_for_listen(&mut self, socket: &Path) {
        let deadline = tokio::time::Instant::now() + SOON;
        loop {
            if socket.exists() && UnixStream::connect(socket).await.is_ok() {
                return;
            }
            if let Some(child) = self.child.as_mut()
                && let Some(status) = child.try_wait().expect("poll atriumd")
            {
                self.child = None;
                let stderr = std::fs::read_to_string(&self.stderr_path).unwrap_or_default();
                panic!("atriumd exited early ({status}) before listening: {stderr}");
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "timed out waiting for socket listen at {}",
                socket.display()
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    async fn wait_exit(&mut self) {
        let Some(mut child) = self.child.take() else {
            return;
        };
        let deadline = tokio::time::Instant::now() + SOON;
        loop {
            if let Some(status) = child.try_wait().expect("poll atriumd exit") {
                if !status.success() {
                    let stderr = std::fs::read_to_string(&self.stderr_path).unwrap_or_default();
                    panic!("atriumd exited with {status}: {stderr}");
                }
                return;
            }
            if tokio::time::Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!("timed out waiting for atriumd to exit");
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
}

impl Drop for DaemonProcess {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn create_private_dir(path: &Path) {
    std::fs::create_dir_all(path).expect("create dir");
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).expect("chmod 0700");
}

fn write_executable(path: &Path, body: &str) {
    let _guard = EXEC_WRITE_LOCK
        .write()
        .unwrap_or_else(PoisonError::into_inner);
    std::fs::write(path, body).expect("write script");
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).expect("chmod 0700");
}

/// What the stub `claude` calls its version: whether the login shell's folder
/// is on the `PATH` that the daemon started it with.
const ON_PATH: &str = "9.8.7";
const NOT_ON_PATH: &str = "0.0.1";

/// Writes the `claude` and the `codex` that the daemon runs. `stub_bin` is all
/// of the `PATH` it is started with, and stays first in the one it makes. So
/// an installed provider is never run, also when the login shell was too slow
/// or wasn't asked, and only `/opt/homebrew/bin` and `/usr/local/bin` were
/// added. `claude` looks for `shell_dir`, which must come before those two.
fn write_stub_providers(stub_bin: &Path, shell_dir: &Path) {
    let claude = format!(
        "#!/bin/sh\n[ \"$*\" = --version ] || exit 1\ncase \":$PATH:\" in\n  *:/opt/homebrew/bin:*\"{dir}:\"* | *:/usr/local/bin:*\"{dir}:\"*) echo '{NOT_ON_PATH} (Claude Code)' ;;\n  *\":{dir}:\"*) echo '{ON_PATH} (Claude Code)' ;;\n  *) echo '{NOT_ON_PATH} (Claude Code)' ;;\nesac\n",
        dir = shell_dir.display()
    );
    write_executable(&stub_bin.join("claude"), &claude);
    write_executable(&stub_bin.join("codex"), "#!/bin/sh\nexit 1\n");
}

/// Longer than any wait of a test (`SOON`), so what lasts this long can't be
/// mistaken for a slow machine: the `sleep 300` of a script, and the timeout
/// of a call that must return long before it.
const OUTLASTS: Duration = Duration::from_secs(300);

/// A folder, and in it a pipe for the processes a test may leave behind. One
/// that runs `cat < pipe` reads until the test ends, however it ends, since
/// only the test holds the other side. So no test has to signal a pid that it
/// read from a file.
struct Scratch {
    /// Dropped before `_pipe`: a process that gets to the pipe only then
    /// finds no file, and not a pipe that nobody will ever write to.
    root: tempfile::TempDir,
    _pipe: File,
}

impl Scratch {
    fn new() -> Self {
        let root = folder();
        let path = root.path().join("pipe");
        let made = {
            let _guard = EXEC_WRITE_LOCK
                .read()
                .unwrap_or_else(PoisonError::into_inner);
            Command::new("mkfifo").arg(&path).status()
        };
        assert!(made.expect("run mkfifo").success(), "mkfifo failed");
        // For reading too: opening only the write side waits for a reader.
        let pipe = File::options()
            .read(true)
            .write(true)
            .open(&path)
            .expect("open the pipe");
        Self { root, _pipe: pipe }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.path().join(name)
    }

    /// Shell text that starts a process in the background, which keeps stdout
    /// open, writes its pid to `pid_file` and then stays.
    fn descendant(&self, pid_file: &Path) -> String {
        format!(
            "/bin/sh -c 'echo $$ > \"{}\"; exec cat < \"{}\"' &",
            pid_file.display(),
            self.path("pipe").display()
        )
    }
}

/// The pid a script wrote to `file`, if it got to write the whole line.
fn written_pid(file: &Path) -> Option<u32> {
    let line = std::fs::read_to_string(file).ok()?;
    line.strip_suffix('\n')?.parse().ok()
}

/// Waits until no process runs as `pid` (a zombie doesn't count: a killed
/// descendant may wait for its new parent to reap it).
fn gone(pid: u32) -> bool {
    let started = Instant::now();
    while started.elapsed() < SOON {
        if matches!(atrium_host::supervise::identify(pid), Ok(None)) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    false
}

/// `shell` doesn't end within `timeout`: the call gives up then, and doesn't
/// wait for the shell.
fn gives_up(shell: &Path, timeout: Duration) {
    let started = Instant::now();
    assert_eq!(discover_path(Some(shell.as_os_str()), timeout), None);
    let took = started.elapsed();
    assert!(took >= timeout, "gave up after {took:?}, not {timeout:?}");
    assert!(
        took < timeout + SOON,
        "timed out shell stalled for {took:?}"
    );
}

#[test]
fn discover_login_shell_path_handles_noise_failures_and_timeouts() {
    let root = folder();
    let noisy_sh = root.path().join("noisy-sh");
    write_executable(
        &noisy_sh,
        "#!/bin/sh\nprintf 'MOTD banner\\n'\nPATH='/fake/nvm/bin:/fake/asdf/bin'\n/bin/sh -c \"$2\"\nprintf '\\ntrailing\\n'\n",
    );
    let found = discover_path(Some(noisy_sh.as_os_str()), SOON);
    assert_eq!(
        found.as_deref(),
        Some(OsStr::new("/fake/nvm/bin:/fake/asdf/bin"))
    );

    // It prints a `PATH`, so only its exit code can make this `None`.
    let failing_sh = root.path().join("failing-sh");
    write_executable(
        &failing_sh,
        "#!/bin/sh\nPATH='/fake/bin'\n/bin/sh -c \"$2\"\nexit 1\n",
    );
    assert_eq!(discover_path(Some(failing_sh.as_os_str()), SOON), None);

    let hanging_sh = root.path().join("hanging-sh");
    write_executable(
        &hanging_sh,
        &format!("#!/bin/sh\nexec sleep {}\n", OUTLASTS.as_secs()),
    );
    gives_up(&hanging_sh, Duration::from_millis(120));

    let missing_sh = root.path().join("does-not-exist");
    assert_eq!(
        discover_path(Some(missing_sh.as_os_str()), Duration::from_secs(1)),
        None
    );
    assert_eq!(discover_path(None, Duration::from_secs(1)), None);
}

#[test]
fn discover_login_shell_path_handles_etxtbsy_within_timeout() {
    // 1. Deterministic seam tests (injected spawn outcomes and virtual clock):
    // completely independent of thread scheduling and OS load.

    // 1a. Transient ETXTBSY followed by success retries and recovers.
    let base = Instant::now();
    let deadline = base + Duration::from_millis(20);
    let elapsed = Cell::new(Duration::ZERO);
    let mut sleeps = Vec::new();
    let mut attempt_times = Vec::new();
    let recovered = spawn_login_shell_with_retry(
        deadline,
        || base + elapsed.get(),
        |d| {
            sleeps.push(d);
            elapsed.set(elapsed.get() + d);
        },
        || {
            attempt_times.push(base + elapsed.get());
            if attempt_times.len() <= 2 {
                Err(io::Error::from(io::ErrorKind::ExecutableFileBusy))
            } else {
                Ok("recovered-shell")
            }
        },
    );
    assert_eq!(recovered, Some("recovered-shell"));
    assert_eq!(attempt_times.len(), 3);
    assert_eq!(
        sleeps,
        vec![Duration::from_millis(1), Duration::from_millis(2)]
    );
    assert!(attempt_times.iter().all(|&t| t < deadline));

    // 1b. Permanently busy script retries until the deadline, returns None,
    // and never starts a spawn at or after the deadline.
    let base = Instant::now();
    let deadline = base + Duration::from_millis(20);
    let elapsed = Cell::new(Duration::ZERO);
    let mut sleeps = Vec::new();
    let mut attempt_times = Vec::new();
    let exhausted: Option<()> = spawn_login_shell_with_retry(
        deadline,
        || base + elapsed.get(),
        |d| {
            sleeps.push(d);
            elapsed.set(elapsed.get() + d);
        },
        || {
            attempt_times.push(base + elapsed.get());
            Err(io::Error::from(io::ErrorKind::ExecutableFileBusy))
        },
    );
    assert_eq!(exhausted, None);
    assert_eq!(
        attempt_times.len(),
        5,
        "expected retries before deadline exhaustion (1 initial + 4 retries)"
    );
    assert_eq!(
        sleeps,
        vec![
            Duration::from_millis(1),
            Duration::from_millis(2),
            Duration::from_millis(4),
            Duration::from_millis(8),
            Duration::from_millis(5),
        ]
    );
    assert!(attempt_times.iter().all(|&t| t < deadline));
    assert_eq!(elapsed.get(), Duration::from_millis(20));

    // 1c. Expiry right before a retry stops before launching the shell even if
    // the next attempt would succeed.
    let base = Instant::now();
    let deadline = base + Duration::from_millis(3);
    let elapsed = Cell::new(Duration::ZERO);
    let mut attempts = 0usize;
    let expired = spawn_login_shell_with_retry(
        deadline,
        || base + elapsed.get(),
        |d| elapsed.set(elapsed.get() + d),
        || {
            attempts += 1;
            if attempts <= 2 {
                Err(io::Error::from(io::ErrorKind::ExecutableFileBusy))
            } else {
                Ok("started-after-deadline")
            }
        },
    );
    assert_eq!(expired, None);
    assert_eq!(attempts, 2);

    // 2. End-to-end Linux ETXTBSY tests through `discover_login_shell_path`:
    // the writer fd is dropped synchronously ONLY inside the spawn-attempt hook
    // after a real `execve` actually observes `ETXTBSY`, eliminating any
    // scheduling race with a background releaser thread.
    #[cfg(target_os = "linux")]
    {
        let root = folder();
        let busy_sh = root.path().join("busy-sh");
        write_executable(
            &busy_sh,
            "#!/bin/sh\nPATH='/fake/busy/bin'\n/bin/sh -c \"$2\"\n",
        );

        let mut writer = Some(
            OpenOptions::new()
                .write(true)
                .open(&busy_sh)
                .expect("open script for write"),
        );
        let mut attempts = Vec::new();
        let found = discover_path_with_hook(Some(busy_sh.as_os_str()), SOON, |outcome| {
            attempts.push(outcome);
            if outcome == Err(io::ErrorKind::ExecutableFileBusy) {
                writer.take();
            }
        });
        assert_eq!(found.as_deref(), Some(OsStr::new("/fake/busy/bin")));
        let (last, prior) = attempts
            .split_last()
            .expect("at least one spawn attempt recorded");
        assert_eq!(
            *last,
            Ok(()),
            "final spawn attempt must succeed: {attempts:?}"
        );
        assert!(
            !prior.is_empty()
                && prior
                    .iter()
                    .all(|&o| o == Err(io::ErrorKind::ExecutableFileBusy)),
            "expected at least one ETXTBSY before succeeding, got {attempts:?}"
        );

        // Permanently held writable fd must retry repeatedly and still return
        // `None` at the timeout. On a busy machine the first attempt may take
        // all of it, so it then gets twice the time.
        let mut timeout = Duration::from_millis(200);
        let busy_attempts = loop {
            let mut held = Some(
                OpenOptions::new()
                    .write(true)
                    .open(&busy_sh)
                    .expect("open script for write"),
            );
            let mut attempts = Vec::new();
            let started = Instant::now();
            let found = discover_path_with_hook(Some(busy_sh.as_os_str()), timeout, |outcome| {
                attempts.push(outcome);
                // A call that goes on past its timeout finds the script free
                // in the end, instead of never ending. It may still return
                // `None` then, so its time is checked too.
                if started.elapsed() > timeout + SOON {
                    held.take();
                }
            });
            let took = started.elapsed();
            assert!(
                took < timeout + SOON,
                "the retries went on for {took:?}, past {timeout:?}"
            );
            assert_eq!(found, None);
            if attempts.len() >= 2 {
                break attempts;
            }
            timeout *= 2;
            assert!(
                timeout < SOON,
                "expected ETXTBSY retries before timeout, got {attempts:?}"
            );
        };
        assert!(
            busy_attempts
                .iter()
                .all(|&o| o == Err(io::ErrorKind::ExecutableFileBusy)),
            "expected only ETXTBSY failures while writer is held, got {busy_attempts:?}"
        );
    }
}

#[test]
fn discover_login_shell_path_kills_process_group_descendants_on_timeout() {
    let scratch = Scratch::new();
    let pid_file = scratch.path("descendant.pid");
    let script = scratch.path("timeout-descendant-sh");
    write_executable(
        &script,
        &format!(
            "#!/bin/sh\n{}\nexec sleep {}\n",
            scratch.descendant(&pid_file),
            OUTLASTS.as_secs()
        ),
    );

    // On a busy machine the descendant may be killed before it wrote its pid,
    // which shows nothing about what is left behind: then twice the time.
    let mut timeout = Duration::from_millis(300);
    let descendant_pid = loop {
        gives_up(&script, timeout);
        if let Some(pid) = written_pid(&pid_file) {
            break pid;
        }
        timeout *= 2;
        assert!(timeout < SOON, "the descendant never wrote its pid");
    };
    assert!(
        gone(descendant_pid),
        "timeout left descendant process {descendant_pid} alive"
    );
}

#[test]
fn discover_login_shell_path_cleans_up_background_descendant_retaining_stdout() {
    let scratch = Scratch::new();
    // Runs a shell that waits until its background child has written its pid,
    // and then does `last` and exits, while the child still holds stdout open.
    let run = |name: &str, last: &str| {
        let pid_file = scratch.path(&format!("{name}.pid"));
        let shell = scratch.path(name);
        write_executable(
            &shell,
            &format!(
                "#!/bin/sh\n{}\nwhile [ ! -s \"{}\" ]; do sleep 0.01; done\n{last}\n",
                scratch.descendant(&pid_file),
                pid_file.display(),
            ),
        );
        // A call that waited for the child would take all of `OUTLASTS`.
        let started = Instant::now();
        let found = discover_path(Some(shell.as_os_str()), OUTLASTS);
        let elapsed = started.elapsed();
        assert!(
            elapsed < SOON,
            "{name}: shell with background stdout holder stalled for {elapsed:?}"
        );
        let pid = written_pid(&pid_file).expect("background child wrote its pid");
        assert!(
            gone(pid),
            "{name}: background descendant {pid} survived its shell"
        );
        found
    };

    // 1. Shell emits marked PATH and exits 0.
    let found = run("bg-ok-sh", "PATH='/fake/bg/bin'\n/bin/sh -c \"$2\"\nexit 0");
    assert_eq!(found.as_deref(), Some(OsStr::new("/fake/bg/bin")));

    // 2. Shell exits non-zero.
    assert_eq!(run("bg-err-sh", "exit 1"), None);
}

/// The version that the `claude` in `path` gives a daemon started with this
/// `PATH` and `SHELL`: [`ON_PATH`] or [`NOT_ON_PATH`].
async fn claude_version(
    atrium_home: &Path,
    home: &Path,
    path: &Path,
    shell: &Path,
    disable_path_extras: bool,
) -> Option<String> {
    let socket = atrium_home.join("daemon.sock");
    let stderr_path = atrium_home.with_extension("stderr");
    let mut daemon = DaemonProcess::spawn(
        atrium_home,
        home,
        path,
        Some(shell),
        &stderr_path,
        disable_path_extras,
    );
    daemon.wait_for_listen(&socket).await;

    let mut wire = Wire::dev(&socket).await;
    let probes: Vec<ProviderProbe> = serde_json::from_value(
        wire.ok(DaemonCommand::ProbeProviders {
            preset: Preset::Home,
        })
        .await,
    )
    .expect("decode ProviderProbe list");
    let claude = probes
        .into_iter()
        .find(|p| p.provider == Provider::Claude)
        .expect("Claude probe");

    wire.ok(DaemonCommand::ShutdownDaemon { force: false })
        .await;
    drop(wire);
    daemon.wait_exit().await;
    claude.enforcement.and_then(|e| e.cli_version)
}

/// A daemon started like this passes the folder of the login shell's `PATH` on
/// to its providers. It gives the login shell 2 s and `claude --version` 5 s,
/// which a busy machine may outlast: that shows nothing about the `PATH`, so
/// another daemon is started, for a minute.
async fn merges_the_shells_path(atrium_home: &Path, home: &Path, path: &Path, shell: &Path) {
    let started = Instant::now();
    loop {
        let found = claude_version(atrium_home, home, path, shell, false).await;
        if found.as_deref() == Some(ON_PATH) {
            return;
        }
        assert!(
            started.elapsed() < SOON,
            "wanted claude {ON_PATH}, the last daemon found {found:?}"
        );
    }
}

#[tokio::test]
async fn atriumd_merges_login_shell_path_and_skips_under_no_path_extras() {
    let root = folder();
    let atrium_home = root.path().join("atrium");
    let fake_home = root.path().join("home");
    let stub_bin = root.path().join("stub-bin");
    let other_bin = root.path().join("other-bin");
    let nvm_bin = fake_home.join(".nvm/versions/node/v22/bin");
    create_private_dir(&atrium_home);
    create_private_dir(&fake_home);
    create_private_dir(&stub_bin);
    create_private_dir(&other_bin);
    create_private_dir(&nvm_bin);
    write_stub_providers(&stub_bin, &nvm_bin);

    // Fake POSIX login shell that prints its own PATH including nvm_bin when
    // invoked with `-ilc ...`.
    let fake_zsh = root.path().join("zsh");
    let args_log = root.path().join("zsh-args.txt");
    write_executable(
        &fake_zsh,
        &format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" > '{}'\nPATH='{}:{}'\n/bin/sh -c \"$2\"\n",
            args_log.display(),
            nvm_bin.display(),
            other_bin.display()
        ),
    );

    // 1. Normal start discovers nvm_bin via fake $SHELL.
    merges_the_shells_path(&atrium_home, &fake_home, &stub_bin, &fake_zsh).await;
    let logged_args = std::fs::read_to_string(&args_log).expect("read fake shell args");
    assert!(logged_args.starts_with("-ilc "), "{logged_args:?}");
    std::fs::remove_file(&args_log).expect("remove the fake shell's log");

    // 2. Under ATRIUM_NO_PATH_EXTRAS=1, $SHELL is skipped and nvm_bin is not added.
    let atrium_home_2 = root.path().join("atrium-2");
    create_private_dir(&atrium_home_2);
    let started = Instant::now();
    let found = loop {
        let found = claude_version(&atrium_home_2, &fake_home, &stub_bin, &fake_zsh, true).await;
        // `None`: the machine was too slow for the stub to answer.
        if found.is_some() || started.elapsed() > SOON {
            break found;
        }
    };
    assert_eq!(found.as_deref(), Some(NOT_ON_PATH));
    assert!(!args_log.exists(), "the login shell was run");
}

#[tokio::test]
async fn atriumd_discovers_fish_login_shell_path_and_never_fails_on_bad_shell() {
    let root = folder();
    let atrium_home = root.path().join("atrium");
    let fake_home = root.path().join("home");
    let stub_bin = root.path().join("stub-bin");
    let other_bin = root.path().join("other-bin");
    let mise_bin = fake_home.join(".local/share/mise/shims");
    create_private_dir(&atrium_home);
    create_private_dir(&fake_home);
    create_private_dir(&stub_bin);
    create_private_dir(&other_bin);
    create_private_dir(&mise_bin);
    write_stub_providers(&stub_bin, &mise_bin);

    // Fake `fish` shell: faithfully reproduces real fish behavior where
    // `string join` (even with `-n` / `--no-empty`) always emits a trailing
    // newline, while `printf '...%s...' (string join : -- $PATH)` strips the
    // newline via command substitution. `mise_bin` is placed last so any
    // trailing newline corrupts it and fails the directory-existence filter.
    let fake_fish = root.path().join("fish");
    write_executable(
        &fake_fish,
        &format!(
            "#!/bin/sh\ncase \"$2\" in\n  \"printf '__ATRIUM_PATH_START__%s__ATRIUM_PATH_END__' (string join\"*\")\")\n    printf '__ATRIUM_PATH_START__%s:%s__ATRIUM_PATH_END__' '{other}' '{mise}'\n    ;;\n  *\"string join\"*)\n    printf '__ATRIUM_PATH_START__%s:%s\\n__ATRIUM_PATH_END__' '{other}' '{mise}'\n    ;;\n  *)\n    exit 2\n    ;;\nesac\n",
            other = other_bin.display(),
            mise = mise_bin.display(),
        ),
    );

    merges_the_shells_path(&atrium_home, &fake_home, &stub_bin, &fake_fish).await;

    // A failing $SHELL never stops atriumd from starting.
    let atrium_home_bad = root.path().join("atrium-bad-shell");
    create_private_dir(&atrium_home_bad);
    let failing_shell = root.path().join("bad-sh");
    write_executable(&failing_shell, "#!/bin/sh\nexit 1\n");
    let socket_bad = atrium_home_bad.join("daemon.sock");
    let stderr_bad = root.path().join("atriumd-bad.stderr");
    let mut daemon_bad = DaemonProcess::spawn(
        &atrium_home_bad,
        &fake_home,
        &stub_bin,
        Some(&failing_shell),
        &stderr_bad,
        false,
    );
    daemon_bad.wait_for_listen(&socket_bad).await;
    let mut wire_bad = Wire::dev(&socket_bad).await;
    wire_bad
        .ok(DaemonCommand::ShutdownDaemon { force: false })
        .await;
    drop(wire_bad);
    daemon_bad.wait_exit().await;
}
