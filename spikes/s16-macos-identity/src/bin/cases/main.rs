//! Runs every case of the S16 spike and compares it with its expected result.
//!
//! Each case states what the contract asks for and what this spike expects
//! macOS to do. They differ in one place, the socket's token: those rows are
//! marked GAP. "Step 7" is what the report proposes to close them. The exit code is non-zero when an observed result isn't the
//! expected one, a gap that closed included.

mod lab;

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::os::fd::AsFd;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use lab::{Control, Lab, Peer, Result, TempDir, make_dir};
use s16_macos_identity_spike::checker::{Check, Not, Seventh, Step};
use s16_macos_identity_spike::mac::{self, AuditToken, Waiting};

const COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";
const HELLO: &[u8] = b"Hello";
const REPLY: &str = "Welcome";
const REFUSAL: &str = "Incompatible";
/// For cases the contract says nothing about.
const NOT_STATED: &str = "not stated";
const LAUNCHES: usize = 200;

fn main() {
    let reuse = !std::env::args().any(|arg| arg == "--no-reuse");
    let mut report = Report::default();
    if let Err(error) = run(&mut report, reuse) {
        println!("\nSTOPPED: {}", report.hide(&error.to_string()));
        report.failures += 1;
    }
    report.print_table();
    std::process::exit(i32::from(report.failures > 0));
}

fn run(report: &mut Report, reuse: bool) -> Result<()> {
    let mut lab = Lab::new()?;
    let var = TempDir::new(&std::env::temp_dir())?;
    report.secret(&lab.tmp.real, "<tmp>");
    report.secret(&lab.tmp.given, "<tmp, as given>");
    report.secret(&var.real, "<var tmp>");
    report.secret(&var.given, "<var tmp, as given>");
    let lab = &mut lab;

    siblings(lab, report)?;
    links(lab, &var, report)?;
    replaced(lab, report)?;
    same_pid(lab, report)?;
    file_facts(lab, report)?;
    peer_gone(lab, report)?;
    token_timing(lab, report)?;
    lent_socket(lab, report)?;
    standard_streams(lab, report)?;
    other_descriptors(lab, report)?;
    before_main(lab, report)?;
    handshake(lab, report)?;
    own_path(lab, report)?;
    code_paths(lab, report)?;
    regions(lab, report)?;
    uniqid(lab, report)?;
    if reuse {
        reused_pid(lab, report)?;
    } else {
        println!("\n## Reused pid: SKIPPED (--no-reuse)");
        report.failures += 1;
    }
    Ok(())
}

// --- 1. Sibling daemon -----------------------------------------------------

fn siblings(lab: &mut Lab, report: &mut Report) -> Result<()> {
    report.section("1. Sibling daemon");
    let program = dev_install(lab)?;
    let mut peer = lab.start(&program)?;
    let stream = peer.connect_accepted()?;
    let mut check = Check::new(&stream, program.clone());
    check.finish();
    report.case("1a development layout", "accepted", "accepted", &check);

    // The proposed step 7 must not refuse an honest daemon.
    let before = check.before_hello();
    peer.ask(&format!("write {REPLY}"))?;
    let seventh = before.and_then(|_| check.reply_is_from_pinned(REPLY.len()));
    report.seventh("1a, then its reply", "accepted", "accepted", seventh);

    let start = Instant::now();
    for _ in 0..100 {
        let mut check = Check::new(&stream, program.clone());
        if check.finish().verdict() != "accepted" {
            return Err("a repeated check was refused".into());
        }
    }
    println!(
        "  (100 whole checks: {:.2} ms each)",
        start.elapsed().as_secs_f64() * 10.0
    );

    // The app checks right after `connect`, maybe before the daemon accepts.
    let waiting = peer.connect()?;
    let mut check = Check::new(&waiting, program);
    check.finish();
    let before = check.before_hello();
    peer.ask("accept")?;
    peer.ask(&format!("write {REPLY}"))?;
    let seventh = before.and_then(|_| check.reply_is_from_pinned(REPLY.len()));
    report.case(
        "1b before the daemon accepts",
        "accepted",
        "accepted",
        &check,
    );
    report.seventh(
        "1b, then it accepts and replies",
        "accepted",
        "accepted",
        seventh,
    );

    for (name, sealed) in [
        ("1c stable layout", false),
        ("1d stable layout, bundle signed ad hoc", true),
    ] {
        let root = lab.folder()?;
        let program = stable_install(lab, &root, Some("atrium"))?;
        if sealed {
            sign(&bundle_of(&program), &[])?;
        }
        let mut peer = lab.start(&program)?;
        let stream = peer.connect_accepted()?;
        let mut check = Check::new(&stream, program);
        check.finish();
        report.case(name, "accepted", "accepted", &check);
    }

    let program = dev_install(lab)?;
    sign(&program, &["--options", "runtime"])?;
    let mut peer = lab.start(&program)?;
    let stream = peer.connect_accepted()?;
    let mut check = Check::new(&stream, program);
    check.finish();
    report.case(
        "1e hardened runtime, signed ad hoc",
        "accepted",
        "accepted",
        &check,
    );
    Ok(())
}

// --- 1, through links --------------------------------------------------------

