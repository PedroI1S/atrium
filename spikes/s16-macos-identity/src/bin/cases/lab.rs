//! Where the cases run: temp folders, peers, and the pid turn.
//!
//! Nothing here sends a signal by pid. A peer stops when its control
//! connection closes, and only a peer's own `Child` handle may kill it.

use std::ffi::{CStr, CString, OsStr};
use std::io::{self, BufRead, BufReader, ErrorKind, Write};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

const PATIENCE: Duration = Duration::from_secs(10);
/// The brief's limits for one search for a pid.
pub const MAX_STARTS: u32 = 300_000;
pub const MAX_TURN: Duration = Duration::from_secs(15 * 60);

/// A new folder, mode 0700, removed with everything in it on drop.
pub struct TempDir {
    /// As asked for, links and all.
    pub given: PathBuf,
    /// With every link resolved.
    pub real: PathBuf,
}

impl TempDir {
    pub fn new(parent: &Path) -> io::Result<Self> {
        let template = CString::new(
            parent
                .join("s16-XXXXXX")
                .into_os_string()
                .into_encoded_bytes(),
        )?;
        let raw = template.into_raw();
        // SAFETY: `raw` is a writable NUL-terminated template from
        // `into_raw`, taken back (same length) whether or not mkdtemp worked.
        let (made, path) = unsafe {
            let made = !libc::mkdtemp(raw).is_null();
            let error = io::Error::last_os_error();
            let path = CString::from_raw(raw);
            (if made { Ok(()) } else { Err(error) }, path)
        };
        made?;
        let given = PathBuf::from(OsStr::from_bytes(path.as_bytes()));
        let real = given.canonicalize()?;
        Ok(Self { given, real })
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        if let Err(error) = std::fs::remove_dir_all(&self.real) {
            eprintln!("a temp folder is left behind: {error}");
        }
    }
}

pub struct Lab {
    pub tmp: TempDir,
    /// The built peer, copied to wherever a case needs a program.
    peer: PathBuf,
    control: UnixListener,
    control_path: PathBuf,
    next: u32,
}

impl Lab {
    pub fn new() -> Result<Self> {
        let peer = std::env::current_exe()?.with_file_name("peer");
        let tmp = TempDir::new(Path::new("/tmp"))?;
        let control_path = tmp.real.join("control");
        let control = UnixListener::bind(&control_path)?;
        control.set_nonblocking(true)?;
        Ok(Self {
            tmp,
            peer,
            control,
            control_path,
            next: 0,
        })
    }

    /// A new empty folder for one case.
    pub fn folder(&mut self) -> Result<PathBuf> {
        self.next += 1;
        let folder = self.tmp.real.join(format!("c{}", self.next));
        make_dir(&folder)?;
        Ok(folder)
    }

