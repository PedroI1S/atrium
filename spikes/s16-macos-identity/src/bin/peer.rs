//! Stands in for `atriumd`, and for the programs that take its place.
//!
//! - `peer serve <service socket> <control socket>`: listens on the service
//!   socket, like the daemon.
//! - `peer idle <control socket> [<fd>]`: only runs; `<fd>` is a service
//!   connection kept across `exec`.
//! - `peer hardened <control socket>`: the same, but first gives up every
//!   socket it inherited, as the report proposes for `atriumd`.
//! - `peer bare <control socket>`: like `hardened`, but with descriptors 0 and
//!   1 closed, as a program finds them whose runtime doesn't open them.
//! - `peer quiet`: ends at once and says nothing itself.
//!
//! Every process, forked children too, opens its own control connection to
//! the runner, says `ready <pid>` and obeys one command per line. It exits
//! when that connection closes, so none outlives the runner.

use std::ffi::CString;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, IntoRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, exit};

use s16_macos_identity_spike::mac;

struct Peer {
    control_path: String,
    control: BufReader<UnixStream>,
    listener: Option<UnixListener>,
    connection: Option<UnixStream>,
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let (control_path, listener, connection) = match args[..] {
        ["serve", service, control] => {
            let listener = UnixListener::bind(service).expect("bind the service socket");
            (control, Some(listener), None)
        }
        ["idle", control] => (control, None, None),
        [mode @ ("hardened" | "bare"), control] => {
            if mode == "bare" {
                // SAFETY: nothing here uses these two streams.
                unsafe { (libc::close(0), libc::close(1)) };
            }
            drop_inherited_sockets().expect("give up inherited sockets");
            (control, None, None)
        }
        ["quiet"] => return,
        ["idle", control, fd] => {
            let fd = fd.parse().expect("a descriptor number");
            // SAFETY: the program this one replaced by `exec` left exactly
            // this descriptor open for it, and nothing else here uses it.
            (control, None, Some(unsafe { UnixStream::from_raw_fd(fd) }))
        }
        _ => panic!("see the usage in peer.rs"),
    };
    Peer {
        control_path: control_path.to_owned(),
        control: announce(control_path),
        listener,
        connection,
    }
    .obey();
}

/// Runs before anything else in `main`. A standard stream that is a socket or
/// closed becomes `/dev/null`; any other inherited socket is closed.
fn drop_inherited_sockets() -> std::io::Result<()> {
    let sockets = mac::own_sockets()?;
    for &fd in sockets.iter().filter(|fd| **fd > 2) {
        // SAFETY: nothing in this process knows this descriptor yet: it came
        // with the `exec`.
        done(unsafe { libc::close(fd) })?;
    }
    let null = std::fs::File::options()
        .read(true)
        .write(true)
        .open("/dev/null")?;
    // `null` itself may have got a closed stream's number, so the streams are
    // made from a copy above them, after `null` is closed.
    // SAFETY: duplicates a live descriptor; the copy has no other owner.
    let copy = unsafe {
        OwnedFd::from_raw_fd(done(libc::fcntl(
            null.as_raw_fd(),
            libc::F_DUPFD_CLOEXEC,
            3,
        ))?)
    };
    drop(null);
    for fd in 0..=2 {
        // SAFETY: only asks for the descriptor's flags.
        let closed = unsafe { libc::fcntl(fd, libc::F_GETFD) } < 0;
        if closed || sockets.contains(&fd) {
            // SAFETY: `fd` is closed, or a socket that nothing here uses. The
            // new stream stays open across `exec`, as a stream should.
            done(unsafe { libc::dup2(copy.as_raw_fd(), fd) })?;
        }
    }
    Ok(())
}

/// The answer of a call that says a failure with -1.
fn done(answer: libc::c_int) -> std::io::Result<libc::c_int> {
    if answer < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(answer)
}

/// Opens this process's control connection.
fn announce(path: &str) -> BufReader<UnixStream> {
    let mut control = UnixStream::connect(path).expect("connect to the runner");
    writeln!(control, "ready {}", std::process::id()).expect("greet the runner");
    BufReader::new(control)
}

impl Peer {
    fn obey(mut self) -> ! {
        loop {
            let mut line = String::new();
            match self.control.read_line(&mut line) {
                Ok(0) | Err(_) => exit(0),
                Ok(_) => {}
            }
            let words: Vec<&str> = line.split_whitespace().collect();
            let answer = match self.act(&words) {
                Ok(answer) => format!("ok {answer}"),
                Err(error) => format!("error {error}"),
            };
            if writeln!(self.control.get_mut(), "{answer}").is_err() {
                exit(0);
            }
        }
    }

