//! Stands in for `atriumd`, and for the programs that take its place.
//!
//! - `peer serve <service socket> <control socket>`: listens on the service
//!   socket, like the daemon.
//! - `peer idle <control socket> [<fd>]`: only runs; `<fd>` is a service
//!   connection kept across `exec`.
//!
//! Every process, forked children too, opens its own control connection to
//! the runner, says `ready <pid>` and obeys one command per line. It exits
//! when that connection closes, so none outlives the runner.

use std::ffi::CString;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, IntoRawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, exit};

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
            ["close"] => self.connection = None,
            ["fork"] => return self.fork(),
            // The service connection closes with the old program, or stays
            // open in the new one.
            ["exec", program] => return Err(self.exec(program, None)),
            ["exec-keep", program] => {
                let connection = self.connection.take().expect("a connection");
                // SAFETY: clears close-on-exec on a live descriptor.
                unsafe { libc::fcntl(connection.as_raw_fd(), libc::F_SETFD, 0) };
                let fd = connection.into_raw_fd().to_string();
                return Err(self.exec(program, Some(fd)));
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

    fn exec(&self, program: &str, fd: Option<String>) -> std::io::Error {
        Command::new(program)
            .args(["idle", &self.control_path])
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
    let mut addresses = Vec::new();
    for _ in 0..count {
        // SAFETY: nothing reads or runs these pages, and without MAP_FIXED
        // they never replace others. With it, the runner only asks for
        // addresses below the main program, where this process has nothing.
        let address = unsafe {
            libc::mmap(
                hint as *mut libc::c_void,
                16384,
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
