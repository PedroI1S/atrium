//! M1-65: App authority belongs to the process that holds the connection, not
//! to one that only made it.
//!
//! A stranger connects, says `Hello { role: App }`, leaves the connection to
//! a child and becomes the app by `exec`. The daemon then finds the app where
//! the stranger was, while the child reads the answers and gives the commands.

mod common;

use std::io::{BufRead, BufReader};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};

use atrium_daemon::AppIdentitySource;
use atrium_host::peer::AppIdentity;
use atrium_protocol::PROTOCOL_VERSION;
use atrium_protocol::wire::{ClientMessage, ClientRole, DaemonCommand};
use common::{Rig, soon};
use rustix::process::{Pid, Signal, kill_process_group, test_kill_process_group};

/// The app: says that it runs, then does nothing until its input ends. It
/// never touches the connection.
const APP: &str = r#"
use std::io::{Read, Write};

fn main() {
    let mut out = std::io::stdout();
    writeln!(out, "app runs").unwrap();
    out.flush().unwrap();
    let _ = std::io::stdin().read_to_end(&mut Vec::new());
}
"#;

/// `stranger <socket> <app> <hello frame> <command frame> <how>`. The command
/// comes from the `child`, or from the stranger `before` its `exec`. With
/// `stderr` it comes from the child, and the connection is the app's standard
/// error.
const STRANGER: &str = r#"
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::time::{Duration, Instant};

unsafe extern "C" {
    fn fork() -> i32;
    fn ioctl(fd: i32, request: std::ffi::c_ulong, ...) -> i32;
    fn dup2(from: i32, to: i32) -> i32;
}

#[cfg(target_os = "macos")]
const FIONREAD: std::ffi::c_ulong = 0x4004_667f;
#[cfg(target_os = "linux")]
const FIONREAD: std::ffi::c_ulong = 0x541b;