fn links(lab: &mut Lab, var: &TempDir, report: &mut Report) -> Result<()> {
    report.section("1, started through other paths");
    let mut started: Vec<(&str, PathBuf, PathBuf)> = Vec::new();

    let real = dev_install(lab)?;
    let inside = real.strip_prefix(&lab.tmp.real)?.to_owned();
    started.push(("1f through /tmp", lab.tmp.given.join(&inside), real.clone()));

    let in_var = var.real.join("atriumd");
    lab.install(&in_var)?;
    started.push(("1g through /var", var.given.join("atriumd"), in_var));

    let folder = lab.folder()?;
    symlink(real.parent().ok_or("no folder")?, folder.join("link"))?;
    started.push((
        "1h through a linked folder",
        folder.join("link/atriumd"),
        real.clone(),
    ));

    let data = Path::new("/System/Volumes/Data").join(real.strip_prefix("/")?);
    started.push(("1i through the data volume's own path", data, real.clone()));

    let upper = real.with_file_name("ATRIUMD");
    if upper.exists() {
        started.push(("1j in another letter case", upper, real));
    } else {
        println!("- 1j not run: this volume is case-sensitive");
    }

    for (name, start_as, real) in started {
        let mut peer = lab.start(&start_as)?;
        let stream = peer.connect_accepted()?;
        let mut check = Check::new(&stream, real.clone());
        check.finish();
        println!(
            "  (started as {})",
            report.hide(&start_as.display().to_string())
        );
        report.case(name, "accepted", "accepted", &check);
        // How the app could spell its own folder the way the kernel does.
        let resolved = start_as.canonicalize()? == real;
        report.fact(
            &format!("{name}: canonicalize gives the kernel's path"),
            if name.starts_with("1i") {
                "false"
            } else {
                "true"
            },
            resolved,
        );
        let opened = mac::path_of_file(&std::fs::File::open(&start_as)?)? == real;
        report.fact(
            &format!("{name}: F_GETPATH gives the kernel's path"),
            "true",
            opened,
        );
    }

    // The kernel keeps one name per file, the one last looked up.
    let first = dev_install(lab)?;
    let second = first.with_file_name("atriumd-0123456789abcdef");
    std::fs::hard_link(&first, &second)?;
    let mut peer = lab.start(&first)?;
    let stream = peer.connect_accepted()?;
    let mut check = Check::new(&stream, first.clone());
    check.finish();
    report.case(
        "1k a second hard link to the file",
        "accepted",
        "accepted",
        &check,
    );
    Command::new(&second)
        .arg("--nonsense")
        .stderr(Stdio::null())
        .status()?;
    std::fs::File::open(&second)?.read_exact(&mut [0; 4])?;
    let mut check = Check::new(&stream, first);
    check.finish();
    report.case(
        "1l the same, after the other name was used",
        NOT_STATED,
        "refused at path shape",
        &check,
    );
    Ok(())
}

// --- 2. Replaced binary ------------------------------------------------------

fn replaced(lab: &mut Lab, report: &mut Report) -> Result<()> {
    report.section("2. Replaced binary");
    for (name, until, expected) in [
        (
            "2a replaced by rename before the check",
            None,
            "refused at 5",
        ),
        (
            "2b replaced by rename after step 3",
            Some(Step::Shape),
            "refused at 5",
        ),
        (
            "2c replaced by rename after step 4",
            Some(Step::OpenFile),
            "accepted",
        ),
    ] {
        let program = dev_install(lab)?;
        let mut peer = lab.start(&program)?;
        let stream = peer.connect_accepted()?;
        let mut check = Check::new(&stream, program.clone());
        if let Some(until) = until {
            check.run_to(until);
        }
        let new = program.with_extension("new");
        lab.install(&new)?;
        std::fs::rename(&new, &program)?;
        check.finish();
        // 2c: the opened file is still the one the process runs, so the
        // check says what was true when it opened it.
        let wanted = if until == Some(Step::OpenFile) {
            "accepted"
        } else {
            "refused"
        };
        report.case(name, wanted, expected, &check);
    }

    let program = dev_install(lab)?;
    let mut peer = lab.start(&program)?;
    let stream = peer.connect_accepted()?;
    std::fs::remove_file(&program)?;
    let mut check = Check::new(&stream, program);
    check.finish();
    report.case(
        "2d deleted, nothing in its place",
        "refused",
        "refused at 3",
        &check,
    );

    for (name, valid, expected) in [
        (
            "2e overwritten in place with another build",
            true,
            "accepted",
        ),
        (
            "2f overwritten in place with no program",
            false,
            "refused at 3",
        ),
    ] {
        let program = dev_install(lab)?;
        let other = program.with_file_name("other");
        lab.install(&other)?;
        sign(&other, &["--identifier", "another-build"])?;
        let mut bytes = std::fs::read(&other)?;
        if !valid {
            bytes.iter_mut().for_each(|byte| *byte ^= 0xff);
        }
        let mut peer = lab.start(&program)?;
        let stream = peer.connect_accepted()?;
        // Opens the same file, truncates it and writes: the inode stays.
        std::fs::write(&program, bytes)?;
        let mut check = Check::new(&stream, program.clone());
        check.finish();
        report.case(name, NOT_STATED, expected, &check);
        if let Some(token) = check.token {
            let validity = mac::code_validity(&token);
            println!("  (SecCodeCheckValidity says {validity:?})");
        }
        println!(
            "  (the running peer: {})",
            match peer.ended_within(Duration::from_millis(500))? {
                Some(status) => format!("ended, {status}"),
                None => format!("answers: {}", peer.ask("ping").is_ok()),
            }
        );
        // With no arguments the peer complains and ends.
        let again = Command::new(&program).stderr(Stdio::null()).status();
        println!("  (a new start from that file: {again:?})");
    }
    Ok(())
}

// --- 4. Same pid, new program ------------------------------------------------

fn same_pid(lab: &mut Lab, report: &mut Report) -> Result<()> {
    report.section("4. Same pid, new program");
    // (case, the step before the exec, exec the same file?, expected)
    for (name, until, same_file, expected) in [
        ("4a exec after step 1", Step::Token, true, "refused at 2"),
        (
            "4b exec of another program after step 2",
            Step::Generation,
            false,
            "refused at 3",
        ),
        (
            "4c exec of the same file after step 2",
            Step::Generation,
            true,
            "refused at 3",
        ),
        (
            "4d exec of another program after step 4",
            Step::OpenFile,
            false,
            "refused at 5",
        ),
        (
            "4e exec of the same file after step 4",
            Step::OpenFile,
            true,
            "refused at 6",
        ),
        (
            "4f exec of another program after step 5",
            Step::Mapping,
            false,
            "refused at 6",
        ),
    ] {
        let program = dev_install(lab)?;
        let other = program.with_file_name("bystander");
        lab.install(&other)?;
        let mut peer = lab.start(&program)?;
        let stream = peer.connect_accepted()?;
        let mut check = Check::new(&stream, program.clone());
        check.run_to(until);
        let next = if same_file { &program } else { &other };
        peer.exec(lab, "exec-keep", next)?;
        check.finish();
        report.case(name, "refused", expected, &check);
    }
    Ok(())
}

// --- 5. Wrong file facts -----------------------------------------------------

