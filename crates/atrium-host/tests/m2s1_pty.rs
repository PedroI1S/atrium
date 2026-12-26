//! M2 stage 1 tests (contract `docs/contracts/m2-stage1.md`): atrium-host pty: S10, S13 and M2S1-04's requirements, on Linux and macOS.
//!
//! Every shell runs with a temporary folder as its `HOME` and with only the
//! environment given here, so no test reads the user's shell configuration.

use std::ffi::OsString;
use std::io::{BufRead, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

#[cfg(target_os = "linux")]
use atrium_host::pty::login_shell;
use atrium_host::pty::{Pty, PtyReader, PtySpec, PtyWriter, kill_recorded_session};
use atrium_host::supervise::{LeaderExit, ProcessIdentity, identify};
use atrium_protocol::thread::Cleanup;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// Generous: only a hang reaches it.
const LONG: Duration = Duration::from_secs(20);

// --- Processes ------------------------------------------------------------

fn raw(pid: u32) -> i32 {
    let raw = i32::try_from(pid).expect("pid fits i32");
    assert!(raw > 1, "never signal pid {raw}");
    raw
}

fn pid_exists(pid: u32) -> bool {
    // SAFETY: signal 0 only checks that the process exists.
    let rc = unsafe { libc::kill(raw(pid), 0) };
    rc == 0 || std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
}

fn session_of(pid: u32) -> Option<u32> {
    // SAFETY: `getsid` only reads kernel state.
    let sid = unsafe { libc::getsid(raw(pid)) };
    u32::try_from(sid).ok()
}

#[cfg(target_os = "linux")]
fn all_pids() -> Vec<u32> {
    std::fs::read_dir("/proc")
        .expect("read /proc")
        .filter_map(|entry| entry.ok()?.file_name().to_str()?.parse().ok())
        .collect()
}

#[cfg(target_os = "macos")]
fn all_pids() -> Vec<u32> {
    let mut pids = vec![0i32; 16 * 1024];
    let bytes = i32::try_from(std::mem::size_of_val(pids.as_slice())).unwrap();
    // SAFETY: the kernel writes at most `bytes` bytes into `pids`.
    let count = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), bytes) };
    pids.truncate(usize::try_from(count).expect("proc_listallpids"));
    pids.into_iter()
        .filter_map(|pid| u32::try_from(pid).ok())
        .collect()
}

/// The running processes of session `sid`, from the kernel's session ids and
/// not from the code under test.
fn live_members(sid: u32) -> Vec<u32> {
    all_pids()
        .into_iter()
        .filter(|pid| *pid > 1 && session_of(*pid) == Some(sid))
        .filter(|pid| matches!(identify(*pid), Ok(Some(_))))
        .collect()
}

fn describe_pids(pids: &[u32]) -> String {
    if pids.is_empty() {
        return "none".to_owned();
    }
    let list = pids
        .iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(",");
    let Ok(out) = Command::new("ps")
        .args(["-o", "pid=,ppid=,pgid=,stat=,comm=", "-p", &list])
        .output()
    else {
        return format!("pids={pids:?}");
    };
    let text = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    if text.is_empty() {
        format!("pids={pids:?} (not in ps)")
    } else {
        text
    }
}

