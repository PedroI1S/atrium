//! M2 stage 1 test stubs (contract `docs/contracts/m2-stage1.md`): atrium-host peer: S16 (Linux and macOS).
//!
//! The orchestrator wrote these stubs; their bodies are M2S1-09's, which
//! un-ignores each one as it implements it (contract §8). On macOS they
//! are M2S1-18's, except the interim rule's (D-245).

use atrium_host::peer::{DaemonInstall, daemon_check_active, verify_daemon_peer};
use std::{
    fs,
    io::Read,
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::Duration,
};
use tokio::net::{UnixListener, UnixStream};

const COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";

fn chmod(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let path = PathBuf::from(format!(
            "/tmp/s16-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
        fs::write(path.join(".atrium-install-root"), b"").unwrap();
        Self(path)
    }
    fn dev(&self) -> DaemonInstall {
        DaemonInstall::Dev {
            dir: self.0.join("dev"),
        }
    }
    fn stable(&self) -> DaemonInstall {
        DaemonInstall::Stable {
            root: self.0.clone(),
        }
    }
    async fn peer(&self, dir: &str, name: &str) -> Peer {
        let dir = self.0.join(dir);
        fs::create_dir_all(&dir).unwrap();
        chmod(&dir, 0o755);
        let exe = dir.join(name);

        let sock = dir.join("s");
        let listener = UnixListener::bind(&sock).unwrap();
        // No concurrent fork may inherit the copy's writable descriptor
        // before exec, even briefly (ETXTBSY).
        static LAUNCH: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let mut child = {
            let _guard = LAUNCH.lock().unwrap();
            fs::copy(std::env::current_exe().unwrap(), &exe).unwrap();
            chmod(&exe, 0o755);
            Command::new(&exe)
                .args(["--exact", "daemon_fixture"])
                .env_clear()
                .env("S16_SOCKET", sock)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .spawn()
                .unwrap()
        };
        let Ok(Ok((stream, _))) =
            tokio::time::timeout(Duration::from_secs(5), listener.accept()).await
        else {
            stop(&mut child);
            panic!("fixture never connected");
        };
        Peer { child, exe, stream }
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn daemon_fixture() {
    if let Some(socket) = std::env::var_os("S16_SOCKET") {
        let stream = std::os::unix::net::UnixStream::connect(socket).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(20)))
            .unwrap();
        let _ = (&stream).read_exact(&mut [0]);
    }
}

fn stop(child: &mut Child) {
    let _ = child.kill();
    let until = std::time::Instant::now() + Duration::from_secs(5);
    while child.try_wait().unwrap().is_none() {
        assert!(std::time::Instant::now() < until, "fixture did not exit");
        std::thread::sleep(Duration::from_millis(2));
    }
}

struct Peer {
    child: Child,
    exe: PathBuf,
    stream: UnixStream,
}
impl Peer {
    fn alive(&mut self) {
        assert!(self.child.try_wait().unwrap().is_none());
    }
    fn refused(&mut self, install: &DaemonInstall) {
        assert!(verify_daemon_peer(&self.stream, install).is_err());
        self.alive();
    }
    fn exit(&mut self) {
        stop(&mut self.child);
    }
}
impl Drop for Peer {
    fn drop(&mut self) {
        self.exit();
    }
}

/// S16.
#[tokio::test]
#[cfg_attr(target_os = "macos", ignore = "M2S1-18")]
async fn s16_sibling_daemon_is_accepted() {
    let f = Fixture::new();
    let mut peer = f.peer("dev", "atriumd").await;
    let verified = verify_daemon_peer(&peer.stream, &f.dev()).unwrap();
    assert!(daemon_check_active());
    assert_eq!(verified.pid, peer.child.id());
    assert_eq!(verified.executable, peer.exe);
    assert_eq!(
        verified.identity,
        atrium_host::supervise::identify(verified.pid)
            .unwrap()
            .unwrap()
    );
    peer.alive();
}

/// S16.
#[tokio::test]
#[cfg_attr(target_os = "macos", ignore = "M2S1-18")]
async fn s16_older_stable_daemon_in_another_commit_folder_is_accepted() {
    let f = Fixture::new();
    let peer = f.peer(COMMIT, "atriumd").await;
    assert_eq!(
        verify_daemon_peer(&peer.stream, &f.stable()).unwrap().pid,
        peer.child.id()
    );
    assert!(verify_daemon_peer(&peer.stream, &f.dev()).is_err());
}

/// S16: a copy outside the root and `<stable root>/foo/atriumd`; nothing killed.
#[tokio::test]
#[cfg_attr(target_os = "macos", ignore = "M2S1-18")]
async fn s16_copy_outside_root_and_wrong_shape_are_refused() {
    let f = Fixture::new();
    for dir in [
        "foo",
        "1234",
        "deadbeefdeadbeefdeadbeefdeadbeefdeadbeeg",
        "foo/bar",
    ] {
        f.peer(dir, "atriumd").await.refused(&f.stable());
    }
    let other = Fixture::new();
    other.peer(COMMIT, "atriumd").await.refused(&f.stable());
    f.peer("dev", "atriumd (deleted)").await.refused(&f.dev());
}

/// S16.
#[tokio::test]
#[cfg_attr(target_os = "macos", ignore = "M2S1-18")]
async fn s16_group_writable_root_is_refused() {
    let f = Fixture::new();
    let mut peer = f.peer(COMMIT, "atriumd").await;
    for dir in [f.0.join(COMMIT), f.0.clone()] {
        chmod(&dir, 0o775);
        peer.refused(&f.stable());
        chmod(&dir, 0o755);
    }
}

/// S16: group-writable, world-writable and foreign-owned `atriumd` in an otherwise valid tree.
#[tokio::test]
#[cfg_attr(target_os = "macos", ignore = "M2S1-18")]
async fn s16_writable_or_foreign_executable_is_refused() {
    let f = Fixture::new();
    let mut peer = f.peer("dev", "atriumd").await;
    for mode in [0o775, 0o757] {
        chmod(&peer.exe, mode);
        peer.refused(&f.dev());
    }
    // Root can chown a real file. The owner predicate is also tested
    // with a foreign uid in peer.rs on unprivileged runners.
    if std::os::unix::fs::MetadataExt::uid(&fs::metadata(&peer.exe).unwrap()) == 0 {
        chmod(&peer.exe, 0o755);
        std::os::unix::fs::chown(&peer.exe, Some(65534), None).unwrap();
        peer.refused(&f.dev());
    }
}

/// S16: accepted on Linux (` (deleted)`), refused on macOS.
#[tokio::test]
#[cfg_attr(target_os = "macos", ignore = "M2S1-18")]
async fn s16_rebuilt_dev_daemon() {
    for mode in [0o755, 0o775] {
        let f = Fixture::new();
        let mut peer = f.peer("dev", "atriumd").await;
        chmod(&peer.exe, mode);
        fs::remove_file(&peer.exe).unwrap();
        fs::write(&peer.exe, b"replacement").unwrap();
        chmod(&peer.exe, 0o755);
        let check = verify_daemon_peer(&peer.stream, &f.dev());
        if cfg!(target_os = "linux") && mode == 0o755 {
            assert_eq!(check.unwrap().identity.executable, peer.exe);
        } else {
            assert!(check.is_err());
        }
        peer.alive();
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn s16_rebuild_can_leave_a_hard_link_to_the_old_binary() {
    let f = Fixture::new();
    let peer = f.peer("dev", "atriumd").await;
    fs::hard_link(&peer.exe, f.0.join("old-build")).unwrap();
    fs::remove_file(&peer.exe).unwrap();
    fs::write(&peer.exe, b"replacement").unwrap();
    let verified = verify_daemon_peer(&peer.stream, &f.dev()).unwrap();
    assert_eq!(verified.identity.executable, peer.exe);
}

/// S16: pid reused between accept and inspection.
#[tokio::test]
#[cfg_attr(target_os = "macos", ignore = "M2S1-18")]
async fn s16_peer_exiting_before_inspection_is_refused() {
    let f = Fixture::new();
    let mut peer = f.peer("dev", "atriumd").await;
    peer.exit();
    assert!(verify_daemon_peer(&peer.stream, &f.dev()).is_err());
}

/// S16 (macOS): steps 2 and 6 bracket the bare-pid inspections.
#[cfg(target_os = "macos")]
#[test]
#[ignore = "M2S1-18"]
fn s16_macos_pid_reuse_between_security_lookup_and_region_is_refused() {
    unimplemented!("M2S1-18")
}

/// S16 (macOS).
#[cfg(target_os = "macos")]
#[test]
#[ignore = "M2S1-18"]
fn s16_macos_missing_or_wrong_region_is_refused() {
    unimplemented!("M2S1-18")
}

/// S16: `pidfd_send_signal` after exit and pid reuse gives `ESRCH`; the reused process is untouched.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn s16_linux_signal_after_exit_is_esrch() {
    let f = Fixture::new();
    let mut peer = f.peer("dev", "atriumd").await;
    let mut verified = verify_daemon_peer(&peer.stream, &f.dev()).unwrap();
    verified.signal(0).unwrap();
    peer.exit();
    let mut other = f.peer("other", "atriumd").await;
    // Substitute a live numeric pid to model reuse. Only the original pidfd may be used.
    verified.pid = other.child.id();
    verified.identity.pid = verified.pid;
    assert_eq!(
        verified.signal(libc::SIGTERM).unwrap_err().raw_os_error(),
        Some(libc::ESRCH)
    );
    other.alive();
}

/// S16, the interim rule: `Unsupported` and nothing else. Removed by M2S1-18.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn s16_interim_macos_check_is_unsupported() {
    assert!(!daemon_check_active());
    let (a, _b) = UnixStream::pair().unwrap();
    assert!(matches!(
        verify_daemon_peer(&a, &Fixture::new().dev()),
        Err(atrium_host::peer::PeerError::Unsupported)
    ));
}