fn file_facts(lab: &mut Lab, report: &mut Report) -> Result<()> {
    report.section("5. Wrong file facts");
    for (name, mode) in [("5a group-writable", 0o775), ("5b world-writable", 0o757)] {
        let program = dev_install(lab)?;
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(mode))?;
        let mut peer = lab.start(&program)?;
        let stream = peer.connect_accepted()?;
        let mut check = Check::new(&stream, program);
        check.finish();
        report.case(name, "refused", "refused at 4", &check);
    }

    // Started through the link: the kernel names the file, not the link.
    let folder = lab.folder()?;
    let real = folder.join("real");
    let program = folder.join("atriumd");
    lab.install(&real)?;
    symlink(&real, &program)?;
    let mut peer = lab.start(&program)?;
    let stream = peer.connect_accepted()?;
    let mut check = Check::new(&stream, program);
    check.finish();
    report.case(
        "5c started through a symlink",
        "refused",
        "refused at path shape",
        &check,
    );

    // The link takes the path's place between the lookup and the open, and
    // leads to the very file that runs.
    let program = dev_install(lab)?;
    let mut peer = lab.start(&program)?;
    let stream = peer.connect_accepted()?;
    let mut check = Check::new(&stream, program.clone());
    check.run_to(Step::Shape);
    let moved = program.with_file_name("moved");
    std::fs::rename(&program, &moved)?;
    symlink(&moved, &program)?;
    check.finish();
    report.case(
        "5d a symlink put there after step 3",
        "refused",
        "refused at 4",
        &check,
    );
    println!("- a foreign-owned file: not run, it needs root");
    Ok(())
}

// --- 6. Peer gone before step 1 ----------------------------------------------

fn peer_gone(lab: &mut Lab, report: &mut Report) -> Result<()> {
    report.section("6. Peer gone before step 1, a forked child holds the socket");
    let program = dev_install(lab)?;
    let mut peer = lab.start(&program)?;
    let stream = peer.connect_accepted()?;
    let mut child = peer.fork(lab)?;
    peer.exit()?;
    let mut check = Check::new(&stream, program.clone());
    check.finish();
    report.case(
        "6a not reaped yet (a zombie)",
        "refused",
        "refused at 1",
        &check,
    );
    peer.reap()?;
    let mut check = Check::new(&stream, program.clone());
    check.finish();
    report.case(
        "6b reaped, pid not reused",
        "refused",
        "refused at 1",
        &check,
    );
    child.ask(&format!("write {REPLY}"))?;
    let named = AuditToken::of_peer(stream.as_fd())?.pid();
    report.fact(
        "6c once the child wrote, the token names",
        "the child",
        if named == child.pid {
            "the child"
        } else {
            "another process"
        },
    );
    child.exit()?;
    Ok(())
}

// --- When the token is taken ---------------------------------------------------

fn token_timing(lab: &mut Lab, report: &mut Report) -> Result<()> {
    report.section("When the socket's token is taken");
    let program = dev_install(lab)?;

    // One process listens, its child accepts and reads.
    let mut peer = lab.start(&program)?;
    let mut child = peer.fork(lab)?;
    let names = |stream: &UnixStream, peer: &Peer, child: &Control| -> Result<&'static str> {
        let pid = AuditToken::of_peer(stream.as_fd())?.pid();
        Ok(match pid {
            _ if pid == peer.pid() => "the parent",
            _ if pid == child.pid => "the child",
            _ => "another process",
        })
    };
    let mut stream = peer.connect()?;
    let before = names(&stream, &peer, &child)?;
    report.fact(
        "parent listened, nobody accepted: the token names",
        "the parent",
        before,
    );
    child.ask("accept")?;
    let after = names(&stream, &peer, &child)?;
    report.fact("the child accepted: the token names", "the child", after);
    drop(stream);

    stream = peer.connect_accepted()?;
    let mut second = peer.fork(lab)?;
    let held = names(&stream, &peer, &second)?;
    report.fact(
        "parent accepted, its child only holds a copy: the token names",
        "the parent",
        held,
    );
    stream.write_all(HELLO)?;
    second.ask("read 5")?;
    let read = names(&stream, &peer, &second)?;
    report.fact("the child read: the token names", "the child", read);
    peer.ask(&format!("write {REPLY}"))?;
    let wrote = names(&stream, &peer, &second)?;
    report.fact("the parent wrote: the token names", "the parent", wrote);
    second.exit()?;
    child.exit()?;

    // Connected before, executed after: which pidversion does it give?
    let first = AuditToken::of_peer(stream.as_fd())?;
    peer.exec(lab, "exec-keep", &program)?;
    let second = AuditToken::of_peer(stream.as_fd())?;
    report.fact(
        "after an exec, the same connection's token has another pidversion",
        "true",
        first.pid() == second.pid() && first.pidversion() != second.pidversion(),
    );

    // A daemon that closes right after its reply.
    peer.ask(&format!("write {REPLY}"))?;
    peer.ask("close")?;
    let closed = match AuditToken::of_peer(stream.as_fd()) {
        Ok(_) => "a token".to_owned(),
        Err(error) if error.raw_os_error() == Some(libc::ENOTCONN) => "ENOTCONN".into(),
        Err(error) => error.to_string(),
    };
    report.fact(
        &format!(
            "the peer replied and closed (reply waiting: {}): the token is",
            mac::waiting(stream.as_fd())? == Waiting::Bytes
        ),
        "ENOTCONN",
        closed,
    );
    Ok(())
}

// --- The token's gap, shown ------------------------------------------------------