/// Waits for an answer without reading or polling: on macOS either would
/// make the kernel name this process as the connection's user.
fn wait_for_bytes(stream: &UnixStream) -> bool {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(15) {
        let mut waiting: i32 = 0;
        // SAFETY: a live descriptor and one valid int for the answer.
        let done = unsafe { ioctl(stream.as_raw_fd(), FIONREAD, &raw mut waiting) };
        if done == 0 && waiting > 0 {
            return true;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    false
}

/// One frame's JSON, or why there is none.
fn frame(stream: &mut UnixStream) -> String {
    let mut length = [0; 4];
    if let Err(error) = stream.read_exact(&mut length) {
        return format!("closed ({error})");
    }
    let mut body = vec![0; u32::from_be_bytes(length) as usize];
    if let Err(error) = stream.read_exact(&mut body) {
        return format!("closed ({error})");
    }
    String::from_utf8_lossy(&body[1..]).into_owned()
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let hello = std::fs::read(&args[2]).unwrap();
    let command = std::fs::read(&args[3]).unwrap();
    let mut stream = UnixStream::connect(&args[0]).unwrap();
    stream.write_all(&hello).unwrap();
    let before = args[4] == "before";
    if before {
        stream.write_all(&command).unwrap();
    }
    // SAFETY: this program has one thread.
    match unsafe { fork() } {
        -1 => panic!("fork failed"),
        0 => {
            let answered = wait_for_bytes(&stream);
            if before {
                // Time for the second answer, before this process reads.
                std::thread::sleep(Duration::from_millis(500));
            }
            let first = if answered {
                frame(&mut stream)
            } else {
                "no answer".into()
            };
            println!("first {first}");
            if !before {
                let _ = stream.write_all(&command);
            }
            // Other messages may come before the answer to the command.
            let answer = loop {
                let next = frame(&mut stream);
                if next.starts_with("closed") || next.contains("\"request_id\":77") {
                    break next;
                }
            };
            println!("command {answer}");
        }
        // The connection closes here, at `exec`, unless it is also a
        // standard stream. The child's copy stays.
        _ => {
            if args[4] == "stderr" {
                // SAFETY: a live descriptor, and one that only a panic uses.
                unsafe { dup2(stream.as_raw_fd(), 2) };
            }
            panic!("{}", std::process::Command::new(&args[1]).exec())
        }
    }
}
"#;

struct Stranger {
    child: Child,
    lines: Option<BufReader<ChildStdout>>,
}

impl Drop for Stranger {
    /// Ends the stranger's whole group: the app, and the child it left.
    fn drop(&mut self) {
        // The leader isn't reaped yet, so the group's number is still its own.
        let group = Pid::from_child(&self.child);
        let _ = kill_process_group(group, Signal::KILL);
        let _ = self.child.wait();
        let start = Instant::now();
        while test_kill_process_group(group).is_ok() && start.elapsed() < common::SOON {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

impl Stranger {
    /// The next line. The whole test waits: the daemon runs on this thread.
    fn line(&mut self) -> String {
        read_line(self.lines.as_mut().expect("the output"))
    }

    /// The next line, with the daemon running meanwhile.
    async fn line_later(&mut self) -> String {
        let mut lines = self.lines.take().expect("the output");
        let (lines, line) = soon(tokio::task::spawn_blocking(move || {
            let line = read_line(&mut lines);
            (lines, line)
        }))
        .await
        .expect("the reader");
        self.lines = Some(lines);
        line
    }
}

fn read_line(lines: &mut BufReader<ChildStdout>) -> String {
    let mut line = String::new();
    lines.read_line(&mut line).expect("a line");
    line.trim_end().to_owned()
}

fn compile(folder: &Path, name: &str, code: &str) -> PathBuf {
    let source = folder.join(format!("{name}.rs"));
    let program = folder.join(name);
    std::fs::write(&source, code).expect("the helper's source");
    let status = Command::new(std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into()))
        .arg("--edition=2024")
        .arg(&source)
        .arg("-o")
        .arg(&program)
        .status()
        .expect("rustc runs");
    assert!(status.success(), "rustc failed on {name}");
    std::fs::canonicalize(program).expect("the helper's path")
}

#[cfg(target_os = "linux")]
fn identity(program: &Path) -> AppIdentity {
    use std::os::unix::fs::MetadataExt;
    let meta = std::fs::metadata(program).expect("the app's file");
    AppIdentity::Linux {
        executable: program.to_owned(),
        dev_ino: Some((meta.dev(), meta.ino())),
    }
}

#[cfg(target_os = "macos")]
fn identity(program: &Path) -> AppIdentity {
    let output = Command::new("/usr/bin/codesign")
        .arg("-dvvv")
        .arg(program)
        .output()
        .expect("codesign runs");
    let text = String::from_utf8_lossy(&output.stderr).into_owned();
    let cdhash = text
        .lines()
        .find_map(|line| line.strip_prefix("CDHash="))
        .expect("a cdhash");
    AppIdentity::MacUnsigned {
        executable: program.to_owned(),
        cdhash: cdhash.trim().to_owned(),
    }
}

fn frame(message: &ClientMessage) -> Vec<u8> {
    let payload = serde_json::to_vec(message).expect("serializes");
    let mut frame = u32::try_from(payload.len() + 1)
        .expect("a short message")
        .to_be_bytes()
        .to_vec();
    frame.push(0);
    frame.extend(payload);
    frame
}

// The tests use one thread, on purpose: while the test waits for a line, the daemon can't
// run, so it looks at the connection only after the stranger became the app.
async fn the_stranger_gets(who_commands: &str) -> (String, String) {
    let folder = common::folder();
    let app = compile(folder.path(), "app", APP);
    let stranger = compile(folder.path(), "stranger", STRANGER);
    let hello = folder.path().join("hello");
    let command = folder.path().join("command");
    std::fs::write(
        &hello,
        frame(&ClientMessage::Hello {
            protocol_version: PROTOCOL_VERSION,
            client_name: "stranger".into(),
            role: ClientRole::App,
            replace: None,
        }),
    )
    .expect("the hello");
    std::fs::write(
        &command,
        frame(&ClientMessage::Command {
            request_id: 77,
            command: DaemonCommand::ListThreads,
        }),
    )
    .expect("the command");

    let app_identity = identity(&app);
    let mut rig = Rig::start_with(|options| {
        options.dev_socket = false;
        options.app_identity = AppIdentitySource::Fixed(app_identity);
    })
    .await;

    let mut child = Command::new(&stranger)
        .arg(rig.socket())
        .args([&app, &hello, &command])
        .arg(who_commands)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .process_group(0)
        .spawn()
        .expect("the stranger starts");
    let lines = child.stdout.take().map(BufReader::new);
    let mut stranger = Stranger { child, lines };
    assert_eq!(stranger.line(), "app runs");

    let first = stranger.line_later().await;
    let answer = stranger.line_later().await;
    rig.stop(true).await;
    (first, answer)
}

#[cfg(target_os = "macos")]
#[tokio::test(flavor = "current_thread")]
async fn a_stranger_that_becomes_the_app_gets_nothing_for_its_child() {
    let (first, answer) = the_stranger_gets("child").await;
    // It gets past `Hello`, and its first message ends the connection.
    assert!(
        first.contains("\"welcome\"") && answer.starts_with("command closed"),
        "the daemon obeyed a stranger's child:\n{first}\n{answer}"
    );
}

#[cfg(target_os = "macos")]
#[tokio::test(flavor = "current_thread")]
async fn what_a_stranger_sent_before_it_became_the_app_is_not_obeyed() {
    let (first, answer) = the_stranger_gets("before").await;
    assert!(
        first.contains("\"unverified client\"") && !answer.contains("\"request_id\":77"),
        "the daemon obeyed what a stranger sent:\n{first}\n{answer}"
    );
}

/// There one log line of the app would make the kernel name it again.
#[cfg(target_os = "macos")]
#[tokio::test(flavor = "current_thread")]
async fn a_connection_that_is_the_apps_standard_error_is_refused() {
    let (first, answer) = the_stranger_gets("stderr").await;
    assert!(
        first.contains("\"unverified client\"") && !answer.contains("\"request_id\":77"),
        "the daemon took the app's standard error for its connection:\n{first}\n{answer}"
    );
}

/// The limit that contract §4 states (D-P014), not a wish: when this fails,
/// the limit is gone, and the contract's text with it.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "current_thread")]
async fn on_linux_the_stranger_is_still_taken_for_the_app() {
    for how in ["child", "before"] {
        let (first, answer) = the_stranger_gets(how).await;
        assert!(
            first.contains("\"welcome\"") && answer.contains("\"request_id\":77"),
            "{how}:\n{first}\n{answer}"
        );
    }
}
