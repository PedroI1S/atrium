use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use atrium_host::lifecycle::{
    InstanceLock, LifecycleError, Paths, default_paths, install_keep_running, remove_keep_running,
    secure_dir, spawn_detached, spawn_detached_wait,
};
use atrium_host::supervise::{ProcessIdentity, identify};

struct TempDir(PathBuf);

impl TempDir {
    fn new(prefix: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let dir = PathBuf::from("/tmp").join(format!(
            "ah-lc-{prefix}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&dir)
            .expect("create temp dir");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn make_paths(root: &Path) -> Paths {
    let runtime_dir = root.join("rt");
    let data_dir = root.join("data");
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

#[test]
fn secure_dir_creates_0700_and_refuses_symlink_0755_and_other_owner() {
    let tmp = TempDir::new("secdir");

    // 1. Creates missing directory with mode 0700, idempotently.
    let good = tmp.path().join("nested/private");
    secure_dir(&good).expect("create 0700 dir");
    let meta = std::fs::symlink_metadata(&good).unwrap();
    assert!(meta.is_dir());
    assert!(!meta.file_type().is_symlink());
    assert_eq!(meta.mode() & 0o7777, 0o700);
    secure_dir(&good).expect("idempotent on valid 0700 dir");

    // 2. Refuses a symlink to a valid 0700 directory, and a dangling symlink.
    let link_to_good = tmp.path().join("sym-good");
    std::os::unix::fs::symlink(&good, &link_to_good).unwrap();
    let err_sym = secure_dir(&link_to_good).expect_err("must refuse symlink");
    assert!(
        matches!(&err_sym, LifecycleError::UnsafeDir(p, msg) if p == &link_to_good && msg.contains("symlink")),
        "unexpected error: {err_sym:?}"
    );

    let dangling = tmp.path().join("sym-dangling");
    std::os::unix::fs::symlink(tmp.path().join("missing-target"), &dangling).unwrap();
    let err_dangling = secure_dir(&dangling).expect_err("must refuse dangling symlink");
    assert!(
        matches!(&err_dangling, LifecycleError::UnsafeDir(p, msg) if p == &dangling && msg.contains("symlink")),
        "unexpected error: {err_dangling:?}"
    );

    // 3. Refuses a 0755 directory (and 0750).
    let loose = tmp.path().join("loose-0755");
    std::fs::DirBuilder::new()
        .mode(0o755)
        .create(&loose)
        .unwrap();
    std::fs::set_permissions(&loose, std::fs::Permissions::from_mode(0o755)).unwrap();
    let err_loose = secure_dir(&loose).expect_err("must refuse 0755 dir");
    assert!(
        matches!(&err_loose, LifecycleError::UnsafeDir(p, msg) if p == &loose && msg.contains("0755")),
        "unexpected error: {err_loose:?}"
    );

    // 4. Refuses a regular file.
    let file_path = tmp.path().join("not-a-dir");
    std::fs::write(&file_path, "x").unwrap();
    assert!(matches!(
        secure_dir(&file_path),
        Err(LifecycleError::UnsafeDir(_, _))
    ));

    // 5. Refuses a directory owned by someone else (tested without root against
    // root-owned system directories when running as a non-root user).
    // SAFETY: `geteuid` has no preconditions.
    let euid = unsafe { libc::geteuid() };
    if euid != 0 {
        let root_dir = Path::new("/usr");
        let err_owner = secure_dir(root_dir).expect_err("must refuse uid 0 directory");
        assert!(
            matches!(&err_owner, LifecycleError::UnsafeDir(p, msg) if p == root_dir && msg.contains("owned by uid 0")),
            "expected ownership rejection on /usr, got {err_owner:?}"
        );

        #[cfg(target_os = "macos")]
        if std::fs::symlink_metadata("/private/var/root").is_ok() {
            let err_root_home = secure_dir(Path::new("/private/var/root"))
                .expect_err("must refuse /private/var/root");
            assert!(
                matches!(&err_root_home, LifecycleError::UnsafeDir(_, msg) if msg.contains("owned by uid 0")),
                "expected ownership rejection on /private/var/root, got {err_root_home:?}"
            );
        }
    }
}

#[test]
fn instance_lock_records_identity_removes_only_stale_socket_and_recovers_after_crash() {
    if let Ok(sock_dir) = std::env::var("ATRIUM_LOCK_HOLDER_SUBPROCESS") {
        let paths = make_paths(Path::new(&sock_dir));
        let _lock = InstanceLock::acquire(&paths).expect("child acquire lock");
        let _listener =
            std::os::unix::net::UnixListener::bind(&paths.socket).expect("child bind sock");
        println!("READY:{}", std::process::id());
        let _ = std::io::Write::flush(&mut std::io::stdout());
        std::thread::sleep(Duration::from_secs(60));
        return;
    }

    let tmp = TempDir::new("lock");
    let paths = make_paths(tmp.path());
    secure_dir(&paths.runtime_dir).unwrap();

    // Plant a stale socket file before acquiring the lock.
    {
        let stale_listener =
            std::os::unix::net::UnixListener::bind(&paths.socket).expect("bind stale");
        drop(stale_listener);
    }
    assert!(paths.socket.symlink_metadata().is_ok());

    let lock = InstanceLock::acquire(&paths).expect("acquire lock");
    assert!(
        paths.socket.symlink_metadata().is_err(),
        "stale socket must be removed after acquiring lock"
    );

    // Lock file must be mode 0600 and hold our ProcessIdentity as JSON.
    let lock_meta = std::fs::symlink_metadata(&paths.lock).unwrap();
    assert_eq!(lock_meta.mode() & 0o7777, 0o600);
    let recorded: ProcessIdentity =
        serde_json::from_slice(&std::fs::read(&paths.lock).unwrap()).expect("parse lock JSON");
    assert_eq!(recorded.pid, std::process::id());
    let me = identify(std::process::id()).unwrap().unwrap();
    assert_eq!(recorded.executable, me.executable);
    assert_eq!(recorded.start_time, me.start_time);

    // Bind a live socket while holding `lock`; a competing `acquire` must fail
    // with `AlreadyRunning(Some(my_pid))` BEFORE touching `paths.socket`.
    let live_listener =
        std::os::unix::net::UnixListener::bind(&paths.socket).expect("bind live socket");
    let second = InstanceLock::acquire(&paths).expect_err("second lock must fail");
    assert!(
        matches!(second, LifecycleError::AlreadyRunning(Some(pid)) if pid == std::process::id()),
        "expected AlreadyRunning(Some(my_pid)), got {second:?}"
    );
    assert!(
        paths.socket.symlink_metadata().is_ok(),
        "failed acquire must NEVER delete a live daemon's socket"
    );
    drop(live_listener);
    drop(lock);
    assert!(
        paths.socket.symlink_metadata().is_err(),
        "dropping InstanceLock cleans up socket while lock is still held"
    );

    // Subprocess crash simulation: child holds lock + socket, gets SIGKILLed,
    // leaving stale socket behind; next `acquire` recovers cleanly.
    let crash_root = tmp.path().join("crash");
    let crash_paths = make_paths(&crash_root);
    secure_dir(&crash_paths.runtime_dir).unwrap();
    let mut holder = Command::new(std::env::current_exe().unwrap())
        .arg("--exact")
        .arg("instance_lock_records_identity_removes_only_stale_socket_and_recovers_after_crash")
        .arg("--nocapture")
        .arg("--quiet")
        .env("ATRIUM_LOCK_HOLDER_SUBPROCESS", &crash_root)
        .stdout(Stdio::piped())
        .spawn()
        .expect("spawn lock holder");

    let mut reader = std::io::BufReader::new(holder.stdout.take().unwrap());
    let child_pid: u32 = loop {
        let mut line = String::new();
        let n = std::io::BufRead::read_line(&mut reader, &mut line).unwrap();
        assert!(n > 0, "lock holder exited before signalling READY");
        if let Some(rest) = line.trim().strip_prefix("READY:") {
            break rest.parse().expect("child pid");
        }
    };

    let busy = InstanceLock::acquire(&crash_paths).expect_err("child holds lock");
    assert!(
        matches!(busy, LifecycleError::AlreadyRunning(Some(pid)) if pid == child_pid),
        "expected child pid {child_pid}, got {busy:?}"
    );
    assert!(crash_paths.socket.symlink_metadata().is_ok());

    let _ = holder.kill();
    let _ = holder.wait();
    // Crashed child left stale socket on disk:
    assert!(crash_paths.socket.symlink_metadata().is_ok());

    let recovered = InstanceLock::acquire(&crash_paths).expect("recover lock after SIGKILL");
    assert!(crash_paths.socket.symlink_metadata().is_err());
    let new_recorded: ProcessIdentity =
        serde_json::from_slice(&std::fs::read(&crash_paths.lock).unwrap()).unwrap();
    assert_eq!(new_recorded.pid, std::process::id());
    drop(recovered);
}

#[test]
fn spawn_detached_creates_new_session_and_enforces_private_log_0600_nofollow() {
    let tmp = TempDir::new("detached");
    let log = tmp.path().join("logs/daemon.log");

    let pid = spawn_detached(
        Path::new("/bin/sh"),
        &[
            "-c".to_string(),
            "echo out-line; echo err-line >&2; sleep 30".to_string(),
        ],
        &log,
    )
    .expect("spawn_detached");

    // Ensure cleanup even on assertion failure. The detached child leads its
    // own session and process group, so kill the whole group (`sh` and its
    // `sleep 30`).
    fn kill_detached_group(pid: u32) {
        if let Ok(raw) = i32::try_from(pid)
            && raw > 1
        {
            // SAFETY: `raw > 1`, so `-raw <= -2` targets only the process
            // group this test created through `spawn_detached` (`setsid`).
            unsafe {
                libc::kill(-raw, libc::SIGKILL);
            }
        }
    }
    struct DetachKill(u32);
    impl Drop for DetachKill {
        fn drop(&mut self) {
            kill_detached_group(self.0);
        }
    }
    let _guard = DetachKill(pid);

    // Verify new session (`getsid(pid) == pid`).
    // SAFETY: `getsid` takes a `pid_t` and has no memory-safety preconditions.
    let sid = unsafe { libc::getsid(pid as i32) };
    assert_eq!(sid, pid as i32, "detached process must lead a new session");

    let log_meta = std::fs::symlink_metadata(&log).unwrap();
    assert_eq!(log_meta.mode() & 0o7777, 0o600);

    for _ in 0..100 {
        let text = std::fs::read_to_string(&log).unwrap_or_default();
        if text.contains("out-line") && text.contains("err-line") {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let text = std::fs::read_to_string(&log).unwrap();
    assert!(text.contains("out-line"));
    assert!(text.contains("err-line"));

    // Kill the whole detached group and verify the background reaper reaps it.
    kill_detached_group(pid);
    for _ in 0..100 {
        // SAFETY: Signal 0 checks existence.
        if unsafe { libc::kill(pid as i32, 0) } != 0 {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }

    let noop_args = ["-c".to_string(), "exit 0".to_string()];

    // Refuses symlink log (O_NOFOLLOW):
    let sym_log = tmp.path().join("sym.log");
    std::os::unix::fs::symlink(&log, &sym_log).unwrap();
    assert!(spawn_detached(Path::new("/bin/sh"), &noop_args, &sym_log).is_err());

    // Refuses looser mode (0644) existing log:
    let loose_log = tmp.path().join("loose.log");
    std::fs::write(&loose_log, "hi").unwrap();
    std::fs::set_permissions(&loose_log, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(spawn_detached(Path::new("/bin/sh"), &noop_args, &loose_log).is_err());

    // Refuses log owned by another user (when non-root):
    // SAFETY: `geteuid` has no preconditions.
    if unsafe { libc::geteuid() } != 0 && Path::new("/etc/hosts").exists() {
        assert!(spawn_detached(Path::new("/bin/sh"), &noop_args, Path::new("/etc/hosts")).is_err());
    }
}

#[test]
fn default_paths_and_keep_running_service_use_temporary_home_and_xdg_only() {
    if let Ok(mode) = std::env::var("ATRIUM_ENV_ISOLATED_SUBTEST") {
        match mode.as_str() {
            "atrium-home" => {
                let custom = PathBuf::from(std::env::var_os("ATRIUM_HOME").unwrap());
                let p = default_paths().expect("default_paths with ATRIUM_HOME");
                #[cfg(debug_assertions)]
                {
                    assert_eq!(p.runtime_dir, custom);
                    assert_eq!(p.data_dir, custom);
                    assert_eq!(p.socket, custom.join("daemon.sock"));
                    assert_eq!(p.lock, custom.join("daemon.lock"));
                    assert_eq!(p.store, custom.join("atrium.db"));
                    assert_eq!(p.snapshots_dir, custom.join("snapshots"));
                    assert_eq!(p.logs_dir, custom.join("logs"));
                    assert_eq!(p.app_identity, custom.join("app-identity.json"));
                }
                #[cfg(not(debug_assertions))]
                {
                    assert_ne!(
                        p.runtime_dir, custom,
                        "release builds must ignore ATRIUM_HOME"
                    );
                    assert_ne!(p.data_dir, custom);
                }
            }
            "keep-running" => {
                #[cfg(target_os = "macos")]
                let fake_home = PathBuf::from(std::env::var_os("HOME").unwrap());
                #[cfg(target_os = "linux")]
                let fake_xdg = PathBuf::from(std::env::var_os("XDG_CONFIG_HOME").unwrap());

                // Verify default_paths without ATRIUM_HOME falls under fake HOME / XDG.
                let p = default_paths().expect("default_paths with fake HOME");
                #[cfg(target_os = "macos")]
                {
                    let expected = fake_home.join("Library/Application Support/Atrium");
                    assert_eq!(p.runtime_dir, expected);
                    assert_eq!(p.data_dir, expected);
                }
                #[cfg(target_os = "linux")]
                {
                    let fake_runtime = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR").unwrap());
                    let fake_data = PathBuf::from(std::env::var_os("XDG_DATA_HOME").unwrap());
                    assert_eq!(p.runtime_dir, fake_runtime.join("atrium"));
                    assert_eq!(p.data_dir, fake_data.join("atrium"));
                }

                let daemon_exe = Path::new("/opt/atrium/bin/atriumd");
                install_keep_running(daemon_exe).expect("install_keep_running");

                #[cfg(target_os = "macos")]
                {
                    let plist = fake_home.join("Library/LaunchAgents/dev.atrium.daemon.plist");
                    assert!(
                        plist.is_file(),
                        "LaunchAgent plist must be created in temp HOME"
                    );
                    let content = std::fs::read_to_string(&plist).unwrap();
                    assert!(content.contains("<string>dev.atrium.daemon</string>"));
                    assert!(content.contains("<string>/opt/atrium/bin/atriumd</string>"));
                    assert!(content.contains("<key>RunAtLoad</key>"));
                }
                #[cfg(target_os = "linux")]
                {
                    let unit = fake_xdg.join("systemd/user/atriumd.service");
                    let want = fake_xdg.join("systemd/user/default.target.wants/atriumd.service");
                    assert!(
                        unit.is_file(),
                        "systemd unit must be created in temp XDG_CONFIG_HOME"
                    );
                    assert!(want.symlink_metadata().unwrap().file_type().is_symlink());
                }

                remove_keep_running().expect("remove_keep_running");
                // Second remove must be idempotent:
                remove_keep_running().expect("idempotent remove_keep_running");

                #[cfg(target_os = "macos")]
                {
                    let plist = fake_home.join("Library/LaunchAgents/dev.atrium.daemon.plist");
                    assert!(!plist.exists(), "LaunchAgent plist must be removed");
                }
                #[cfg(target_os = "linux")]
                {
                    let unit = fake_xdg.join("systemd/user/atriumd.service");
                    let want = fake_xdg.join("systemd/user/default.target.wants/atriumd.service");
                    assert!(unit.symlink_metadata().is_err());
                    assert!(want.symlink_metadata().is_err());
                }
            }
            other => panic!("unknown subtest {other}"),
        }
        return;
    }

    let tmp = TempDir::new("env");
    let atrium_home = tmp.path().join("custom-atrium-home");
    let status1 = Command::new(std::env::current_exe().unwrap())
        .arg("--exact")
        .arg("default_paths_and_keep_running_service_use_temporary_home_and_xdg_only")
        .arg("--nocapture")
        .arg("--quiet")
        .env("ATRIUM_ENV_ISOLATED_SUBTEST", "atrium-home")
        .env("ATRIUM_HOME", &atrium_home)
        .status()
        .expect("run atrium-home subtest");
    assert!(status1.success());

    let fake_home = tmp.path().join("fake-home");
    let fake_xdg = tmp.path().join("fake-xdg-config");
    let fake_runtime = tmp.path().join("fake-xdg-runtime");
    let fake_data = tmp.path().join("fake-xdg-data");
    std::fs::create_dir_all(&fake_home).unwrap();
    std::fs::create_dir_all(&fake_xdg).unwrap();
    std::fs::create_dir_all(&fake_runtime).unwrap();
    std::fs::create_dir_all(&fake_data).unwrap();

    // Seed sibling user service files in the temporary config dirs and verify
    // `install_keep_running` / `remove_keep_running` never touch them.
    let unrelated_plist = fake_home.join("Library/LaunchAgents/com.user.keepme.plist");
    std::fs::create_dir_all(unrelated_plist.parent().unwrap()).unwrap();
    std::fs::write(&unrelated_plist, "<plist>untouched</plist>").unwrap();

    let unrelated_unit = fake_xdg.join("systemd/user/keepme.service");
    std::fs::create_dir_all(unrelated_unit.parent().unwrap()).unwrap();
    std::fs::write(&unrelated_unit, "[Unit]\nDescription=KeepMe\n").unwrap();

    let real_home = std::env::var_os("HOME").map(PathBuf::from);
    let real_plist_existed_before = real_home.as_ref().is_some_and(|h| {
        h.join("Library/LaunchAgents/dev.atrium.daemon.plist")
            .exists()
    });

    let status2 = Command::new(std::env::current_exe().unwrap())
        .arg("--exact")
        .arg("default_paths_and_keep_running_service_use_temporary_home_and_xdg_only")
        .arg("--nocapture")
        .arg("--quiet")
        .env("ATRIUM_ENV_ISOLATED_SUBTEST", "keep-running")
        .env_remove("ATRIUM_HOME")
        .env("HOME", &fake_home)
        .env("XDG_CONFIG_HOME", &fake_xdg)
        .env("XDG_RUNTIME_DIR", &fake_runtime)
        .env("XDG_DATA_HOME", &fake_data)
        .status()
        .expect("run keep-running subtest");
    assert!(status2.success());

    assert_eq!(
        std::fs::read_to_string(&unrelated_plist).unwrap(),
        "<plist>untouched</plist>"
    );
    assert_eq!(
        std::fs::read_to_string(&unrelated_unit).unwrap(),
        "[Unit]\nDescription=KeepMe\n"
    );

    if let Some(h) = real_home {
        assert_eq!(
            h.join("Library/LaunchAgents/dev.atrium.daemon.plist")
                .exists(),
            real_plist_existed_before,
            "real HOME LaunchAgents must never be touched by tests"
        );
    }
}

/// For what a busy machine may take long to do.
const PATIENCE: Duration = Duration::from_secs(60);

/// A `startup_wait` that no test waits for: longer than [`PATIENCE`].
const FOREVER: Duration = Duration::from_secs(600);

/// How long a call that must go on waiting is watched. A slow machine can
/// only hide a wrong answer here, never make a right one fail.
const WATCHED: Duration = Duration::from_millis(200);

/// The most questions for a daemon that comes up during a start. The system
/// changes its socket file once more while `bind` runs, so two are right, and
/// one is to spare. A question at every poll makes well over ten in
/// [`WATCHED`].
const FEW: usize = 3;

/// Not a test by itself: the process that [`Start`] runs as the daemon. It
/// does what the test tells it, one byte at a time, and goes with the test.
#[test]
fn scripted_daemon() {
    use std::io::Read;
    let Some(folder) = std::env::var_os("ATRIUM_SCRIPTED_DAEMON").map(PathBuf::from) else {
        return;
    };
    let mut orders = UnixStream::connect(folder.join("orders")).expect("connect to the test");
    let mut listener = None;
    let mut order = [0];
    while orders.read_exact(&mut order).is_ok() {
        match order[0] {
            b'l' => {
                let socket = folder.join("daemon.sock");
                let _ = std::fs::remove_file(&socket);
                listener = Some(UnixListener::bind(&socket).expect("bind"));
            }
            b'f' => {
                eprintln!("atriumd: refused: bad runtime dir");
                std::process::exit(1);
            }
            other => panic!("unknown order {other}"),
        }
    }
    drop(listener);
    std::process::exit(0);
}

/// The next connection. Leaves `listener` non-blocking.
fn accept(listener: &UnixListener) -> UnixStream {
    listener.set_nonblocking(true).unwrap();
    let began = Instant::now();
    loop {
        match listener.accept() {
            Ok((stream, _)) => return stream,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(e) => panic!("accept: {e}"),
        }
        assert!(began.elapsed() < PATIENCE, "nobody connected");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// A call of `spawn_detached_wait` in a thread, and the daemon it started.
struct Start {
    orders: UnixStream,
    /// With how long the call took.
    answer: Receiver<(std::io::Result<u32>, Duration)>,
}

impl Start {
    /// Returns once the daemon runs and waits for orders.
    fn new(folder: &Path, startup_wait: Duration) -> Self {
        let listener = UnixListener::bind(folder.join("orders")).expect("bind orders");
        let (send, answer) = channel();
        let args = [
            format!("ATRIUM_SCRIPTED_DAEMON={}", folder.display()),
            std::env::current_exe().unwrap().display().to_string(),
            "--exact".into(),
            "scripted_daemon".into(),
            "--nocapture".into(),
        ];
        let folder = folder.to_path_buf();
        std::thread::spawn(move || {
            let began = Instant::now();
            let answer = spawn_detached_wait(
                Path::new("env"),
                &args,
                &folder.join("daemon.log"),
                &folder.join("daemon.sock"),
                startup_wait,
            );
            let _ = send.send((answer, began.elapsed()));
        });
        Self {
            orders: accept(&listener),
            answer,
        }
    }

    fn order(&mut self, order: u8) {
        std::io::Write::write_all(&mut self.orders, &[order]).expect("the daemon runs");
    }

    fn still_waits(&self, when: &str) {
        if let Ok((answer, _)) = self.answer.recv_timeout(WATCHED) {
            panic!("{when}: answered {answer:?} for a daemon that isn't ready");
        }
    }

    fn answer(&self) -> (std::io::Result<u32>, Duration) {
        self.answer.recv_timeout(PATIENCE).expect("an answer")
    }
}

/// What a daemon that crashed leaves behind.
fn leave_socket_file(socket: &Path) {
    drop(UnixListener::bind(socket).expect("bind the old socket"));
    assert!(socket.exists());
}

/// #82: the old file says nothing about the new daemon, whether it stays or a
/// daemon that is ending removes it meanwhile.
#[test]
fn an_old_socket_file_is_not_the_new_daemon_being_ready() {
    for removed in [false, true] {
        for fails in [false, true] {
            let case = format!("removed: {removed}, fails: {fails}");
            let tmp = TempDir::new("old-socket");
            let socket = tmp.path().join("daemon.sock");
            leave_socket_file(&socket);
            let mut start = Start::new(tmp.path(), FOREVER);
            start.still_waits(&case);
            if removed {
                std::fs::remove_file(&socket).unwrap();
                start.still_waits(&case);
            }
            if fails {
                start.order(b'f');
                let error = start.answer().0.expect_err(&case).to_string();
                assert!(
                    error.contains("refused: bad runtime dir"),
                    "{case}: {error}"
                );
                assert_eq!(socket.exists(), !removed, "{case}");
            } else {
                start.order(b'l');
                start.answer().0.expect(&case);
                UnixStream::connect(&socket).expect("the new daemon listens");
            }
        }
    }
}

/// #82: a daemon that lives and doesn't listen in time is no error, and the
/// old file doesn't cut the wait short.
#[test]
fn a_daemon_that_never_listens_is_waited_for_despite_an_old_socket_file() {
    let tmp = TempDir::new("never-listens");
    leave_socket_file(&tmp.path().join("daemon.sock"));
    let startup_wait = Duration::from_millis(300);
    let start = Start::new(tmp.path(), startup_wait);
    let (answer, took) = start.answer();
    answer.expect("it is alive");
    assert!(took >= startup_wait, "answered after {took:?}");
}

/// #82: another daemon may listen while the new one starts. It isn't the new
/// one. One that was there before is never asked who it is, since it may be
/// full; one that comes up meanwhile isn't asked at every poll.
#[test]
fn a_socket_of_another_daemon_is_not_the_new_one_being_ready() {
    let tmp = TempDir::new("other-daemon");
    let socket = tmp.path().join("daemon.sock");
    let before = UnixListener::bind(&socket).expect("bind the daemon from before");
    before.set_nonblocking(true).unwrap();
    let mut start = Start::new(tmp.path(), FOREVER);
    start.still_waits("a daemon from before listens");
    // Strict: its file was finished before the start, and is still there.
    assert!(before.accept().is_err(), "the one from before was asked");

    drop(before);
    std::fs::remove_file(&socket).unwrap();
    let during = UnixListener::bind(&socket).expect("bind the daemon that comes up");
    // Kept open: macOS names nobody once this end has closed.
    let _asked = accept(&during);
    start.still_waits("a daemon that came up listens");
    let asked = 1 + std::iter::from_fn(|| during.accept().ok()).count();
    assert!(asked <= FEW, "asked {asked} times");

    // It ends, and the new one takes its place.
    drop(during);
    start.still_waits("the other daemon has ended");
    start.order(b'l');
    start.answer().0.expect("the new daemon listens");
}

/// #82: a full daemon closes a connection at once, and macOS then doesn't say
/// whose it was. It isn't asked at every poll all the same. The system may
/// still be quick enough to name it, so this takes several rounds.
#[test]
fn another_daemon_that_closes_at_once_is_not_asked_at_every_poll() {
    let tmp = TempDir::new("closes-at-once");
    let socket = tmp.path().join("daemon.sock");
    let mut start = Start::new(tmp.path(), FOREVER);
    for round in 0..5 {
        let _ = std::fs::remove_file(&socket);
        let other = UnixListener::bind(&socket).expect("bind the other daemon");
        other.set_nonblocking(true).unwrap();
        let began = Instant::now();
        let mut asked = 0;
        let mut first: Option<Instant> = None;
        // Without a sleep, to close every one before its name is asked: one
        // that waits to be accepted has a name.
        while first.is_none_or(|first| first.elapsed() < WATCHED) {
            if other.accept().is_ok() {
                asked += 1;
                first.get_or_insert_with(Instant::now);
            }
            assert!(
                first.is_some() || began.elapsed() < PATIENCE,
                "round {round}: never asked"
            );
            std::thread::yield_now();
        }
        assert!(asked <= FEW, "round {round}: asked {asked} times");
    }
    start.order(b'l');
    start.answer().0.expect("the new daemon listens");
}

#[test]
fn spawn_detached_wait_returns_stderr_on_early_exit_and_pipes_when_log_unopenable() {
    let tmp = TempDir::new("detached-wait");
    let log = tmp.path().join("logs/daemon.log");
    let ready = tmp.path().join("ready.sock");

    // 1. Log opens normally, process writes stderr and exits within startup_wait.
    let err = spawn_detached_wait(
        Path::new("/bin/sh"),
        &[
            "-c".to_string(),
            "echo 'refused: bad runtime dir' >&2; exit 1".to_string(),
        ],
        &log,
        &ready,
        Duration::from_secs(2),
    )
    .expect_err("early exit must return Err");
    assert!(
        err.to_string().contains("refused: bad runtime dir"),
        "expected stderr in error, got: {err}"
    );

    // 2. Log cannot be opened (symlink), process writes stderr and exits -> captured via pipe.
    let sym_log = tmp.path().join("sym.log");
    std::os::unix::fs::symlink(&log, &sym_log).unwrap();
    let err_pipe = spawn_detached_wait(
        Path::new("/bin/sh"),
        &[
            "-c".to_string(),
            "echo 'piped refusal reason' >&2; exit 1".to_string(),
        ],
        &sym_log,
        &ready,
        Duration::from_secs(2),
    )
    .expect_err("unopenable log with early exit must return piped stderr");
    assert!(
        err_pipe.to_string().contains("piped refusal reason"),
        "expected piped stderr in error, got: {err_pipe}"
    );

    // 3. Log cannot be opened AND process stays alive -> killed and log error returned.
    let err_alive = spawn_detached_wait(
        Path::new("/bin/sh"),
        &["-c".to_string(), "sleep 30".to_string()],
        &sym_log,
        &ready,
        Duration::from_millis(80),
    )
    .expect_err("unopenable log with live process must fail");
    let msg = err_alive.to_string();
    assert!(
        msg.contains("started") && msg.contains("stopped") && msg.contains("symlink"),
        "expected started-then-stopped log-open error, got: {msg}"
    );
}