fn lent_socket(lab: &mut Lab, report: &mut Report) -> Result<()> {
    report.section("7. The connection is another process's (the token's gap)");
    let program = dev_install(lab)?;
    let stranger = program.with_file_name("stranger");
    lab.install(&stranger)?;
    let mut peer = lab.start(&stranger)?;
    let stream = peer.connect_accepted()?;
    let mut child = peer.fork(lab)?;
    // The stranger's own copy of the connection closes here.
    peer.exec(lab, "exec", &program)?;
    let mut check = Check::new(&stream, program);
    check.finish();
    report.case(
        "7a a stranger's child holds it; the stranger became the real atriumd",
        "refused",
        "accepted",
        &check,
    );
    child.ask(&format!("write {REPLY}"))?;
    let seventh = check.reply_is_from_pinned(REPLY.len());
    report.seventh("7a, then the child's reply", "refused", "refused", seventh);
    child.exit()?;

    // Reading the token after the reply isn't enough alone: this reply was
    // sent before the pinned generation existed.
    let program = dev_install(lab)?;
    let stranger = program.with_file_name("stranger");
    lab.install(&stranger)?;
    let mut peer = lab.start(&stranger)?;
    let stream = peer.connect_accepted()?;
    let child = peer.fork(lab)?;
    peer.ask(&format!("write {REPLY}"))?;
    peer.exec(lab, "exec", &program)?;
    let mut check = Check::new(&stream, program);
    check.finish();
    report.case(
        "7b the stranger replied first, then became the real atriumd",
        "refused",
        "accepted",
        &check,
    );
    let quiet = check.nothing_waiting();
    report.seventh(
        "7b, nothing may wait before Hello",
        "refused",
        "refused",
        quiet,
    );
    let late = check.reply_is_from_pinned(REPLY.len());
    report.fact(
        "7b, the token after the reply alone would refuse it",
        "false",
        late.is_err(),
    );
    child.exit()?;
    Ok(())
}

/// What a stranger leaves behind: the pinned process is a real `atriumd` that
/// inherited the connection, and the child holds it too.
struct Inherited {
    program: PathBuf,
    peer: Peer,
    child: Control,
}

/// A stranger accepts, forks a child, then becomes the real `atriumd` with the
/// connection as descriptor `fd`. `mode` is how the stand-in starts.
fn inherited(lab: &mut Lab, fd: i32, mode: &str) -> Result<(Inherited, UnixStream)> {
    let program = dev_install(lab)?;
    let stranger = program.with_file_name("stranger");
    lab.install(&stranger)?;
    let mut peer = lab.start(&stranger)?;
    let stream = peer.connect_accepted()?;
    let child = peer.fork(lab)?;
    peer.exec(lab, &format!("exec-as {fd} {mode}"), &program)?;
    let one = Inherited {
        program,
        peer,
        child,
    };
    Ok((one, stream))
}

impl Inherited {
    /// The app says `Hello`, and the child forges the reply.
    fn forge(&mut self, mut stream: &UnixStream) -> Result<()> {
        stream.write_all(HELLO)?;
        self.child.ask(&format!("read {}", HELLO.len()))?;
        self.child.ask(&format!("write {REPLY}"))?;
        Ok(())
    }
}

/// The token names the last user, not the last sender, so a write that the
/// pinned process makes without knowing it names it again.
fn standard_streams(lab: &mut Lab, report: &mut Report) -> Result<()> {
    report.section("7. The connection is atriumd's standard error");
    let (mut one, stream) = inherited(lab, 2, "idle")?;
    let mut check = Check::new(&stream, one.program.clone());
    check.finish();
    report.case(
        "7c a stranger became the real atriumd, with the connection as its standard error",
        "refused",
        "accepted",
        &check,
    );
    report.seventh(
        "7c, nothing may wait before Hello",
        "accepted",
        "accepted",
        check.nothing_waiting(),
    );
    let streams = check.not_a_standard_stream();
    one.forge(&stream)?;
    let logged = one.peer.ask("say 2 log")?;
    let token = check.reply_is_from_pinned(REPLY.len());
    report.seventh(
        "7c, the child's reply, then one log line of atriumd: the token alone",
        "refused",
        "accepted",
        token,
    );
    report.seventh("7c, the standard streams", "refused", "refused", streams);
    let left = rest(&stream)?;
    report.fact(
        "7c, the log line's bytes written, and bytes after the reply",
        "3 and 3",
        format!("{logged} and {left}"),
    );

    // With the socket full, the log line leaves no trace.
    let (mut one, stream) = inherited(lab, 2, "idle")?;
    let mut check = Check::new(&stream, one.program.clone());
    six_accept(&mut check)?;
    let before = check.before_hello();
    one.forge(&stream)?;
    let filled: usize = one.child.ask("fill")?.parse()?;
    let logged = one.peer.ask("say 2 log")?;
    let token = check.reply_is_from_pinned(REPLY.len());
    report.seventh(
        "7d the same with the socket full: the token alone",
        "refused",
        "accepted",
        token,
    );
    report.seventh("7d, the standard streams", "refused", "refused", before);
    let left = rest(&stream)?;
    println!("  (filled {filled}, the log line: {logged}, left {left})");
    report.fact(
        "7d, the log line fails with EAGAIN and adds no byte",
        "true",
        logged == format!("errno {}", libc::EAGAIN) && left == filled,
    );

    let (mut one, stream) = inherited(lab, 2, "hardened")?;
    let mut check = Check::new(&stream, one.program.clone());
    check.finish();
    let before = check.before_hello();
    one.forge(&stream)?;
    one.peer.ask("say 2 log")?;
    let token = check.reply_is_from_pinned(REPLY.len());
    report.case(
        "7e the same, but atriumd gives up inherited sockets in `main`",
        "refused",
        "accepted",
        &check,
    );
    report.seventh(
        "7e, the whole step",
        "refused",
        "refused",
        before.and(token),
    );
    Ok(())
}

/// Runs the six steps where only step 7's answer is a row of the table. The row
/// would mean nothing if they had refused already.
fn six_accept(check: &mut Check) -> Result<()> {
    match check.finish().verdict() {
        verdict if verdict == "accepted" => Ok(()),
        verdict => Err(format!("the six steps: {verdict}").into()),
    }
}

/// How many bytes are left to read.
fn rest(mut stream: &UnixStream) -> Result<usize> {
    stream.set_nonblocking(true)?;
    let mut bytes = Vec::new();
    match stream.read_to_end(&mut bytes) {
        Err(e) if e.kind() != std::io::ErrorKind::WouldBlock => Err(e.into()),
        _ => Ok(bytes.len()),
    }
}