    /// Puts a copy of the peer program at `path`, mode 0755.
    pub fn install(&self, path: &Path) -> Result<()> {
        std::fs::copy(&self.peer, path)?;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))?;
        Ok(())
    }

    /// Starts a daemon stand-in.
    pub fn start(&mut self, program: &Path) -> Result<Peer> {
        self.next += 1;
        let service = self.tmp.real.join(format!("s{}", self.next));
        let mut child = Command::new(program)
            .arg("serve")
            .arg(&service)
            .arg(&self.control_path)
            .stdin(Stdio::null())
            .spawn()?;
        match self.expect() {
            Ok(control) => Ok(Peer {
                control: Some(control),
                child,
                service,
            }),
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                Err(error)
            }
        }
    }

    /// The next process to open a control connection.
    pub fn expect(&self) -> Result<Control> {
        let start = Instant::now();
        loop {
            match self.control.accept() {
                Ok((stream, _)) => {
                    stream.set_nonblocking(false)?;
                    stream.set_read_timeout(Some(PATIENCE))?;
                    let mut control = Control {
                        pid: 0,
                        stream: BufReader::new(stream),
                    };
                    let line = control.line()?;
                    control.pid = line
                        .strip_prefix("ready ")
                        .ok_or("an odd greeting")?
                        .parse()?;
                    return Ok(control);
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => {
                    if start.elapsed() > PATIENCE {
                        return Err("no process opened a control connection".into());
                    }
                    std::thread::sleep(Duration::from_millis(1));
                }
                Err(e) => return Err(e.into()),
            }
        }
    }

    /// Starts and reaps children one at a time until one gets each wanted
    /// pid. That child runs the wanted program and is kept.
    pub fn reuse(&self, wanted: &[(i32, &Path)]) -> Result<Turn> {
        let control = cstring(&self.control_path)?;
        let programs = wanted
            .iter()
            .map(|(pid, program)| Ok((*pid, cstring(program)?)))
            .collect::<Result<Vec<_>>>()?;
        let mut turn = Turn {
            caught: wanted.iter().map(|_| None).collect(),
            starts: 0,
            took: Duration::ZERO,
        };
        let start = Instant::now();
        while turn.caught.iter().any(Option::is_none)
            && turn.starts < MAX_STARTS
            && start.elapsed() < MAX_TURN
        {
            turn.starts += 1;
            // SAFETY: the child calls only `getpid`, `execv` and `_exit`,
            // which are async-signal-safe, on memory prepared before.
            let pid = unsafe { libc::fork() };
            match pid {
                -1 => return Err(io::Error::last_os_error().into()),
                0 => become_wanted(&programs, &control),
                _ => {}
            }
            match programs.iter().position(|(wanted, _)| *wanted == pid) {
                Some(index) => {
                    let reused = Reused { pid, control: None };
                    let slot = turn.caught[index].insert(reused);
                    let control = self.expect()?;
                    if control.pid != pid {
                        return Err("another process greeted the runner".into());
                    }
                    slot.control = Some(control);
                }
                None => reap(pid)?,
            }
        }
        turn.took = start.elapsed();
        Ok(turn)
    }
}

/// In the forked child: run the program if this is a wanted pid, else end.
fn become_wanted(programs: &[(i32, CString)], control: &CStr) -> ! {
    // SAFETY: see `Lab::reuse`; the argument list is NUL-terminated strings
    // ended by a null pointer, all alive in the copied memory.
    unsafe {
        let pid = libc::getpid();
        for (wanted, program) in programs {
            if *wanted == pid {
                let args = [
                    program.as_ptr(),
                    c"idle".as_ptr(),
                    control.as_ptr(),
                    std::ptr::null(),
                ];
                libc::execv(program.as_ptr(), args.as_ptr());
                libc::_exit(1);
            }
        }
        libc::_exit(0)
    }
}