    fn act(&mut self, words: &[&str]) -> std::io::Result<String> {
        match *words {
            ["ping"] => {}
            ["exit"] => exit(0),
            ["accept"] => {
                let listener = self.listener.as_ref().expect("a listener");
                self.connection = Some(listener.accept()?.0);
            }
            ["read", count] => {
                let mut bytes = vec![0; count.parse().expect("a count")];
                self.connection().read_exact(&mut bytes)?;
            }
            ["write", text] => self.connection().write_all(text.as_bytes())?,
            // As much as the socket takes without waiting.
            ["fill"] => {
                let connection = self.connection();
                connection.set_nonblocking(true)?;
                let mut sent = 0;
                // A large write fails while a small one still fits.
                for size in [512, 1] {
                    loop {
                        match connection.write(&[b' '; 512][..size]) {
                            Ok(count) => sent += count,
                            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                            Err(e) => return Err(e),
                        }
                    }
                }
                return Ok(sent.to_string());
            }
            ["half-close"] => self.connection().shutdown(std::net::Shutdown::Write)?,
            ["close"] => self.connection = None,
            // A write by descriptor number, as a log line on standard error.
            ["say", fd, text] => {
                let fd = fd.parse().expect("a descriptor number");
                // SAFETY: the kernel checks the descriptor and reads `text`.
                let sent = unsafe { libc::write(fd, text.as_ptr().cast(), text.len()) };
                if sent < 0 {
                    return Ok(std::io::Error::last_os_error()
                        .raw_os_error()
                        .map_or("?".into(), |e| format!("errno {e}")));
                }
                return Ok(sent.to_string());
            }
            ["use", how, path] => return use_file(how, path),
            ["what", fd] => return what(fd.parse().expect("a descriptor number")),
            ["many", count] => return many(count.parse().expect("a count")),
            ["own-path"] => return Ok(mac::own_path()?.display().to_string()),
            ["own-file"] => {
                let file = std::fs::File::open(std::env::current_exe()?)?;
                return Ok(mac::path_of_file(&file)?.display().to_string());
            }
            ["fork"] => return self.fork(),
            // The service connection closes with the old program, or stays
            // open in the new one.
            ["exec", program] => return Err(self.exec("idle", program, None)),
            // The new program starts without standard streams.
            ["exec-closed", program] => {
                for fd in 0..=2 {
                    // SAFETY: sets close-on-exec on this program's streams.
                    done(unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) })?;
                }
                return Err(self.exec("idle", program, None));
            }
            // The new program inherits the connection as descriptor `fd`
            // and isn't told.
            ["exec-as", fd, mode, program] => {
                let fd = fd.parse().expect("a descriptor number");
                let connection = self.connection.take().expect("a connection");
                connection.set_nonblocking(true)?;
                // SAFETY: both are plain descriptor numbers. Nothing of this
                // program uses `fd`: it is a standard stream, or unused.
                if unsafe { libc::dup2(connection.as_raw_fd(), fd) } < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                return Err(self.exec(mode, program, None));
            }
            ["exec-keep", program] => {
                let connection = self.connection.take().expect("a connection");
                // SAFETY: clears close-on-exec on a live descriptor.
                unsafe { libc::fcntl(connection.as_raw_fd(), libc::F_SETFD, 0) };
                let fd = connection.into_raw_fd().to_string();
                return Err(self.exec("idle", program, Some(fd)));
            }
            ["map", file, hint, count] => {
                let hint = usize::from_str_radix(hint, 16).expect("a hexadecimal address");
                return map(Path::new(file), hint, count.parse().expect("a count"));
            }
            _ => panic!("unknown command {words:?}"),
        }
        Ok(String::new())
    }

    fn connection(&mut self) -> &mut UnixStream {
        self.connection.as_mut().expect("a connection")
    }

    fn exec(&self, mode: &str, program: &str, fd: Option<String>) -> std::io::Error {
        Command::new(program)
            .args([mode, &self.control_path])
            .args(fd)
            .exec()
    }

    /// The child keeps the sockets and answers on its own control connection.
    fn fork(&mut self) -> std::io::Result<String> {
        // SAFETY: this program never starts a thread, so the child may go on
        // using everything it inherited.
        match unsafe { libc::fork() } {
            -1 => Err(std::io::Error::last_os_error()),
            0 => {
                self.control = announce(&self.control_path);
                let child = Self {
                    control_path: self.control_path.clone(),
                    control: BufReader::new(self.control.get_ref().try_clone()?),
                    listener: self.listener.take(),
                    connection: self.connection.take(),
                };
                child.obey()
            }
            child => Ok(child.to_string()),
        }
    }
}