/// An inherited connection that isn't a standard stream is only used if
/// `atriumd` is led to it by name. Any use will do, and opening it is none.
fn other_descriptors(lab: &mut Lab, report: &mut Report) -> Result<()> {
    report.section("7. The connection is another descriptor of atriumd");
    // (what atriumd does with the file, whether that names it in the token)
    for (how, names_it) in [
        ("write", true),
        ("read", true),
        ("select", false),
        ("poll", true),
        ("open", false),
    ] {
        let (_, seventh, used) = used_by_name(lab, "idle", how)?;
        report.seventh(
            &format!("7f it is descriptor 20, and atriumd uses a file named /dev/fd/20: {how}"),
            "refused",
            if names_it { "accepted" } else { "refused" },
            seventh,
        );
        println!("  (the call answered: {used:?})");
    }
    for how in ["write", "read", "select", "poll"] {
        let (_, seventh, used) = used_by_name(lab, "hardened", how)?;
        report.seventh(
            &format!("7g the same, but atriumd gives up inherited sockets in `main`: {how}"),
            "refused",
            "refused",
            seventh,
        );
        println!("  (the call answered: {used:?})");
    }

    // The rule itself, when standard streams are closed or a socket.
    let (mut one, _stream) = inherited(lab, 2, "bare")?;
    for (fd, was) in [(0, "closed"), (1, "closed"), (2, "a socket")] {
        report.fact(
            &format!("the rule for inherited sockets, descriptor {fd} was {was}: it is now"),
            "/dev/null",
            one.peer.ask(&format!("what {fd}"))?,
        );
    }
    let (mut one, _stream) = inherited(lab, 20, "hardened")?;
    report.fact(
        "the rule for inherited sockets, descriptor 20 was a socket: it is now",
        "closed",
        one.peer.ask("what 20")?,
    );
    report.fact(
        "a socket above 5000 other descriptors is found",
        "true",
        one.peer.ask("many 5000")?,
    );
    let program = one.program.clone();
    one.peer.exec(lab, "exec-closed", &program)?;
    for fd in 0..=2 {
        report.fact(
            &format!("started with descriptor {fd} closed, a Rust program finds in `main`"),
            "/dev/null",
            one.peer.ask(&format!("what {fd}"))?,
        );
    }
    Ok(())
}

/// The whole step 7 while `atriumd`, with the connection as descriptor 20,
/// uses `/dev/fd/20` after the forged reply.
fn used_by_name(
    lab: &mut Lab,
    mode: &str,
    how: &str,
) -> Result<(Inherited, Seventh, Result<String>)> {
    let (mut one, stream) = inherited(lab, 20, mode)?;
    let mut check = Check::new(&stream, one.program.clone());
    six_accept(&mut check)?;
    let before = check.before_hello();
    one.forge(&stream)?;
    let used = one.peer.ask(&format!("use {how} /dev/fd/20"));
    let seventh = before.and_then(|_| check.reply_is_from_pinned(REPLY.len()));
    Ok((one, seventh, used))
}

/// Can a program be made to write on standard error before its `main`?
fn before_main(lab: &mut Lab, report: &mut Report) -> Result<()> {
    report.section("Output before `main`, by environment variable");
    for (signed, dyld) in [("linker-signed", "true"), ("hardened runtime", "false")] {
        let program = dev_install(lab)?;
        if signed == "hardened runtime" {
            sign(&program, &["--options", "runtime"])?;
        }
        for (variable, expected) in [
            ("UNRELATED", "false"),
            ("DYLD_PRINT_LIBRARIES", dyld),
            ("OBJC_HELP", "true"),
        ] {
            let output = Command::new(&program)
                .arg("quiet")
                .env(variable, "1")
                .stdin(Stdio::null())
                .output()?;
            report.fact(
                &format!("{signed}, {variable}=1: it writes on standard error before `main`"),
                expected,
                !output.stderr.is_empty(),
            );
        }
        // The same output, sent to a file by name.
        let named = program.with_file_name("named");
        std::fs::write(&named, "")?;
        Command::new(&program)
            .arg("quiet")
            .env("DYLD_PRINT_LIBRARIES", "1")
            .env("DYLD_PRINT_TO_FILE", &named)
            .stdin(Stdio::null())
            .output()?;
        report.fact(
            &format!("{signed}, DYLD_PRINT_TO_FILE: it writes to a named file before `main`"),
            dyld,
            std::fs::metadata(&named)?.len() > 0,
        );
    }
    Ok(())
}

// --- 9. How the handshake ends -----------------------------------------------------

fn handshake(lab: &mut Lab, report: &mut Report) -> Result<()> {
    report.section("9. A peer that closes or refuses");
    let program = dev_install(lab)?;

    let mut peer = lab.start(&program)?;
    let stream = peer.connect_accepted()?;
    let mut check = Check::new(&stream, program.clone());
    six_accept(&mut check)?;
    peer.ask("close")?;
    report.seventh(
        "9a an honest daemon closes before Hello",
        "disconnected",
        "disconnected",
        check.before_hello(),
    );

    let stream = peer.connect_accepted()?;
    let mut check = Check::new(&stream, program.clone());
    six_accept(&mut check)?;
    peer.ask(&format!("write {REFUSAL}"))?;
    peer.ask("close")?;
    report.seventh(
        "9b an honest daemon refuses before it read Hello, and closes",
        NOT_STATED,
        "refused",
        check.before_hello(),
    );
    report.seventh(
        "9b, the standard streams alone, without looking for bytes first",
        NOT_STATED,
        "disconnected",
        check.not_a_standard_stream(),
    );

    // (case, what the daemon does after the refusal, wanted, expected)
    for (name, then, wanted, expected) in [
        (
            "9c an honest daemon reads Hello, refuses, and closes only its sending half",
            "half-close",
            "accepted",
            "accepted",
        ),
        (
            "9d the same, but it closes at once",
            "close",
            NOT_STATED,
            "refused",
        ),
    ] {
        let stream = peer.connect_accepted()?;
        let mut check = Check::new(&stream, program.clone());
        six_accept(&mut check)?;
        let before = check.before_hello();
        (&stream).write_all(HELLO)?;
        peer.ask(&format!("read {}", HELLO.len()))?;
        peer.ask(&format!("write {REFUSAL}"))?;
        peer.ask(then)?;
        let seventh = before.and_then(|_| check.reply_is_from_pinned(REFUSAL.len()));
        report.seventh(name, wanted, expected, seventh);
    }

    // 7a with a forged refusal. The child's close hides who sent it.
    let stranger = program.with_file_name("stranger");
    lab.install(&stranger)?;
    let mut peer = lab.start(&stranger)?;
    let stream = peer.connect_accepted()?;
    let mut child = peer.fork(lab)?;
    peer.exec(lab, "exec", &program)?;
    let mut check = Check::new(&stream, program);
    six_accept(&mut check)?;
    let before = check.before_hello();
    (&stream).write_all(HELLO)?;
    child.ask(&format!("read {}", HELLO.len()))?;
    child.ask(&format!("write {REFUSAL}"))?;
    child.ask("close")?;
    report.fact(
        "9e a stranger's child forged a refusal and closed: the token is ENOTCONN, as in 9d",
        "true",
        AuditToken::of_peer(stream.as_fd())
            .is_err_and(|e| e.raw_os_error() == Some(libc::ENOTCONN)),
    );
    let seventh = before.and_then(|_| check.reply_is_from_pinned(REFUSAL.len()));
    report.seventh("9e, the whole step", "refused", "refused", seventh);
    child.exit()?;
    Ok(())
}