/// Waits for our own child, which holds its pid until then.
fn reap(pid: i32) -> io::Result<()> {
    loop {
        // SAFETY: a null status is allowed.
        if unsafe { libc::waitpid(pid, std::ptr::null_mut(), 0) } == pid {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        if error.kind() != ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

pub struct Turn {
    /// In the order of the wanted pids; `None` when the limit came first.
    pub caught: Vec<Option<Reused>>,
    pub starts: u32,
    pub took: Duration,
}

/// A child of the runner that got a wanted pid.
pub struct Reused {
    pid: i32,
    control: Option<Control>,
}

impl Drop for Reused {
    fn drop(&mut self) {
        drop(self.control.take());
        if let Err(error) = reap(self.pid) {
            eprintln!("a reused pid's process wasn't reaped: {error}");
        }
    }
}

/// The runner's end of one process's control connection.
pub struct Control {
    pub pid: i32,
    stream: BufReader<UnixStream>,
}

impl Control {
    fn line(&mut self) -> Result<String> {
        let mut line = String::new();
        if self.stream.read_line(&mut line)? == 0 {
            return Err("the process is gone".into());
        }
        Ok(line.trim_end().to_owned())
    }

    /// Sends a command without waiting for an answer.
    pub fn tell(&mut self, command: &str) -> Result<()> {
        writeln!(self.stream.get_mut(), "{command}")?;
        Ok(())
    }

    pub fn ask(&mut self, command: &str) -> Result<String> {
        self.tell(command)?;
        let answer = self.line()?;
        match answer.strip_prefix("ok") {
            Some(rest) => Ok(rest.trim().to_owned()),
            None => Err(format!("{command}: {answer}").into()),
        }
    }

    /// Asks the process to exit, and waits until its connection closes.
    pub fn exit(mut self) -> Result<()> {
        self.tell("exit")?;
        match self.line() {
            Err(_) => Ok(()),
            Ok(line) => Err(format!("exit answered {line}").into()),
        }
    }
}

/// A peer the runner started, and its handle.
pub struct Peer {
    /// `None` once the process was told to exit.
    control: Option<Control>,
    child: Child,
    service: PathBuf,
}

impl Peer {
    pub fn pid(&self) -> i32 {
        self.child.id() as i32
    }

    pub fn control(&mut self) -> Result<&mut Control> {
        self.control
            .as_mut()
            .ok_or_else(|| "the peer is gone".into())
    }

    pub fn ask(&mut self, command: &str) -> Result<String> {
        self.control()?.ask(command)
    }

    /// Connects as the app does. The peer hasn't accepted yet.
    pub fn connect(&self) -> Result<UnixStream> {
        let stream = UnixStream::connect(&self.service)?;
        stream.set_read_timeout(Some(PATIENCE))?;
        Ok(stream)
    }

    pub fn connect_accepted(&mut self) -> Result<UnixStream> {
        let stream = self.connect()?;
        self.ask("accept")?;
        Ok(stream)
    }

    /// Forks the peer; the child is answered on the returned control.
    pub fn fork(&mut self, lab: &Lab) -> Result<Control> {
        self.ask("fork")?;
        lab.expect()
    }

    /// Replaces the peer's program, keeping its pid.
    pub fn exec(&mut self, lab: &Lab, command: &str, program: &Path) -> Result<()> {
        self.control()?
            .tell(&format!("{command} {}", program.display()))?;
        let control = lab.expect()?;
        if control.pid != self.pid() {
            return Err("exec changed the pid".into());
        }
        self.control = Some(control);
        Ok(())
    }

    /// Tells the peer to exit. Until `reap`, it is a zombie with its pid.
    pub fn exit(&mut self) -> Result<()> {
        match self.control.take() {
            Some(control) => control.exit(),
            None => Ok(()),
        }
    }

    /// Frees the pid.
    pub fn reap(&mut self) -> Result<std::process::ExitStatus> {
        self.exit()?;
        Ok(self.child.wait()?)
    }

    /// The exit status, if the process ends within `patience`.
    pub fn ended_within(&mut self, patience: Duration) -> Result<Option<std::process::ExitStatus>> {
        let start = Instant::now();
        loop {
            if let Some(status) = self.child.try_wait()? {
                return Ok(Some(status));
            }
            if start.elapsed() > patience {
                return Ok(None);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

impl Drop for Peer {
    fn drop(&mut self) {
        drop(self.control.take());
        if !matches!(self.ended_within(PATIENCE), Ok(Some(_))) {
            eprintln!("a peer didn't stop by itself: killed through its handle");
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

pub fn make_dir(path: &Path) -> Result<()> {
    std::fs::create_dir_all(path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))?;
    Ok(())
}

/// Whether bytes wait to be read on the app's end.
pub fn readable(stream: &UnixStream) -> bool {
    let mut poll = libc::pollfd {
        fd: stream.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: one live `pollfd`.
    unsafe { libc::poll(&mut poll, 1, 0) == 1 }
}

fn cstring(path: &Path) -> Result<CString> {
    Ok(CString::new(path.as_os_str().as_bytes())?)
}