/// Waits until session `sid` has `count` running processes and returns them.
async fn wait_for_members(sid: u32, count: usize) -> Vec<u32> {
    let deadline = Instant::now() + LONG;
    loop {
        let members = live_members(sid);
        if members.len() == count {
            return members;
        }
        assert!(
            Instant::now() < deadline,
            "session {sid} has {} members ({members:?}), expected {count}; ps:\n{}",
            members.len(),
            describe_pids(&members)
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn is_stopped(pid: u32) -> bool {
    let out = Command::new("ps")
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .output()
        .expect("run ps");
    String::from_utf8_lossy(&out.stdout).trim().starts_with('T')
}

async fn wait_until_stopped(pid: u32) {
    let deadline = Instant::now() + LONG;
    while !is_stopped(pid) {
        assert!(
            Instant::now() < deadline,
            "pid {pid} did not enter stopped state; ps:\n{}",
            describe_pids(&[pid])
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// macOS doesn't list a killed process that its new parent hasn't reaped, so
/// a verified close may precede its disappearance by a moment there.
fn assert_all_gone(pids: &[u32]) {
    let deadline = Instant::now()
        + if cfg!(target_os = "macos") {
            Duration::from_secs(2)
        } else {
            Duration::ZERO
        };
    for pid in pids {
        while pid_exists(*pid) {
            assert!(Instant::now() < deadline, "pid {pid} survived");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

/// `SIGKILL`s processes a test leaves outside any terminal, also when it fails.
/// It may hold the folder of a terminal that the test doesn't hold, which goes
/// after the kill.
struct KillOnDrop(
    Vec<ProcessIdentity>,
    #[allow(dead_code, reason = "held only to be dropped")] Option<Home>,
);

impl KillOnDrop {
    fn pids(pids: &[u32]) -> Self {
        Self(
            pids.iter()
                .filter_map(|pid| identify(*pid).ok().flatten())
                .collect(),
            None,
        )
    }
}

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        for identity in &self.0 {
            // Not the executable: a job may not have run its program yet when
            // the guard was made.
            if matches!(identify(identity.pid), Ok(Some(live)) if live.start_time == identity.start_time)
            {
                // SAFETY: a process this test started, recognised by its
                // start time just above.
                unsafe { libc::kill(raw(identity.pid), libc::SIGKILL) };
            }
        }
    }
}

/// Imitates a build: 8 threads that start one process after another. Dropping it
/// stops them and waits until they have ended, also when the test fails.
struct Build {
    stop: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
}

impl Build {
    fn start() -> Self {
        // Made first, so that the threads end even if a later one can't start.
        let mut build = Self {
            stop: Arc::new(AtomicBool::new(false)),
            threads: Vec::new(),
        };
        for _ in 0..8 {
            let stop = Arc::clone(&build.stop);
            build.threads.push(std::thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    let _ = Command::new("true").status();
                }
            }));
        }
        build
    }
}

impl Drop for Build {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let mut panicked = false;
        for thread in self.threads.drain(..) {
            panicked |= thread.join().is_err();
        }
        // A second panic would abort the run and hide the test's own failure.
        if !std::thread::panicking() {
            assert!(!panicked, "a thread of the build panicked");
        }
    }
}

// --- Terminals ------------------------------------------------------------

/// How long a [`Home`] waits for its terminal's processes to end.
const HOME_WAIT: Duration = Duration::from_secs(10);

/// A fresh folder for one test, used as the shell's `HOME` and folder. The
/// folder is removed when this is dropped, after the processes of the terminal
/// it was given to (see `sid`) have ended, also when the test fails.
struct Home {
    dir: PathBuf,
    /// Made by this test, and so removed. Not the daemon helper's, which
    /// borrows the folder of the test that started it.
    owned: bool,
    /// The session whose processes use the folder.
    sid: Option<u32>,
}

impl Home {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        Self::new_in(Path::new(env!("CARGO_TARGET_TMPDIR")), &NEXT)
    }

    /// Makes `pty-<pid>-<n>` in `parent`, for the next `n` that isn't taken
    /// (by a folder, a file or a link): only a folder made here is removed.
    fn new_in(parent: &Path, next: &AtomicU32) -> Self {
        std::fs::create_dir_all(parent).expect("create the temp folder");
        let parent = std::fs::canonicalize(parent).expect("canonical temp folder");
        loop {
            let dir = parent.join(format!(
                "pty-{}-{}",
                std::process::id(),
                next.fetch_add(1, Ordering::Relaxed)
            ));
            match std::fs::create_dir(&dir) {
                Ok(()) => {
                    return Self {
                        dir,
                        owned: true,
                        sid: None,
                    };
                }
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(err) => panic!("create temp home {}: {err}", dir.display()),
            }
        }
    }

    /// A folder somebody else made and removes.
    fn borrowed(dir: PathBuf) -> Self {
        Self {
            dir,
            owned: false,
            sid: None,
        }
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        if !self.owned {
            return;
        }
        if let Some(sid) = self.sid {
            let deadline = Instant::now() + HOME_WAIT;
            while !live_members(sid).is_empty() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// A [`PtySpec`] that owns its home folder.
struct Spec {
    spec: PtySpec,
    home: Home,
}

impl std::ops::Deref for Spec {
    type Target = PtySpec;
    fn deref(&self) -> &PtySpec {
        &self.spec
    }
}

impl std::ops::DerefMut for Spec {
    fn deref_mut(&mut self) -> &mut PtySpec {
        &mut self.spec
    }
}

fn spec(program: &str, args: &[&str]) -> Spec {
    spec_in(Home::new(), program, args)
}

fn spec_in(home: Home, program: &str, args: &[&str]) -> Spec {
    let dir = home.dir.clone();
    let env = [
        ("PATH", OsString::from("/usr/bin:/bin:/usr/sbin:/sbin")),
        ("HOME", dir.clone().into_os_string()),
        ("TERM", OsString::from("dumb")),
        ("PS1", OsString::from("$ ")),
    ];
    let spec = PtySpec {
        program: PathBuf::from(program),
        args: args.iter().map(OsString::from).collect(),
        cwd: dir,
        env: env.map(|(k, v)| (OsString::from(k), v)).to_vec(),
        cols: 80,
        rows: 24,
    };
    Spec { spec, home }
}

const INTERACTIVE_PROMPT: &str = "ATRIUM_PS1> ";

/// Interactive `/bin/bash` spec with stable job control, no startup files,
/// history expansion disabled, and an unambiguous startup prompt marker.
fn interactive_bash_spec() -> Spec {
    let mut spec = spec("/bin/bash", &["--noprofile", "--norc", "+H", "-i"]);
    for (key, value) in &mut spec.env {
        if key == "PS1" {
            *value = OsString::from(INTERACTIVE_PROMPT);
        }
    }
    // Silence macOS's interactive bash deprecation notice.
    spec.env.push((
        OsString::from("BASH_SILENCE_DEPRECATION_WARNING"),
        OsString::from("1"),
    ));
    spec
}

struct Terminal {
    pty: Pty,
    reader: PtyReader,
    writer: PtyWriter,
    /// Everything read so far.
    output: String,
    /// Last, so that it goes after the terminal's processes.
    _home: Home,
}

impl Terminal {
    fn open(spec: Spec) -> Self {
        let Spec { spec, mut home } = spec;
        let (pty, reader, writer) = Pty::spawn(spec).expect("spawn terminal");
        home.sid = Some(pty.identity.pid);
        Self {
            pty,
            reader,
            writer,
            output: String::new(),
            _home: home,
        }
    }

    fn sid(&self) -> u32 {
        self.pty.identity.pid
    }

    async fn type_line(&mut self, line: &str) {
        self.writer
            .write_all(format!("{line}\n").as_bytes())
            .await
            .expect("type");
    }

    async fn read_until_prompt(&mut self, after: usize) {
        let found = tokio::time::timeout(LONG, async {
            loop {
                if self.output[after..].contains(INTERACTIVE_PROMPT) {
                    return;
                }
                let mut chunk = [0u8; 4096];
                let n = self.reader.read(&mut chunk).await.expect("read");
                assert!(
                    n > 0,
                    "end of file before {INTERACTIVE_PROMPT:?}: {:?}",
                    self.output
                );
                self.output.push_str(&String::from_utf8_lossy(&chunk[..n]));
            }
        })
        .await;
        if found.is_err() {
            panic!(
                "no {INTERACTIVE_PROMPT:?} in the terminal's output (captured {:?})",
                self.output
            );
        }
    }

    async fn run_interactive(&mut self, line: &str) {
        let after = self.output.len();
        self.type_line(line).await;
        self.read_until_prompt(after).await;
    }

    async fn wait_until_stopped(&self, pid: u32) {
        let deadline = Instant::now() + LONG;
        while !is_stopped(pid) {
            assert!(
                Instant::now() < deadline,
                "pid {pid} did not enter stopped state; output={:?}; ps:\n{}",
                self.output,
                describe_pids(&[pid])
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    /// Reads until the output contains `marker` and returns the rest of that
    /// line. A typed marker is split with quotes, so that the terminal's echo
    /// of the command isn't taken for its output.
    async fn read_line_after(&mut self, marker: &str) -> String {
        let found = tokio::time::timeout(LONG, async {
            loop {
                if let Some(at) = self.output.find(marker) {
                    let rest = &self.output[at + marker.len()..];
                    if let Some(end) = rest.find('\n') {
                        return rest[..end].trim().to_owned();
                    }
                }
                let mut chunk = [0u8; 4096];
                let n = self.reader.read(&mut chunk).await.expect("read");
                assert!(n > 0, "end of file before {marker:?}: {:?}", self.output);
                self.output.push_str(&String::from_utf8_lossy(&chunk[..n]));
            }
        })
        .await;
        found.unwrap_or_else(|_| {
            panic!(
                "no {marker:?} in the terminal's output (captured {:?})",
                self.output
            )
        })
    }

    async fn read_pid_after(&mut self, marker: &str) -> u32 {
        let line = self.read_line_after(marker).await;
        line.parse()
            .unwrap_or_else(|_| panic!("{marker} isn't followed by a pid: {line:?}"))
    }

    async fn read_to_end(&mut self) -> String {
        let mut rest = Vec::new();
        tokio::time::timeout(LONG, self.reader.read_to_end(&mut rest))
            .await
            .expect("end of file")
            .expect("read");
        self.output.push_str(&String::from_utf8_lossy(&rest));
        self.output.clone()
    }

    /// Starts a background job, a stopped job, a background pipeline of three
    /// and a job that ignores `SIGHUP`: 6 processes. Returns (stopped,
    /// ignoring).
    async fn start_background_jobs(&mut self) -> (u32, u32) {
        // Wait for the interactive shell's startup prompt before typing, then
        // synchronize on each prompt so commands never race readline or echo.
        self.read_until_prompt(0).await;
        self.run_interactive("sleep 600 &").await;
        // Stop the job from inside its own child shell rather than racing a
        // parent `kill -STOP` against `exec` on macOS.
        self.run_interactive("/bin/sh -c 'kill -s STOP \"$$\"; exec sleep 600' &")
            .await;
        self.run_interactive("stopped=$!").await;
        self.run_interactive("echo STOP''PED:$stopped").await;
        let stopped = self.read_pid_after("STOPPED:").await;
        self.wait_until_stopped(stopped).await;
        self.run_interactive("sleep 600 | sleep 600 | sleep 600 &")
            .await;
        // Install the HUP trap inside the child job itself and report its pid
        // only after the trap is active, without relying on interactive bash
        // inheriting ignored signals.
        self.run_interactive("/bin/sh -c 'trap \"\" HUP; echo IGNO\"\"RES:$$; exec sleep 600' &")
            .await;
        let ignoring = self.read_pid_after("IGNORES:").await;
        (stopped, ignoring)
    }
}

/// S10: foreground, background and stopped jobs and a pipeline are all killed on close.
#[tokio::test]
async fn s10_close_kills_jobs_and_pipeline() {
    let mut terminal = Terminal::open(interactive_bash_spec());
    let sid = terminal.sid();
    let (stopped, ignoring) = terminal.start_background_jobs().await;
    // Interactive bash resends SIGHUP to its jobs (and SIGCONT to stopped
    // ones) when it gets SIGHUP, which would kill them without `Pty::close`
    // reaching them. `disown -h -a` turns that off, so only `close` can.
    terminal.run_interactive("disown -h -a").await;
    // The foreground job, itself a pipeline.
    terminal.type_line("sleep 600 | sleep 600").await;

    // The shell, 6 background and 2 foreground processes.
    let members = wait_for_members(sid, 9).await;
    assert!(members.contains(&sid));
    assert!(members.contains(&stopped));
    assert!(members.contains(&ignoring));
    assert!(
        is_stopped(stopped),
        "the stopped job {stopped} isn't stopped; ps:\n{}",
        describe_pids(&[stopped])
    );
    let groups: std::collections::BTreeSet<u32> = members
        .iter()
        .map(|pid| identify(*pid).unwrap().expect("alive").pgid)
        .collect();
    assert!(
        groups.len() >= 6,
        "the shell gives each job its own group, so a group kill isn't enough: {groups:?}"
    );

    let cleanup = terminal.pty.close(Duration::from_millis(300)).await;
    assert_eq!(
        cleanup,
        Cleanup::Verified,
        "close did not verify sid={sid}; live={:?}; ps:\n{}",
        live_members(sid),
        describe_pids(&members)
    );
    assert_all_gone(&members);
    assert_eq!(live_members(sid), Vec::<u32>::new());
    // Closing again changes nothing.
    assert_eq!(terminal.pty.close(LONG).await, Cleanup::Verified);
}

/// S10: after the shell exits on its own, remaining session members are killed; `Verified` only once empty.
#[tokio::test]
async fn s10_natural_exit_kills_remaining_jobs() {
    let mut terminal = Terminal::open(interactive_bash_spec());
    let sid = terminal.sid();
    let (stopped, ignoring) = terminal.start_background_jobs().await;
    let members = wait_for_members(sid, 7).await;
    assert!(members.contains(&stopped));
    assert!(members.contains(&ignoring));
    assert!(
        is_stopped(stopped),
        "the stopped job {stopped} isn't stopped; ps:\n{}",
        describe_pids(&[stopped])
    );

    // Interactive bash warns once about stopped jobs on the first `exit` and
    // exits on the second. Drain output while waiting so XNU's `ttywait` on
    // macOS cannot block the exiting leader on unread echo or warning text.
    let after_exit = terminal.output.len();
    terminal.type_line("exit").await;
    let mut sent_second_exit = false;
    let first_exit_at = Instant::now();
    let deadline = Instant::now() + LONG;
    let mut chunk = [0u8; 4096];
    while identify(sid).expect("identify shell").is_some() {
        assert!(
            Instant::now() < deadline,
            "the shell {sid} didn't exit; output={:?}; ps:\n{}",
            terminal.output,
            describe_pids(&members)
        );
        if !sent_second_exit
            && (terminal.output[after_exit..].contains(INTERACTIVE_PROMPT)
                || first_exit_at.elapsed() >= Duration::from_millis(250))
        {
            let _ = terminal.writer.write_all(b"exit\n").await;
            sent_second_exit = true;
        }
        if let Ok(Ok(n)) =
            tokio::time::timeout(Duration::from_millis(10), terminal.reader.read(&mut chunk)).await
        {
            if n > 0 {
                terminal
                    .output
                    .push_str(&String::from_utf8_lossy(&chunk[..n]));
            } else {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }
    }
    assert!(pid_exists(sid), "nobody but `close` reaps the shell");
    let left = live_members(sid);
    assert!(
        left.contains(&ignoring),
        "a job must outlive the shell for this test to mean anything (left={left:?}, ignoring={ignoring})"
    );

    let cleanup = terminal.pty.close(Duration::from_millis(300)).await;
    assert_eq!(
        cleanup,
        Cleanup::Verified,
        "close after natural exit did not verify sid={sid}; live={:?}; ps:\n{}",
        live_members(sid),
        describe_pids(&members)
    );
    assert_all_gone(&members);
}

/// S10: a shell that exits alone, leaving nothing, is verified without
/// waiting for the grace period, and its last output can still be read.
#[tokio::test]
async fn s10_natural_exit_of_a_lone_shell_is_verified_at_once() {
    let mut terminal = Terminal::open(spec("/bin/sh", &["-c", "echo last words; exit 3"]));
    let output = terminal.read_to_end().await;
    assert!(output.contains("last words"), "{output:?}");
    let started = Instant::now();
    assert_eq!(
        terminal.pty.close(Duration::from_secs(60)).await,
        Cleanup::Verified
    );
    assert!(started.elapsed() < Duration::from_secs(30));
    assert_all_gone(&[terminal.sid()]);
}

/// S10: `close` hangs up before it kills, also a stopped job, and doesn't
/// wait out the grace period once everything has ended.
#[tokio::test]
async fn s10_close_hangs_up_before_killing() {
    let script = "trap 'echo shell > shell.hup; exit 0' HUP; \
        /bin/sh -c 'trap \"echo job > job.hup; exit 0\" HUP; kill -STOP $$; \
                    while :; do sleep 0.05; done' & \
        echo JOB:$!; while :; do sleep 0.05; done";
    let spec = spec("/bin/sh", &["-c", script]);
    let home = spec.cwd.clone();
    let mut terminal = Terminal::open(spec);
    let job = terminal.read_pid_after("JOB:").await;
    wait_until_stopped(job).await;

    let started = Instant::now();
    let cleanup = terminal.pty.close(Duration::from_secs(60)).await;
    let elapsed = started.elapsed();
    let read = |name: &str| std::fs::read_to_string(home.join(name)).unwrap_or_default();
    assert_eq!(
        cleanup,
        Cleanup::Verified,
        "close took {elapsed:?}; live={:?}; shell.hup={:?}; job.hup={:?}",
        live_members(terminal.sid()),
        read("shell.hup"),
        read("job.hup")
    );
    assert!(
        elapsed < Duration::from_secs(30),
        "close waited out grace ({elapsed:?}); shell.hup={:?}; job.hup={:?}",
        read("shell.hup"),
        read("job.hup")
    );
    assert_eq!(read("shell.hup").trim(), "shell");
    assert_eq!(read("job.hup").trim(), "job");
}

/// The documented boundary, and "`Verified` only once empty": a process that
/// `setsid`s leaves the terminal and is untouched. The child it doesn't reap
/// stays in the session (on Linux, where an unreaped process still counts),
/// so the close is `Unverified` until it is really gone.
#[tokio::test]
async fn s10_setsid_leaves_the_session_and_verified_means_empty() {
    const NAME: &str = "s10_setsid_leaves_the_session_and_verified_means_empty";
    if std::env::var_os("ATRIUM_PTY_SETSID_HELPER").is_some() {
        // Never reaped: that is what this helper is for.
        #[allow(clippy::zombie_processes)]
        let child = Command::new("sleep").arg("600").spawn().expect("sleep");
        // SAFETY: `setsid` has no memory-safety preconditions.
        let sid = unsafe { libc::setsid() };
        assert_eq!(u32::try_from(sid).ok(), Some(std::process::id()));
        println!("CHILD:{}\nLEFT:{}", child.id(), std::process::id());
        loop {
            std::thread::sleep(Duration::from_secs(600));
        }
    }

    // Run by a shell without job control, so that the helper isn't a group
    // leader and may call `setsid`.
    let exe = std::env::current_exe().expect("current_exe");
    let script = format!("\"$0\" --exact {NAME} --nocapture & wait");
    let mut spec = spec("/bin/sh", &["-c", &script]);
    spec.args.push(exe.into_os_string());
    spec.env
        .push(("ATRIUM_PTY_SETSID_HELPER".into(), "1".into()));
    let mut terminal = Terminal::open(spec);
    let child = terminal.read_pid_after("CHILD:").await;
    let left = terminal.read_pid_after("LEFT:").await;
    let guard = KillOnDrop::pids(&[left, child]);
    assert_eq!(guard.0.len(), 2);
    assert_eq!(session_of(child), Some(terminal.sid()));
    assert_eq!(session_of(left), Some(left));

    let cleanup = terminal.pty.close(Duration::from_millis(50)).await;
    assert!(
        matches!(identify(left), Ok(Some(_))),
        "a process outside the session was killed"
    );
    assert_eq!(identify(child).unwrap(), None, "the member was killed");
    if cfg!(target_os = "linux") {
        assert_eq!(cleanup, Cleanup::Unverified);
        // The shell stays unreaped, which keeps the session id taken, so a
        // second close is safe.
        assert!(pid_exists(terminal.sid()));
    }

    drop(guard);
    let deadline = Instant::now() + LONG;
    while pid_exists(child) {
        assert!(Instant::now() < deadline, "the child wasn't reaped");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(
        terminal.pty.close(Duration::ZERO).await,
        Cleanup::Verified,
        "a second close can verify"
    );
    assert!(!pid_exists(terminal.sid()));
}

#[derive(serde::Serialize, serde::Deserialize)]
struct DaemonSessionSpec {
    script: String,
    expected_members: Option<usize>,
    min_groups: usize,
    require_pipeline_group: bool,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct DaemonSessionReport {
    recorded: ProcessIdentity,
    jobs: Vec<u32>,
    members: Vec<ProcessIdentity>,
}

async fn read_line_after_result(terminal: &mut Terminal, marker: &str) -> Result<String, String> {
    let found = tokio::time::timeout(LONG, async {
        loop {
            if let Some(at) = terminal.output.find(marker) {
                let rest = &terminal.output[at + marker.len()..];
                if let Some(end) = rest.find('\n') {
                    return Ok(rest[..end].trim().to_owned());
                }
            }
            let mut chunk = [0u8; 4096];
            let n = terminal
                .reader
                .read(&mut chunk)
                .await
                .map_err(|err| format!("read failed before {marker:?}: {err}"))?;
            if n == 0 {
                return Err(format!(
                    "end of file before {marker:?}: {:?}",
                    terminal.output
                ));
            }
            terminal
                .output
                .push_str(&String::from_utf8_lossy(&chunk[..n]));
        }
    })
    .await;
    match found {
        Ok(res) => res,
        Err(_) => Err(format!(
            "no {marker:?} in the terminal's output (captured {:?})",
            terminal.output
        )),
    }
}

async fn prepare_daemon_session(
    terminal: &mut Terminal,
    cfg: &DaemonSessionSpec,
) -> Result<DaemonSessionReport, String> {
    let jobs_line = read_line_after_result(terminal, "JOBS:").await?;
    let jobs: Vec<u32> = jobs_line
        .split_whitespace()
        .map(|pid| {
            pid.parse::<u32>()
                .map_err(|err| format!("invalid job pid {pid:?} in {jobs_line:?}: {err}"))
        })
        .collect::<Result<_, _>>()?;
    if jobs.is_empty() {
        return Err(format!(
            "JOBS: reported no pids (output={:?})",
            terminal.output
        ));
    }

    let sid = terminal.sid();
    let recorded = terminal.pty.identity.clone();
    let deadline = Instant::now() + LONG;
    loop {
        let pids = live_members(sid);
        let mut members = Vec::with_capacity(pids.len());
        let mut complete = true;
        for &pid in &pids {
            match identify(pid) {
                Ok(Some(identity)) => members.push(identity),
                _ => {
                    complete = false;
                    break;
                }
            }
        }
        if complete {
            let count_ok = cfg
                .expected_members
                .is_none_or(|expected| members.len() == expected);
            let leader_ok = members.iter().any(|id| id == &recorded);
            let jobs_ok = jobs.iter().all(|job| {
                members
                    .iter()
                    .any(|id| id.pid == *job && id.executable != recorded.executable)
            });
            let children_execed = cfg.expected_members.is_none()
                || members
                    .iter()
                    .filter(|id| id.pid != sid)
                    .all(|id| id.executable != recorded.executable);
            let mut group_counts = std::collections::BTreeMap::<u32, usize>::new();
            for id in &members {
                *group_counts.entry(id.pgid).or_default() += 1;
            }
            let groups_ok = group_counts.len() >= cfg.min_groups;
            let pipeline_ok = !cfg.require_pipeline_group
                || group_counts
                    .iter()
                    .any(|(&pgid, &count)| pgid != sid && count >= 2);
            if count_ok && leader_ok && jobs_ok && children_execed && groups_ok && pipeline_ok {
                return Ok(DaemonSessionReport {
                    recorded,
                    jobs,
                    members,
                });
            }
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "session {sid} did not reach ready state (expected_members={:?}, min_groups={}, require_pipeline_group={}); recorded={recorded:?}; jobs={jobs:?}; live={pids:?}; output={:?}",
                cfg.expected_members, cfg.min_groups, cfg.require_pipeline_group, terminal.output
            ));
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// Runs this test binary again as the daemon: it opens a terminal running
/// `cfg.script` directly under `/bin/bash --noprofile --norc -c`, waits until
/// the requested session topology is live, reports the shell's identity, job
/// pids and live member identities, and is then killed with `SIGKILL`.
///
/// The returned `KillOnDrop` covers every reported member so test failures
/// leave no lingering processes.
fn terminal_of_a_killed_daemon(
    test: &str,
    cfg: &DaemonSessionSpec,
) -> (ProcessIdentity, Vec<u32>, KillOnDrop) {
    let encoded = serde_json::to_string(cfg).expect("serialize daemon spec");
    // Made here, because the daemon is killed and removes nothing.
    let mut home = Home::new();
    let mut daemon = Command::new(std::env::current_exe().expect("current_exe"))
        .args(["--exact", test, "--nocapture"])
        .env("ATRIUM_PTY_DAEMON_HELPER", encoded)
        .env("ATRIUM_PTY_DAEMON_HOME", &home.dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .expect("spawn daemon helper");
    let mut lines = std::io::BufReader::new(daemon.stdout.take().expect("stdout")).lines();
    let mut found = None;
    let mut helper_err = None;
    for line in lines.by_ref().flatten() {
        // libtest prints "test <name> ... " without a line end first.
        if let Some(at) = line.find("IDENTITY:") {
            found = Some(line[at + "IDENTITY:".len()..].to_owned());
            break;
        }
        if let Some(at) = line.find("HELPER_ERR:") {
            helper_err = Some(line[at + "HELPER_ERR:".len()..].to_owned());
            break;
        }
    }
    // Killed and reaped before any assertion, so that a failure leaves nothing.
    let _ = daemon.kill();
    daemon.wait().expect("reap daemon helper");
    if let Some(err) = helper_err {
        panic!("daemon helper failed: {err}");
    }
    let report: DaemonSessionReport =
        serde_json::from_str(&found.expect("the daemon helper reports its terminal"))
            .expect("identity, jobs and members");
    home.sid = Some(report.recorded.pid);
    let guard = KillOnDrop(report.members, Some(home));
    (report.recorded, report.jobs, guard)
}

/// The daemon's half of [`terminal_of_a_killed_daemon`]; returns at once in
/// the test itself.
async fn run_as_daemon_helper() {
    let Some(raw_cfg) = std::env::var_os("ATRIUM_PTY_DAEMON_HELPER") else {
        return;
    };
    let cfg: DaemonSessionSpec = serde_json::from_str(
        raw_cfg
            .to_str()
            .expect("ATRIUM_PTY_DAEMON_HELPER must be UTF-8"),
    )
    .expect("parse ATRIUM_PTY_DAEMON_HELPER");
    // Run `/bin/bash` directly on both Linux and macOS: Ubuntu's `/bin/sh`
    // (`dash`) aborts job control if the PTY closes during setup, and macOS's
    // `/bin/sh` wrapper `exec`s `/bin/bash` after `Pty::spawn` records the
    // shell's executable.
    let home = std::env::var_os("ATRIUM_PTY_DAEMON_HOME").expect("ATRIUM_PTY_DAEMON_HOME");
    let mut spec = spec_in(
        Home::borrowed(PathBuf::from(home)),
        "/bin/bash",
        &["--noprofile", "--norc", "-c"],
    );
    spec.args.push(OsString::from(&cfg.script));
    let mut terminal = Terminal::open(spec);
    match prepare_daemon_session(&mut terminal, &cfg).await {
        Ok(report) => {
            let report = serde_json::to_string(&report).expect("serialize");
            println!("IDENTITY:{report}");
            std::io::stdout().flush().expect("flush");
            loop {
                tokio::time::sleep(LONG).await;
            }
        }
        Err(err) => {
            let sid = terminal.sid();
            let live = live_members(sid);
            let ps = describe_pids(&live);
            let cleanup = terminal.pty.close(Duration::from_millis(50)).await;
            println!("HELPER_ERR:{err}; sid={sid}; live={live:?}; cleanup={cleanup:?}; ps={ps:?}");
            std::io::stdout().flush().ok();
            panic!("daemon helper failed: {err}");
        }
    }
}

/// S10, S13: recovery with `kill_recorded_session`.
#[tokio::test]
async fn s10_kill_recorded_session_after_daemon_kill() {
    run_as_daemon_helper().await;
    // Everything ignores the hang-up that the daemon's death sends, and
    // `set -m` gives each job its own group.
    let (recorded, jobs, _guard) = terminal_of_a_killed_daemon(
        "s10_kill_recorded_session_after_daemon_kill",
        &DaemonSessionSpec {
            script: "trap '' HUP; set -m; sleep 600 & a=$!; sleep 600 | sleep 600 & b=$!; \
                     echo JOBS:$a $b; while :; do sleep 600; done"
                .to_owned(),
            expected_members: Some(5),
            min_groups: 4,
            require_pipeline_group: true,
        },
    );
    // The shell, its foreground `sleep`, and 3 background processes.
    let members = wait_for_members(recorded.pid, 5).await;
    assert!(members.contains(&recorded.pid));
    assert_eq!(
        identify(recorded.pid).unwrap(),
        Some(recorded.clone()),
        "leader identity changed after daemon death; ps:\n{}",
        describe_pids(&members)
    );
    assert!(jobs.iter().all(|pid| members.contains(pid)));
    let mut group_counts = std::collections::BTreeMap::<u32, usize>::new();
    for pid in &members {
        let pgid = identify(*pid).unwrap().expect("alive").pgid;
        *group_counts.entry(pgid).or_default() += 1;
    }
    assert!(
        group_counts.len() >= 4,
        "expected distinct job process groups, got {group_counts:?}; ps:\n{}",
        describe_pids(&members)
    );
    assert!(
        group_counts
            .iter()
            .any(|(&pgid, &count)| pgid != recorded.pid && count >= 2),
        "expected a multi-process pipeline group, got {group_counts:?}; ps:\n{}",
        describe_pids(&members)
    );

    assert_eq!(recorded.pgid, recorded.pid);
    let started = Instant::now();
    let cleanup = tokio::task::spawn_blocking({
        let recorded = recorded.clone();
        move || kill_recorded_session(&recorded)
    })
    .await
    .expect("recovery");
    let elapsed = started.elapsed();
    assert_eq!(
        cleanup,
        Cleanup::Verified,
        "kill_recorded_session returned {cleanup:?} in {elapsed:?}; recorded={recorded:?}; leader_now={:?}; live={:?}; ps:\n{}",
        identify(recorded.pid),
        live_members(recorded.pid),
        describe_pids(&members)
    );
    assert_all_gone(&members);
    // Nothing is left to do, which is verified too.
    assert_eq!(kill_recorded_session(&recorded), Cleanup::Verified);
}

/// S10, S13: the shell died with the daemon but a job is left. As in
/// `kill_recorded`, nothing proves whose it is, so nothing is killed.
#[tokio::test]
async fn s13_recorded_session_without_its_leader_is_unverified_and_untouched() {
    run_as_daemon_helper().await;
    let (recorded, jobs, guard) = terminal_of_a_killed_daemon(
        "s13_recorded_session_without_its_leader_is_unverified_and_untouched",
        &DaemonSessionSpec {
            // Ignored from the fork on, so that the daemon's death can't come first.
            script: "trap '' HUP; sleep 600 & trap - HUP; echo JOBS:$!; \
                     while :; do sleep 0.05; done"
                .to_owned(),
            expected_members: None,
            min_groups: 1,
            require_pipeline_group: false,
        },
    );
    assert_eq!(jobs.len(), 1);
    let deadline = Instant::now() + LONG;
    while identify(recorded.pid).expect("identify shell").is_some() {
        assert!(
            Instant::now() < deadline,
            "the hang-up didn't end the shell; ps:\n{}",
            describe_pids(&live_members(recorded.pid))
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    wait_for_members(recorded.pid, 1).await;

    assert_eq!(kill_recorded_session(&recorded), Cleanup::Unverified);
    assert_eq!(
        live_members(recorded.pid),
        jobs,
        "the job must be untouched"
    );

    drop(guard);
    assert_eq!(kill_recorded_session(&recorded), Cleanup::Verified);
}

/// S13: an identity that doesn't match is never signalled.
#[tokio::test]
async fn s13_recorded_session_that_doesnt_match_is_unverified_and_untouched() {
    let mut terminal = Terminal::open(spec("/bin/cat", &[]));
    let real = terminal.pty.identity.clone();
    let mismatches = [
        ProcessIdentity {
            start_time: real.start_time.wrapping_sub(1),
            ..real.clone()
        },
        ProcessIdentity {
            executable: PathBuf::from("/usr/bin/true"),
            ..real.clone()
        },
        // Not a session leader's record: a terminal's shell leads its group.
        ProcessIdentity {
            pgid: real.pid + 1,
            ..real.clone()
        },
        ProcessIdentity {
            pid: 1,
            pgid: 1,
            ..real.clone()
        },
        ProcessIdentity {
            pid: 0,
            pgid: 0,
            ..real.clone()
        },
        ProcessIdentity {
            pid: u32::MAX,
            pgid: u32::MAX,
            ..real.clone()
        },
    ];
    for wrong in mismatches {
        assert_eq!(
            kill_recorded_session(&wrong),
            Cleanup::Unverified,
            "{wrong:?}"
        );
    }
    assert_eq!(identify(real.pid).unwrap(), Some(real));
    assert_eq!(terminal.pty.close(LONG).await, Cleanup::Verified);
}

/// S10.
#[tokio::test]
async fn s10_non_reading_shell_doesnt_block_output() {
    const INPUT: usize = 1024 * 1024;
    let script = format!(
        "stty raw -echo; echo READY:; i=0; \
         while [ $i -lt 40 ]; do echo LINE:$i; i=$((i+1)); sleep 0.02; done; echo DONE:; \
         echo COUNT:$(head -c {INPUT} | wc -c)"
    );
    let mut terminal = Terminal::open(spec("/bin/sh", &["-c", &script]));
    terminal.read_line_after("READY:").await;

    // Far more input than the kernel holds, to a shell that isn't reading.
    let mut writer = terminal.writer;
    let typing = tokio::spawn(async move {
        writer.write_all(&vec![b'a'; INPUT]).await.expect("type");
        writer.flush().await.expect("flush");
        writer
    });
    let mut second = spec("/bin/cat", &[]);
    let (pty, _, unused) = Pty::spawn(second.spec.clone()).expect("a second terminal");
    second.home.sid = Some(pty.identity.pid);
    drop(pty);
    terminal.writer = unused;

    terminal.read_line_after("DONE:").await;
    assert!(
        !typing.is_finished(),
        "the input was meant to be stuck while the shell wasn't reading"
    );
    for i in 0..40 {
        assert!(terminal.output.contains(&format!("LINE:{i}")), "line {i}");
    }
    // Once the shell reads, all of it arrives.
    let count = terminal.read_line_after("COUNT:").await;
    assert_eq!(count, INPUT.to_string());
    typing.await.expect("typing finishes");
    assert_eq!(terminal.pty.close(LONG).await, Cleanup::Verified);
}

/// S10: a close is verified while other processes start and exit all the time.
/// That is Atrium's normal use (builds in other worktrees), and a false
/// `Unverified` would block the worktree.
#[tokio::test]
async fn s10_close_is_verified_during_a_build() {
    let build = Build::start();
    let mut cleanups = Vec::new();
    for _ in 0..10 {
        let mut terminal = Terminal::open(spec(
            "/bin/sh",
            &["-c", "trap '' HUP; sleep 600 & echo READY:; wait"],
        ));
        terminal.read_line_after("READY:").await;
        cleanups.push(terminal.pty.close(Duration::from_millis(20)).await);
    }
    drop(build);
    assert_eq!(cleanups, [Cleanup::Verified; 10]);
}

/// S10: the other side of the test above. A session that still has a process is
/// never taken for an empty one while others start and exit all the time.
///
/// Its shell is gone, so nothing is killed, and `kill_recorded_session` looks at
/// it again and again for 2 s: every one of those looks must notice the member.
/// Once that is one process that stays, and once a chain of them, each of which
/// starts the next one and exits.
#[tokio::test]
async fn s10_a_living_member_is_never_missed_during_a_build() {
    /// The members end soon after this file is gone.
    struct Running(PathBuf);
    impl Drop for Running {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }
    /// Reaped also when the test fails; killed first, so that the wait ends.
    /// Neither does anything to a shell that was already waited for.
    struct Shell(std::process::Child);
    impl Drop for Shell {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    let build = Build::start();
    for (what, member) in [
        (
            "one that stays",
            "while [ -e running ]; do sleep 0.05; done",
        ),
        ("a chain", "[ -e running ] && /bin/sh ./member &"),
    ] {
        let mut home = Home::new();
        std::fs::write(home.dir.join("member"), member).expect("write the script");
        std::fs::write(home.dir.join("running"), "").expect("write the flag");
        let mut command = Command::new("/bin/sh");
        command
            // The shell stays until its input ends.
            .args(["-c", "/bin/sh ./member & read -r _"])
            .current_dir(&home.dir)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        // SAFETY: `setsid` may be called between `fork` and `exec`.
        unsafe {
            std::os::unix::process::CommandExt::pre_exec(&mut command, || {
                if libc::setsid() == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut shell = Shell(command.spawn().expect("start the shell"));
        let sid = shell.0.id();
        home.sid = Some(sid);
        // Dropped before the home folder, which waits for the members.
        let running = Running(home.dir.join("running"));
        let recorded = identify(sid).expect("identify").expect("the shell runs");
        let deadline = Instant::now() + LONG;
        while live_members(sid).iter().all(|pid| *pid == sid) {
            assert!(Instant::now() < deadline, "{what}: no member");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        drop(shell.0.stdin.take());
        shell.0.wait().expect("reap the shell");

        assert_eq!(
            kill_recorded_session(&recorded),
            Cleanup::Unverified,
            "{what}"
        );
        // A chain may be between two processes in a single look of this test.
        while live_members(sid).is_empty() {
            assert!(Instant::now() < deadline, "{what}: it ended by itself");
        }

        drop(running);
        assert_eq!(
            kill_recorded_session(&recorded),
            Cleanup::Verified,
            "{what}"
        );
        assert!(live_members(sid).is_empty(), "{what}");
    }
    drop(build);
}

/// S10: a shell stuck on output that nobody reads, or with input stuck, is
/// still closed.
#[tokio::test]
async fn s10_close_of_a_shell_stuck_on_output() {
    let mut terminal = Terminal::open(spec(
        "/bin/sh",
        &[
            "-c",
            "trap '' HUP; echo READY:; while :; do echo 0123456789; done",
        ],
    ));
    terminal.read_line_after("READY:").await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(
        terminal.pty.close(Duration::from_millis(50)).await,
        Cleanup::Verified
    );
    assert_all_gone(&[terminal.sid()]);
}

/// S10.
#[tokio::test]
async fn s10_resize() {
    let mut terminal = Terminal::open(spec(
        "/bin/sh",
        &[
            "-c",
            "trap 'echo RESIZED:$(stty size)' WINCH; echo SIZE:$(stty size); \
             while :; do sleep 0.05; done",
        ],
    ));
    assert_eq!(terminal.read_line_after("SIZE:").await, "24 80");
    terminal.pty.resize(132, 50).expect("resize");
    // Arrives by `SIGWINCH`, so this also shows that the terminal is the
    // shell's controlling one.
    assert_eq!(terminal.read_line_after("RESIZED:").await, "50 132");
    assert_eq!(terminal.pty.close(LONG).await, Cleanup::Verified);
}

#[cfg(target_os = "linux")]
fn open_fds(pid: u32) -> Vec<i32> {
    let mut fds: Vec<i32> = std::fs::read_dir(format!("/proc/{pid}/fd"))
        .expect("read /proc/<pid>/fd")
        .map(|entry| {
            entry
                .unwrap()
                .file_name()
                .to_str()
                .unwrap()
                .parse()
                .unwrap()
        })
        .collect();
    fds.sort_unstable();
    fds
}

#[cfg(target_os = "macos")]
fn open_fds(pid: u32) -> Vec<i32> {
    let empty = libc::proc_fdinfo {
        proc_fd: 0,
        proc_fdtype: 0,
    };
    let mut infos = vec![empty; 4096];
    let bytes = i32::try_from(std::mem::size_of_val(infos.as_slice())).unwrap();
    // SAFETY: the kernel writes at most `bytes` bytes into `infos`.
    let got = unsafe {
        libc::proc_pidinfo(
            raw(pid),
            libc::PROC_PIDLISTFDS,
            0,
            infos.as_mut_ptr().cast(),
            bytes,
        )
    };
    let count = usize::try_from(got).expect("proc_pidinfo") / size_of::<libc::proc_fdinfo>();
    let mut fds: Vec<i32> = infos[..count].iter().map(|info| info.proc_fd).collect();
    fds.sort_unstable();
    fds
}

/// Requirement 2.
#[tokio::test]
async fn req2_no_fd_above_2_leaks_into_the_shell() {
    // Descriptors as a careless library would leave them: without
    // close-on-exec, one of them far above the others.
    let file = std::fs::File::open("/dev/null").expect("open /dev/null");
    let careless: Vec<OwnedFd> = [3, 200]
        .into_iter()
        .map(|from| {
            // SAFETY: `file` is open, and a successful `F_DUPFD` returns a new
            // descriptor that nothing else owns.
            unsafe {
                let fd = libc::fcntl(file.as_raw_fd(), libc::F_DUPFD, from);
                assert!(fd >= from, "F_DUPFD");
                OwnedFd::from_raw_fd(fd)
            }
        })
        .collect();
    for fd in &careless {
        // SAFETY: reads the flags of an open descriptor.
        let flags = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_GETFD) };
        assert_eq!(flags & libc::FD_CLOEXEC, 0);
    }

    // A shell that has finished starting and opens nothing itself (some `cat`s
    // make a pipe). The second one is started while the first is open.
    let shell = ["-c", "echo READY:; read line"];
    let mut first = Terminal::open(spec("/bin/sh", &shell));
    let mut second = Terminal::open(spec("/bin/sh", &shell));
    first.read_line_after("READY:").await;
    second.read_line_after("READY:").await;
    assert_eq!(open_fds(first.sid()), [0, 1, 2]);
    assert_eq!(open_fds(second.sid()), [0, 1, 2]);
    assert_eq!(first.pty.close(LONG).await, Cleanup::Verified);
    assert_eq!(second.pty.close(LONG).await, Cleanup::Verified);
}

/// The other direction: a process Atrium starts elsewhere (an agent, a check)
/// doesn't inherit a terminal, where it could type or read. Linux only, for
/// the descriptors' paths; `pty.rs` tests the flag itself on both systems.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_terminal_doesnt_leak_into_other_processes() {
    let mut terminal = Terminal::open(spec("/bin/cat", &[]));
    let mut other = Command::new("/bin/cat")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn other");
    let target = |fd: i32| {
        let link = std::fs::read_link(format!("/proc/{}/fd/{fd}", other.id()));
        link.unwrap_or_default().to_string_lossy().into_owned()
    };
    let leaked: Vec<String> = open_fds(other.id())
        .into_iter()
        .filter(|fd| *fd > 2)
        .map(target)
        // Another test's deliberate leaks are `/dev/null`.
        .filter(|path| path.starts_with("/dev/pts") || path.starts_with("/dev/ptmx"))
        .collect();
    other.kill().expect("kill other");
    other.wait().expect("reap other");
    assert_eq!(leaked, Vec::<String>::new());
    assert_eq!(terminal.pty.close(LONG).await, Cleanup::Verified);
}

/// The identity is the shell's own, not the daemon's before `exec`, and the
/// shell leads its session and group.
#[tokio::test]
async fn the_shell_leads_its_session_with_the_given_environment_and_folder() {
    // Ends in a builtin: a shell may replace itself with its last command.
    let spec = spec(
        "/bin/sh",
        &["-c", "pwd; echo ENV:; env; echo END:; read line"],
    );
    let home = spec.cwd.clone();
    let mut terminal = Terminal::open(spec);
    let identity = terminal.pty.identity.clone();
    assert_eq!(identity.pgid, identity.pid);
    assert_eq!(session_of(identity.pid), Some(identity.pid));
    assert_eq!(identify(identity.pid).unwrap(), Some(identity.clone()));
    assert_ne!(
        identity.executable,
        std::env::current_exe().expect("current_exe")
    );

    terminal.read_line_after("END:").await;
    let output = terminal.output.clone();
    assert!(output.contains(home.to_str().unwrap()), "{output}");
    // What was given and what a shell sets itself, and nothing inherited.
    let (_, env) = output.split_once("ENV:").expect("ENV");
    let (env, _) = env.split_once("END:").expect("END");
    let names: std::collections::BTreeSet<&str> = env
        .lines()
        .filter_map(|line| Some(line.split_once('=')?.0))
        .collect();
    // Not `PS1`: a shell that isn't interactive may unset it.
    for given in ["PATH", "HOME", "TERM"] {
        assert!(names.contains(given), "{given} is missing: {env}");
    }
    let shells_own = ["PATH", "HOME", "TERM", "PS1", "PWD", "OLDPWD", "SHLVL", "_"];
    assert!(
        names.iter().all(|name| shells_own.contains(name)),
        "inherited: {names:?}"
    );
    assert_eq!(terminal.pty.close(LONG).await, Cleanup::Verified);
}

#[tokio::test]
async fn spawn_reports_a_missing_program_and_folder() {
    let missing = spec("/nonexistent/shell", &[]);
    let err = Pty::spawn(missing.spec.clone()).expect_err("missing program");
    assert_eq!(err.kind(), std::io::ErrorKind::NotFound);

    let mut missing = spec("/bin/cat", &[]);
    missing.cwd.push("missing");
    let err = Pty::spawn(missing.spec.clone()).expect_err("missing folder");
    assert_eq!(err.kind(), std::io::ErrorKind::NotFound);
}

/// A `Home` only ever owns a folder it made: names that are taken by a folder
/// with a file in it and by a link to a folder are skipped, and dropping the
/// `Home` leaves both, and what they hold, alone.
#[test]
fn a_home_never_removes_a_folder_it_didnt_make() {
    // Its own parent, made and removed by a `Home`, and its own counter:
    // independent of the other tests' homes.
    let scratch = Home::new();
    let parent = scratch.dir.clone();
    let pid = std::process::id();
    let taken = parent.join(format!("pty-{pid}-0"));
    std::fs::create_dir(&taken).expect("a folder");
    std::fs::write(taken.join("keep"), "folder").expect("a file");
    let linked = parent.join("linked");
    std::fs::create_dir(&linked).expect("the link's target");
    std::fs::write(linked.join("keep"), "link").expect("a file");
    let link = parent.join(format!("pty-{pid}-1"));
    std::os::unix::fs::symlink(&linked, &link).expect("a link");

    let next = AtomicU32::new(0);
    let home = Home::new_in(&parent, &next);
    let made = home.dir.clone();
    assert_eq!(
        made.file_name(),
        Some(OsString::from(format!("pty-{pid}-2")).as_os_str())
    );
    assert!(home.owned && made.read_dir().expect("read").next().is_none());
    drop(home);

    assert!(!made.exists(), "its own folder is removed");
    assert_eq!(
        std::fs::read_to_string(taken.join("keep")).unwrap(),
        "folder"
    );
    assert!(link.symlink_metadata().unwrap().file_type().is_symlink());
    assert_eq!(
        std::fs::read_to_string(linked.join("keep")).unwrap(),
        "link"
    );
}

#[test]
fn spawn_outside_a_runtime_is_an_error() {
    let held = spec("/bin/cat", &[]);
    assert!(Pty::spawn(held.spec.clone()).is_err());
}

async fn exit_of(pty: &Pty) -> LeaderExit {
    tokio::time::timeout(LONG, pty.wait_exited())
        .await
        .expect("the shell exits")
        .expect("wait_exited")
}

const fn exited(code: i32) -> LeaderExit {
    LeaderExit {
        exit_code: Some(code),
        signal: None,
    }
}

const fn killed_by(signal: i32) -> LeaderExit {
    LeaderExit {
        exit_code: None,
        signal: Some(signal),
    }
}

/// CR-30: the exit code or the signal, without reaping the shell, and the
/// same answer again after `close` has reaped it.
#[tokio::test]
async fn cr30_wait_exited_tells_how_the_shell_exited() {
    for (script, exit) in [
        ("exit 0", exited(0)),
        ("exit 7", exited(7)),
        ("kill -KILL $$", killed_by(libc::SIGKILL)),
        ("kill -TERM $$", killed_by(libc::SIGTERM)),
    ] {
        let mut terminal = Terminal::open(spec("/bin/sh", &["-c", script]));
        assert_eq!(exit_of(&terminal.pty).await, exit, "{script}");
        assert_eq!(exit_of(&terminal.pty).await, exit, "{script}, again");
        assert!(pid_exists(terminal.sid()), "{script}: it was reaped");
        assert_eq!(terminal.pty.close(LONG).await, Cleanup::Verified);
        assert!(!pid_exists(terminal.sid()), "{script}: it wasn't reaped");
        assert_eq!(exit_of(&terminal.pty).await, exit, "{script}, closed");
    }
}

/// CR-30: dropping the wait while the shell runs loses nothing.
#[tokio::test]
async fn cr30_wait_exited_can_be_dropped_while_pending() {
    let mut terminal = Terminal::open(spec("/bin/sh", &["-c", "read line; exit 4"]));
    for _ in 0..3 {
        let waited = tokio::time::timeout(Duration::from_millis(50), terminal.pty.wait_exited());
        assert!(waited.await.is_err(), "the shell is still running");
    }
    terminal.type_line("go").await;
    // Drain the echoed line while waiting so macOS `ttywait` cannot hold up
    // the exiting session leader.
    let waited = terminal.pty.wait_exited();
    let (_, exit) = tokio::join!(terminal.read_to_end(), tokio::time::timeout(LONG, waited));
    assert_eq!(
        exit.expect("the shell exits").expect("wait_exited"),
        exited(4)
    );
    assert_eq!(terminal.pty.close(LONG).await, Cleanup::Verified);
}

/// CR-30: `close` while a wait is pending. The wait hears of the shell's exit
/// when it happens, not when the close is over: here the shell exits on the
/// hang-up, and a job that ignores it takes the whole grace period.
#[tokio::test]
async fn cr30_close_while_wait_exited_is_pending() {
    let mut terminal = Terminal::open(spec(
        "/bin/sh",
        &[
            "-c",
            "trap '' HUP; sleep 600 & trap 'exit 6' HUP; echo READY:; \
             while :; do sleep 0.05; done",
        ],
    ));
    terminal.read_line_after("READY:").await;
    let pending = tokio::spawn({
        let waited = terminal.pty.wait_exited();
        async move { (waited.await, Instant::now()) }
    });
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(!pending.is_finished());

    let close_started = Instant::now();
    let cleanup = terminal.pty.close(Duration::from_secs(3)).await;
    let closed_at = Instant::now();
    assert_eq!(cleanup, Cleanup::Verified);
    let (exit, seen_at) = tokio::time::timeout(LONG, pending)
        .await
        .expect("the wait ends")
        .expect("wait task");
    assert_eq!(exit.expect("wait_exited"), exited(6));
    let lead = closed_at.saturating_duration_since(seen_at);
    assert!(
        lead > Duration::from_secs(1),
        "the wait was held up by the close (lead={lead:?}, close_elapsed={:?})",
        closed_at.saturating_duration_since(close_started)
    );
}

/// CR-30: a shell that `close` has to kill, and one whose terminal is dropped
/// while the wait is pending.
#[tokio::test]
async fn cr30_wait_exited_reports_a_kill_by_close_or_drop() {
    let script = "trap '' HUP; echo READY:; while :; do sleep 0.05; done";
    for close in [true, false] {
        let mut terminal = Terminal::open(spec("/bin/sh", &["-c", script]));
        terminal.read_line_after("READY:").await;
        let pending = tokio::spawn(terminal.pty.wait_exited());
        if close {
            let cleanup = terminal.pty.close(Duration::from_millis(50)).await;
            assert_eq!(cleanup, Cleanup::Verified);
        } else {
            drop(terminal);
        }
        let exit = tokio::time::timeout(LONG, pending)
            .await
            .expect("the wait ends")
            .expect("wait task");
        assert_eq!(exit.expect("wait_exited"), killed_by(libc::SIGKILL));
    }
}

/// CR-30's reason: `wait_exited` reports the shell's exit while a background
/// job survives in the session, and `close` is still required to end that job.
/// On Linux the job keeps the terminal open so output doesn't end; on macOS
/// XNU revokes the controlling terminal when the leader exits, so EOF can
/// occur even while the job is still alive.
#[tokio::test]
async fn cr30_wait_exited_sees_the_exit_while_a_job_keeps_the_terminal_open() {
    let mut terminal = Terminal::open(spec(
        "/bin/sh",
        &["-c", "trap '' HUP; sleep 600 & echo JOB:$!; exit 9"],
    ));
    let job = terminal.read_pid_after("JOB:").await;
    assert_eq!(exit_of(&terminal.pty).await, exited(9));

    let mut byte = [0u8; 1];
    let read = tokio::time::timeout(Duration::from_millis(200), terminal.reader.read(&mut byte));
    let read_res = read.await;
    if cfg!(target_os = "macos") {
        // XNU revokes the controlling terminal when the session leader exits,
        // so the master side may see clean EOF while the background job still
        // lives in the session.
        assert!(
            matches!(read_res, Err(_) | Ok(Ok(0))),
            "unexpected read outcome after shell exit on macOS: {read_res:?}"
        );
    } else {
        assert!(
            read_res.is_err(),
            "the job still holds the terminal (got {read_res:?})"
        );
    }
    assert!(
        matches!(identify(job), Ok(Some(_))),
        "background job {job} should still be alive; ps:\n{}",
        describe_pids(&[job])
    );

    let cleanup = terminal.pty.close(Duration::from_millis(50)).await;
    assert_eq!(cleanup, Cleanup::Verified);
    assert_all_gone(&[job]);
    terminal.read_to_end().await;
}

/// CR-30: the passwd entry's shell, as the system's own tool reports it.
#[cfg(target_os = "linux")]
#[test]
fn cr30_login_shell_is_the_passwd_entrys() {
    // SAFETY: `geteuid` only reads this process's user id.
    let uid = unsafe { libc::geteuid() };
    let out = Command::new("getent")
        .args(["passwd", &uid.to_string()])
        .output()
        .expect("run getent");
    let entry = String::from_utf8(out.stdout).expect("UTF-8 entry");
    let field = entry.trim_end().rsplit(':').next().expect("shell field");
    let expected = if field.is_empty() { "/bin/sh" } else { field };
    assert_eq!(login_shell().expect("login shell"), Path::new(expected));
}

/// A terminal that is dropped without a close (a failed `confirm`, a panic)
/// doesn't leave its processes running.
#[tokio::test]
async fn dropping_a_terminal_ends_its_session() {
    let mut terminal = Terminal::open(spec(
        "/bin/sh",
        &["-c", "trap '' HUP; sleep 600 & echo JOB:$!; wait"],
    ));
    let sid = terminal.sid();
    let job = terminal.read_pid_after("JOB:").await;
    drop(terminal);
    let deadline = Instant::now() + LONG;
    while pid_exists(sid) || pid_exists(job) {
        assert!(Instant::now() < deadline, "the session outlived its Pty");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// A `close` whose caller goes away (a timeout, a dropped connection) still
/// finishes, and the next one reports it.
#[tokio::test]
async fn a_cancelled_close_finishes_in_the_background() {
    let mut terminal = Terminal::open(spec(
        "/bin/sh",
        &[
            "-c",
            "trap '' HUP; echo READY:; while :; do sleep 0.05; done",
        ],
    ));
    terminal.read_line_after("READY:").await;
    let abandoned = tokio::time::timeout(
        Duration::from_millis(50),
        terminal.pty.close(Duration::from_millis(300)),
    );
    assert!(
        abandoned.await.is_err(),
        "the close was meant to be waiting"
    );
    let deadline = Instant::now() + LONG;
    while pid_exists(terminal.sid()) {
        assert!(Instant::now() < deadline, "the close stopped half way");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(terminal.pty.close(LONG).await, Cleanup::Verified);
}