// --- How a program finds its own path ------------------------------------------------

fn own_path(lab: &mut Lab, report: &mut Report) -> Result<()> {
    report.section("A program's own path");
    let data = |path: &Path| -> Result<PathBuf> {
        Ok(Path::new("/System/Volumes/Data").join(path.strip_prefix("/")?))
    };
    let program = dev_install(lab)?;
    for (name, start_as) in [
        ("started as given", program.clone()),
        (
            "started through the data volume's own path",
            data(&program)?,
        ),
    ] {
        let mut peer = lab.start(&start_as)?;
        for (call, command) in [
            ("proc_pidpath(getpid())", "own-path"),
            ("F_GETPATH on current_exe()", "own-file"),
        ] {
            report.fact(
                &format!("{name}: {call} gives the kernel's path"),
                "true",
                peer.ask(command)? == program.display().to_string(),
            );
        }
    }

    // What each call says once the file at that path changed.
    for (name, replaced, by_process, by_file) in [
        ("replaced by rename", true, "the path", "the path"),
        ("deleted", false, "error", "error"),
    ] {
        let program = dev_install(lab)?;
        let mut peer = lab.start(&program)?;
        if replaced {
            let new = program.with_extension("new");
            lab.install(&new)?;
            std::fs::rename(&new, &program)?;
        } else {
            std::fs::remove_file(&program)?;
        }
        for (call, command, expected) in [
            ("proc_pidpath(getpid())", "own-path", by_process),
            ("F_GETPATH on current_exe()", "own-file", by_file),
        ] {
            let answer = peer.ask(command);
            println!("  ({})", report.hide(&format!("{answer:?}")));
            let observed = match answer {
                Ok(path) if path == program.display().to_string() => "the path".into(),
                Ok(path) => path,
                Err(_) => "error".into(),
            };
            report.fact(&format!("{name} while it runs: {call}"), expected, observed);
        }
    }
    Ok(())
}

// --- What SecCodeCopyPath returns --------------------------------------------------

fn code_paths(lab: &mut Lab, report: &mut Report) -> Result<()> {
    report.section("What SecCodeCopyPath returns");
    for (name, main_program, security) in [
        (
            "atriumd next to the bundle's main program",
            Some("atrium"),
            "the program",
        ),
        (
            "atriumd, Info.plist without CFBundleExecutable",
            None,
            "the program",
        ),
        (
            "atriumd as the bundle's main program",
            Some("atriumd"),
            "the bundle",
        ),
    ] {
        let root = lab.folder()?;
        let program = stable_install(lab, &root, main_program)?;
        let mut peer = lab.start(&program)?;
        let stream = peer.connect_accepted()?;
        let token = AuditToken::of_peer(stream.as_fd())?;
        let which = |path: PathBuf| match path {
            path if path == program => "the program".to_owned(),
            path if path == bundle_of(&program) => "the bundle".to_owned(),
            path => path.display().to_string(),
        };
        report.fact(
            &format!("SecCodeCopyPath, {name}"),
            security,
            which(mac::code_path(&token)?),
        );
        report.fact(
            &format!("proc_pidpath_audittoken, {name}"),
            "the program",
            which(mac::token_path(&token)?),
        );
        peer.exec(lab, "exec", &program)?;
        let stale = mac::token_path(&token).err().and_then(|e| e.raw_os_error());
        report.fact(
            "proc_pidpath_audittoken after an exec, with the old token, is ESRCH",
            "true",
            stale == Some(libc::ESRCH),
        );
    }
    Ok(())
}

// --- The lowest executable region ----------------------------------------------------

fn regions(lab: &mut Lab, report: &mut Report) -> Result<()> {
    report.section("The lowest file-backed executable region");
    let program = dev_install(lab)?;
    let mut main_first = 0;
    let mut nexts: BTreeMap<String, usize> = BTreeMap::new();
    let (mut lowest, mut highest) = (u64::MAX, 0);
    for _ in 0..LAUNCHES {
        let peer = lab.start(&program)?;
        let found = mac::executable_regions(peer.pid(), 2)?;
        let first = found.first().ok_or("no executable region")?;
        main_first += usize::from(first.path == program);
        lowest = lowest.min(first.address);
        highest = highest.max(first.address);
        let next = found
            .get(1)
            .map_or("none".into(), |r| r.path.display().to_string());
        *nexts.entry(report.hide(&next)).or_default() += 1;
    }
    report.fact(
        &format!("of {LAUNCHES} starts, the main program was lowest in"),
        &LAUNCHES.to_string(),
        main_first,
    );
    println!("  (it was mapped from {lowest:#x} to {highest:#x}; next above it: {nexts:?})");

    // What the process maps itself.
    let other = program.with_file_name("library");
    lab.install(&other)?;
    // The kernel maps a file executable only once it knows its signature,
    // which a start gives it.
    lab.start(&other)?;
    let mut peer = lab.start(&program)?;
    let stream = peer.connect_accepted()?;
    let main = mac::executable_regions(peer.pid(), 1)?[0].address;
    let placed = peer.ask(&format!("map {} 0 200", other.display()))?;
    let below = addresses(&placed)?.iter().filter(|a| **a < main).count();
    report.fact(
        "of 200 later mappings placed by the kernel, below the main program",
        "0",
        below,
    );
    let mut check = Check::new(&stream, program.clone());
    check.finish();
    report.case("8a after those mappings", "accepted", "accepted", &check);

    // Page zero ends where the main program starts, so there is no room below.
    for below in [0x4000, 0x10_0000] {
        let mut peer = lab.start(&program)?;
        let main = mac::executable_regions(peer.pid(), 1)?[0].address;
        let hint = main - below;
        let answer = peer.ask(&format!("map {} {hint:x} 1", other.display()));
        report.fact(
            &format!("a process can map a file {below:#x} bytes below its main program"),
            "false",
            answer.is_ok(),
        );
        if let Err(error) = answer {
            println!("  ({})", report.hide(&error.to_string()));
        }
    }

    for arch in ["-arm64e", "-x86_64"] {
        system_program(report, arch)?;
    }
    Ok(())
}

