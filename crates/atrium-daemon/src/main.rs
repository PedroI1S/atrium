//! `atriumd`: see the library's docs.
//!
//! ```text
//! atriumd [--dev-socket]
//! ```
//!
//! - `--dev-socket`: accept `Dev` connections (tests and harnesses). Only a
//!   debug build honours it.
//! - `SIGTERM`: exit once no turn is running. `SIGINT`: stop sessions now
//!   (resumable) and exit.

use std::ffi::OsStr;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use atrium_agents::claude::{ClaudeAdapter, ClaudeOptions};
use atrium_agents::codex::CodexAdapter;
use atrium_daemon::{
    AppIdentitySource, CommandNotifier, DAEMON_VERSION, DEFAULT_PATH_EXTRAS, Daemon,
    LOGIN_SHELL_PATH_TIMEOUT, NO_PATH_EXTRAS_ENV, Options, discover_login_shell_path,
    provider_path_with_shell,
};
use atrium_host::lifecycle::default_paths;
use atrium_host::process::set_path_before_threads;
use tokio::signal::unix::{SignalKind, signal};

const USAGE: &str = "usage: atriumd [--dev-socket] [--version]";

/// A few workers are plenty: the daemon mostly waits, and each worker's
/// stack and allocator arena count against its idle memory (contract §14).
const WORKER_THREADS: usize = 2;

fn main() -> ExitCode {
    let mut dev_socket = false;
    for argument in std::env::args().skip(1) {
        match argument.as_str() {
            "--dev-socket" => dev_socket = true,
            "--version" => {
                println!("atriumd {DAEMON_VERSION}");
                return ExitCode::SUCCESS;
            }
            "--help" | "-h" => {
                println!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            other => {
                eprintln!("atriumd: unknown argument {other:?}\n{USAGE}");
                return ExitCode::from(2);
            }
        }
    }
    if dev_socket && !cfg!(debug_assertions) {
        eprintln!("atriumd: --dev-socket is ignored by release builds");
    }
    extend_provider_path();
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .worker_threads(WORKER_THREADS)
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("atriumd: {error}");
            return ExitCode::FAILURE;
        }
    };
    match atrium_daemon::run_to_end(runtime, run(dev_socket)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("atriumd: {error}");
            ExitCode::FAILURE
        }
    }
}

/// Adds the provider folders to `PATH`. Runs at the top of `main`, before the
/// Tokio runtime or any other thread exists, as
/// `atrium_host::process::set_path_before_threads` requires (only
/// atrium-host may change the environment; contract §2, D-061).
fn extend_provider_path() {
    if std::env::var_os(NO_PATH_EXTRAS_ENV).as_deref() == Some(OsStr::new("1")) {
        return;
    }
    let existing = std::env::var_os("PATH");
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    let shell = std::env::var_os("SHELL");
    let shell_path = discover_login_shell_path(shell.as_deref(), LOGIN_SHELL_PATH_TIMEOUT);
    let merged = provider_path_with_shell(
        existing.as_deref(),
        shell_path.as_deref(),
        &home,
        DEFAULT_PATH_EXTRAS.iter().copied(),
        |path| path.is_dir(),
    );
    if existing.is_none() && merged.is_empty() {
        return;
    }
    if existing.as_deref() != Some(merged.as_os_str()) {
        // Still single-threaded: the login shell's discovery above waits on
        // its child from this thread.
        set_path_before_threads(&merged);
    }
}

async fn run(dev_socket: bool) -> Result<(), Box<dyn std::error::Error>> {
    let paths = default_paths()?;
    let home = std::env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .map(PathBuf::from)
        .ok_or("HOME is not set")?;
    let mut options = Options::new(paths.clone(), home);
    options.dev_socket = dev_socket;
    // Only development builds know the app's identity, from the file the
    // dev app writes. Release builds know none until M8 packaging compiles
    // one in (D-200), so a release daemon refuses the app until then.
    options.app_identity = if cfg!(debug_assertions) {
        AppIdentitySource::File(paths.app_identity)
    } else {
        AppIdentitySource::None
    };
    options.adapters = vec![
        Arc::new(ClaudeAdapter::new(ClaudeOptions::default())),
        Arc::new(CodexAdapter::new()),
    ];
    options.notifier = Arc::new(CommandNotifier);
    options.manage_service = true;

    // Installed before the daemon starts, so a signal sent right after the
    // socket appears is never the default action.
    let mut terminate = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut daemon = Daemon::start(options).await?;
    loop {
        tokio::select! {
            () = daemon.served() => break,
            _ = terminate.recv() => daemon.stop(false),
            _ = interrupt.recv() => daemon.stop(true),
        }
    }
    daemon.stopped().await;
    Ok(())
}