/// Opens `path` and uses it once without waiting, as a daemon would that was
/// given this name. Answers what the call said.
fn use_file(how: &str, path: &str) -> std::io::Result<String> {
    let file = std::fs::File::options()
        .read(how != "write")
        .write(how == "write")
        .open(path)?;
    let fd = file.as_raw_fd();
    let mut byte = b'x';
    let mut poll = libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: the descriptor is live, below FD_SETSIZE (this program opens
    // few), and each call gets one valid byte or struct of its own.
    let answer = unsafe {
        match how {
            "open" => 0,
            "read" => libc::read(fd, (&raw mut byte).cast(), 1),
            "write" => libc::write(fd, (&raw const byte).cast(), 1),
            "poll" => libc::poll(&mut poll, 1, 0) as isize,
            "select" => {
                let mut set: libc::fd_set = std::mem::zeroed();
                libc::FD_SET(fd, &mut set);
                let mut now: libc::timeval = std::mem::zeroed();
                let none = std::ptr::null_mut();
                libc::select(fd + 1, &mut set, none, none, &mut now) as isize
            }
            _ => panic!("unknown use {how}"),
        }
    };
    if answer < 0 {
        let errno = std::io::Error::last_os_error().raw_os_error();
        return Ok(format!("errno {}", errno.unwrap_or(0)));
    }
    Ok(answer.to_string())
}

/// What a descriptor of this process is.
fn what(fd: i32) -> std::io::Result<String> {
    // SAFETY: the struct is plain integers, for which zero is valid, and the
    // kernel checks the descriptor.
    let (stat, flags) = unsafe {
        let mut stat: libc::stat = std::mem::zeroed();
        if libc::fstat(fd, &mut stat) < 0 {
            return Ok("closed".into());
        }
        (stat, done(libc::fcntl(fd, libc::F_GETFD))?)
    };
    let null = std::fs::metadata("/dev/null")?.rdev();
    let kind = match stat.st_mode & libc::S_IFMT {
        libc::S_IFCHR if stat.st_rdev as u64 == null => "/dev/null",
        libc::S_IFSOCK => "a socket",
        _ => "something else",
    };
    let closes = if flags & libc::FD_CLOEXEC != 0 {
        ", closes at exec"
    } else {
        ""
    };
    Ok(format!("{kind}{closes}"))
}

/// Whether `own_sockets` finds a socket above `count` other descriptors.
fn many(count: usize) -> std::io::Result<String> {
    // SAFETY: reads and then raises this process's own soft limit.
    unsafe {
        let mut limit: libc::rlimit = std::mem::zeroed();
        done(libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit))?;
        limit.rlim_cur = limit.rlim_cur.max(count as u64 + 64);
        done(libc::setrlimit(libc::RLIMIT_NOFILE, &limit))?;
    }
    let files = (0..count)
        .map(|_| std::fs::File::open("/dev/null"))
        .collect::<std::io::Result<Vec<_>>>()?;
    let (last, _other) = UnixStream::pair()?;
    let found = mac::own_sockets()?.contains(&last.as_raw_fd());
    Ok((found && last.as_raw_fd() as usize >= files.len()).to_string())
}

/// Apple silicon's page, and a multiple of Intel's.
const PAGE: usize = 16384;

/// Maps a program's first page executable `count` times, at `hint` (0: the
/// kernel chooses), and answers the addresses.
fn map(file: &Path, hint: usize, count: usize) -> std::io::Result<String> {
    let name = CString::new(file.as_os_str().as_bytes()).expect("no NUL in the path");
    // SAFETY: a NUL-terminated path. The descriptor lives until this process
    // ends, as the mappings do.
    let fd = unsafe { libc::open(name.as_ptr(), libc::O_RDONLY | libc::O_CLOEXEC) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let fixed = if hint == 0 { 0 } else { libc::MAP_FIXED };
    if hint != 0
        && !mac::is_unmapped(
            std::process::id() as i32,
            hint as u64,
            (PAGE * count) as u64,
        )?
    {
        return Err(std::io::Error::other("something is mapped there"));
    }
    let mut addresses = Vec::new();
    for index in 0..count {
        // SAFETY: nothing reads or runs these pages, and without MAP_FIXED
        // they never replace others. With it, the range was seen to be empty,
        // and this process has no other thread that could fill it.
        let address = unsafe {
            libc::mmap(
                (hint + if hint == 0 { 0 } else { PAGE * index }) as *mut libc::c_void,
                PAGE,
                libc::PROT_READ | libc::PROT_EXEC,
                libc::MAP_PRIVATE | fixed,
                fd,
                0,
            )
        };
        if address == libc::MAP_FAILED {
            return Err(std::io::Error::last_os_error());
        }
        addresses.push(format!("{:x}", address as usize));
    }
    Ok(addresses.join(" "))
}