/// The same question for a system program, and for an Intel one under
/// Rosetta when this Mac has it.
fn system_program(report: &mut Report, arch: &str) -> Result<()> {
    let mut child = Command::new("/usr/bin/arch")
        .args([arch, "/bin/cat"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    // `arch` becomes `cat` by exec, which then waits for its input. Give the
    // loader time to finish.
    std::thread::sleep(Duration::from_millis(500));
    if child.try_wait()?.is_some() {
        println!("- /bin/cat {arch}: not run, this Mac can't start it");
        return Ok(());
    }
    let found = mac::executable_regions(child.id() as i32, 3);
    drop(child.stdin.take());
    child.wait()?;
    let found: Vec<String> = found?
        .iter()
        .map(|r| format!("{} at {:#x}", r.path.display(), r.address))
        .collect();
    println!("  (/bin/cat {arch}: {})", found.join(", "));
    let first = found.first().is_some_and(|r| r.starts_with("/bin/cat at"));
    report.fact(
        &format!("/bin/cat {arch}: the main program is lowest"),
        "true",
        first,
    );
    Ok(())
}

fn addresses(answer: &str) -> Result<Vec<u64>> {
    Ok(answer
        .split_whitespace()
        .map(|a| u64::from_str_radix(a, 16))
        .collect::<std::result::Result<_, _>>()?)
}

// --- PROC_PIDUNIQIDENTIFIERINFO ------------------------------------------------------

fn uniqid(lab: &mut Lab, report: &mut Report) -> Result<()> {
    report.section("PROC_PIDUNIQIDENTIFIERINFO");
    let program = dev_install(lab)?;
    let mut peer = lab.start(&program)?;
    let stream = peer.connect_accepted()?;
    let token = AuditToken::of_peer(stream.as_fd())?;
    // `unique_info` refuses any size but 56.
    let before = mac::unique_info(peer.pid())?;
    report.fact("it answers 56 bytes", "true", true);
    let matches = before.p_idversion == token.pidversion();
    report.fact("p_idversion is the token's pidversion", "true", matches);
    let own = mac::unique_info(std::process::id() as i32)?;
    let parent = before.p_puniqueid == own.p_uniqueid;
    report.fact("p_puniqueid is the runner's p_uniqueid", "true", parent);
    let ppidversion = before.p_orig_ppidversion == own.p_idversion;
    report.fact(
        "p_orig_ppidversion is the runner's p_idversion",
        "true",
        ppidversion,
    );
    peer.exec(lab, "exec", &program)?;
    let after = mac::unique_info(peer.pid())?;
    report.fact(
        "an exec changes p_idversion and keeps p_uniqueid",
        "true",
        after.p_idversion != before.p_idversion && after.p_uniqueid == before.p_uniqueid,
    );
    peer.exit()?;
    std::thread::sleep(Duration::from_millis(50));
    let gone = mac::unique_info(peer.pid())
        .err()
        .and_then(|e| e.raw_os_error());
    report.fact("a zombie gives ESRCH", "true", gone == Some(libc::ESRCH));
    Ok(())
}

// --- 3 and 6. Reused pid ---------------------------------------------------------------

/// One turn of the pid counter serves every case: each check is paused, its
/// peer is gone, and the turn gives all their pids to new processes.
fn reused_pid(lab: &mut Lab, report: &mut Report) -> Result<()> {
    report.section("3 and 6. Reused pid");

    struct Paused {
        program: PathBuf,
        other: PathBuf,
        peer: Peer,
        stream: UnixStream,
        orphan: Option<Control>,
    }
    let mut paused = Vec::new();
    // 6e starts as another program, so a stranger's child holds its socket.
    for (orphan, stranger) in [
        (false, false),
        (false, false),
        (false, false),
        (true, false),
        (true, true),
    ] {
        let program = dev_install(lab)?;
        let other = program.with_file_name("bystander");
        lab.install(&other)?;
        let mut peer = lab.start(if stranger { &other } else { &program })?;
        let stream = peer.connect_accepted()?;
        let orphan = if orphan { Some(peer.fork(lab)?) } else { None };
        paused.push(Paused {
            program,
            other,
            peer,
            stream,
            orphan,
        });
    }
    let [a, b, c, d, e] = &mut paused[..] else {
        return Err("five setups".into());
    };
    let mut check_a = Check::new(&a.stream, a.program.clone());
    check_a.run_to(Step::Token);
    let mut check_b = Check::new(&b.stream, b.program.clone());
    check_b.run_to(Step::Shape);
    let mut check_c = Check::new(&c.stream, c.program.clone());
    check_c.run_to(Step::Shape);
    for one in [
        &mut a.peer,
        &mut b.peer,
        &mut c.peer,
        &mut d.peer,
        &mut e.peer,
    ] {
        one.reap()?;
    }

    let wanted = [
        (a.peer.pid(), a.program.as_path()),
        (b.peer.pid(), b.other.as_path()),
        (c.peer.pid(), c.program.as_path()),
        (d.peer.pid(), d.other.as_path()),
        (e.peer.pid(), e.program.as_path()),
    ];
    let turn = lab.reuse(&wanted)?;
    let caught: Vec<bool> = turn.caught.iter().map(Option::is_some).collect();
    println!(
        "  ({} of 5 pids came round after {} starts in {:.0} s; limit {} starts or {} min)",
        caught.iter().filter(|c| **c).count(),
        turn.starts,
        turn.took.as_secs_f64(),
        lab::MAX_STARTS,
        lab::MAX_TURN.as_secs() / 60,
    );

    let mut real = |index: usize, name: &str, wanted: &str, expected: &str, check: &mut Check| {
        if caught[index] {
            check.finish();
            report.case(name, wanted, expected, check);
        } else {
            println!("- {name}: the pid never came round");
            report.failures += 1;
        }
    };
    real(
        0,
        "3a reused after step 1, by the same program",
        "refused",
        "refused at 2",
        &mut check_a,
    );
    real(
        1,
        "3b reused after step 3, by another program",
        "refused",
        "refused at 5",
        &mut check_b,
    );
    real(
        2,
        "3c reused after step 3, by the same program",
        "refused",
        "refused at 6",
        &mut check_c,
    );
    let mut check_d = Check::new(&d.stream, d.program.clone());
    real(
        3,
        "6d gone and reused by another program before step 1, a child holds the socket",
        "refused",
        "refused at path shape",
        &mut check_d,
    );
    let mut check_e = Check::new(&e.stream, e.program.clone());
    real(
        4,
        "6e a stranger is gone, its pid reused by a real atriumd, its child holds the socket",
        "refused",
        "accepted",
        &mut check_e,
    );
    if caught[4] {
        let child = e.orphan.as_mut().ok_or("an orphan")?;
        child.ask(&format!("write {REPLY}"))?;
        let seventh = check_e.reply_is_from_pinned(REPLY.len());
        report.seventh("6e, then the child's reply", "refused", "refused", seventh);
    }
    for orphan in [d.orphan.take(), e.orphan.take()].into_iter().flatten() {
        orphan.exit()?;
    }
    Ok(())
}

// --- Installs ------------------------------------------------------------------------

/// `<dir>/atriumd`.
fn dev_install(lab: &mut Lab) -> Result<PathBuf> {
    let program = lab.folder()?.join("atriumd");
    lab.install(&program)?;
    Ok(program)
}

/// `<root>/<40-hex>/Atrium.app` with both programs (S17). `main_program` is
/// what its Info.plist names.
fn stable_install(lab: &Lab, root: &Path, main_program: Option<&str>) -> Result<PathBuf> {
    let contents = root.join(COMMIT).join("Atrium.app/Contents");
    let programs = contents.join("MacOS");
    make_dir(&programs)?;
    let executable = main_program.map_or(String::new(), |name| {
        format!("<key>CFBundleExecutable</key><string>{name}</string>")
    });
    std::fs::write(
        contents.join("Info.plist"),
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>dev.atrium.s16-spike</string>
<key>CFBundlePackageType</key><string>APPL</string>
{executable}</dict></plist>
"#
        ),
    )?;
    lab.install(&programs.join("atrium"))?;
    lab.install(&programs.join("atriumd"))?;
    Ok(programs.join("atriumd"))
}

fn bundle_of(program: &Path) -> PathBuf {
    program.ancestors().nth(3).unwrap_or(program).to_owned()
}

/// Signs ad hoc: no identity and no keychain.
fn sign(path: &Path, options: &[&str]) -> Result<()> {
    let output = Command::new("/usr/bin/codesign")
        .args(["--force", "--deep", "--sign", "-"])
        .args(options)
        .arg(path)
        .output()?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).into_owned().into());
    }
    Ok(())
}

