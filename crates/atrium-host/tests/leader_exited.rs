//! #63: a process that lives on in ever new threads after its first one exited.
//!
//! In a file of its own, so that Cargo runs it by itself: the helper uses up
//! thousands of pids a second, and `wait_group_exited`, which the tests in
//! `supervise.rs` wait for, can't end while new pids keep being given out.
#![cfg(target_os = "linux")]

use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use atrium_host::supervise::{ProcessIdentity, identify};

/// Its main thread exits as soon as it has started another. From then on it is
/// one thread at a time that starts the next and ends, for a minute at least if
/// nobody kills it.
///
/// `exit(2)` (not `exit_group`) ends only the calling thread; `pthread_exit`
/// would unwind through Rust's `main` and abort the process.
const RELAY_HELPER: &str = r#"
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

unsafe extern "C" {
    fn syscall(number: i64, ...) -> i64;
}

#[cfg(target_arch = "x86_64")]
const SYS_EXIT: i64 = 60;
#[cfg(target_arch = "aarch64")]
const SYS_EXIT: i64 = 93;

static LEFT: AtomicU32 = AtomicU32::new(600_000);

fn relay() {
    std::thread::sleep(Duration::from_micros(100));
    if LEFT.fetch_sub(1, Ordering::Relaxed) > 1 {
        std::thread::spawn(relay);
    }
}

fn main() {
    std::thread::spawn(relay);
    // SAFETY: `exit(2)` ends the calling (main) thread only; the relay keeps
    // the process alive.
    unsafe { syscall(SYS_EXIT, 0i64) };
}
"#;

/// A folder of its own, deleted at the end.
struct Dir(PathBuf);

impl Dir {
    fn new() -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("atrium-relay-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn compile_helper(dir: &Path) -> PathBuf {
    let src = dir.join("relay.rs");
    let bin = dir.join("relay");
    std::fs::write(&src, RELAY_HELPER).expect("write helper source");
    let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
    let status = Command::new(rustc)
        .arg("--edition=2024")
        .arg(&src)
        .arg("-o")
        .arg(&bin)
        .status()
        .expect("invoke rustc");
    assert!(status.success(), "rustc failed compiling the helper");
    std::fs::canonicalize(bin).unwrap()
}

/// A running helper, the leader of its own group. Killed and reaped at the end,
/// and by nothing else, so its pid stays its own until then.
struct Relay(Child);

impl Relay {
    fn start(helper: &Path) -> Self {
        let child = Command::new(helper).process_group(0).spawn();
        Self(child.expect("spawn helper"))
    }

    /// The state letter of the leader and the number of threads of the process,
    /// from `/proc/<pid>/stat` (fields 3 and 20).
    fn leader(&self) -> (char, u32) {
        let text = std::fs::read_to_string(format!("/proc/{}/stat", self.0.id())).expect("stat");
        let (_, fields) = text.rsplit_once(')').expect("a name");
        let mut fields = fields.split_whitespace();
        let state = fields.next().and_then(|state| state.chars().next());
        let threads = fields.nth(16).and_then(|threads| threads.parse().ok());
        (state.expect("a state"), threads.expect("a thread count"))
    }

    /// Asks who this is. The process lives, so `identify` may only say that, or
    /// "try again" (`None` here): neither "no process" nor another error.
    fn look(&self) -> Option<ProcessIdentity> {
        let pid = self.0.id();
        match identify(pid) {
            Ok(Some(live)) => {
                assert_eq!((live.pid, live.pgid), (pid, pid));
                Some(live)
            }
            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => None,
            wrong => panic!("{wrong:?} for a process with {:?}", self.leader()),
        }
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        let pid = i32::try_from(self.0.id()).expect("pid fits i32");
        // SAFETY: `kill` has no memory-safety preconditions. The leader is this
        // test's own unreaped child, so the group id is still its own.
        unsafe { libc::kill(-pid, libc::SIGKILL) };
        let _ = self.0.wait();
    }
}

/// The leader exits just after the first thread started, and the thread that is
/// asked in its place may have ended by then. No look says that the process
/// isn't there.
#[test]
fn a_process_that_lives_on_in_new_threads_is_never_missing() {
    const PROCESSES: usize = 20;
    const LOOKS: usize = 200;
    let dir = Dir::new();
    let helper = compile_helper(&dir.0);
    for _ in 0..PROCESSES {
        let relay = Relay::start(&helper);

        // While the helper starts and its leader exits.
        let deadline = Instant::now() + Duration::from_secs(10);
        while relay.leader().0 != 'Z' {
            assert!(Instant::now() < deadline, "the leader never showed Z");
            relay.look();
        }

        // Now only the other threads can say what the process runs.
        let mut identified = 0;
        for _ in 0..LOOKS {
            if let Some(live) = relay.look() {
                assert_eq!(live.executable, helper);
                identified += 1;
            }
        }
        // A leader that has exited stays `Z`, and a process without threads gets
        // no new ones: so both held during all the looks.
        let (state, threads) = relay.leader();
        assert_eq!(state, 'Z');
        assert!(threads > 1, "the relay ended: {threads} thread");
        assert!(identified > LOOKS / 2, "{identified} of {LOOKS}");
    }
}