// --- The report -------------------------------------------------------------------------

#[derive(Default)]
struct Report {
    rows: Vec<[String; 5]>,
    facts: Vec<[String; 3]>,
    /// Paths that name this Mac or its user, and what is printed instead.
    secrets: Vec<(String, &'static str)>,
    failures: u32,
}

impl Report {
    fn secret(&mut self, path: &Path, name: &'static str) {
        self.secrets.push((path.display().to_string(), name));
    }

    fn hide(&self, text: &str) -> String {
        self.secrets
            .iter()
            .fold(text.to_owned(), |text, (path, name)| {
                text.replace(path, name)
            })
    }

    fn section(&self, title: &str) {
        println!("\n## {title}");
    }

    fn case(&mut self, name: &str, contract: &str, expected: &str, check: &Check) {
        println!("- {name}");
        for (step, result) in &check.done {
            let (mark, text) = match result {
                Ok(text) => ("ok", text),
                Err(text) => ("REFUSED", text),
            };
            println!("    {step}: {mark}: {}", self.hide(text));
        }
        let why = match check.done.last() {
            Some((_, Err(why))) => self.hide(why),
            _ => String::new(),
        };
        self.row(name, contract, expected, &check.verdict(), why);
    }

    /// The proposed step 7, or the part of it that `name` says.
    fn seventh(&mut self, name: &str, wanted: &str, expected: &str, result: Seventh) {
        let (observed, why) = match result {
            Ok(text) => ("accepted", text),
            Err(Not::Verified(text)) => ("refused", text),
            Err(Not::Connected(text)) => ("disconnected", text),
        };
        let name = format!("step 7: {name}");
        println!("- {name}");
        self.row(&name, wanted, expected, observed, why);
    }

    fn row(&mut self, name: &str, contract: &str, expected: &str, observed: &str, why: String) {
        let mark = if observed != expected {
            self.failures += 1;
            "UNEXPECTED"
        } else if contract == NOT_STATED {
            "recorded"
        } else if !observed.starts_with(contract) {
            "GAP"
        } else {
            "as expected"
        };
        println!("    => {observed} ({mark}; expected {expected}; the contract wants {contract})");
        self.rows
            .push([name, contract, expected, observed, mark].map(str::to_owned));
        if !why.is_empty() {
            self.rows.last_mut().expect("just pushed")[3] += &format!(": {why}");
        }
    }

    fn fact(&mut self, name: &str, expected: &str, observed: impl ToString) {
        let observed = self.hide(&observed.to_string());
        let good = observed == expected;
        self.failures += u32::from(!good);
        let mark = if good { "" } else { "  UNEXPECTED" };
        println!("- {name}: {observed}{mark}");
        self.facts
            .push([name.to_owned(), expected.to_owned(), observed]);
    }

    fn print_table(&self) {
        println!("\n## Table\n");
        println!("| Case | Contract wants | Expected here | Observed | |\n|---|---|---|---|---|");
        for row in &self.rows {
            println!("| {} |", row.join(" | "));
        }
        println!("\n| Fact | Expected | Observed |\n|---|---|---|");
        for row in &self.facts {
            println!("| {} |", row.join(" | "));
        }
        let gaps = self.rows.iter().filter(|row| row[4] == "GAP").count();
        println!(
            "\n{} cases and {} facts, {gaps} gaps, {} unexpected",
            self.rows.len(),
            self.facts.len(),
            self.failures
        );
    }
}
