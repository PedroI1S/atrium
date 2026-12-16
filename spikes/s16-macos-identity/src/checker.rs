//! S16's macOS steps, in the contract's order, one at a time.
//!
//! `run_to` is the pause point: it stops after the step it names, the caller
//! changes the peer, and the next call goes on from there. The first step
//! that refuses ends the check.

use std::fmt;
use std::fs::File;
use std::io::Read;
use std::os::fd::{AsFd, AsRawFd};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;

use crate::mac::{self, AuditToken, UniqueInfo, Waiting};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Step {
    /// 1. `pid` and `pidversion` from the socket's audit token.
    Token,
    /// 2. `PROC_PIDUNIQIDENTIFIERINFO` has the token's pidversion.
    Generation,
    /// 3. The path, through Security.
    CodePath,
    /// Not numbered in the contract: the path has the install's shape.
    Shape,
    /// 4. Open the path, `fstat` the descriptor.
    OpenFile,
    /// 5. The main executable mapping is that file.
    Mapping,
    /// 6. `PROC_PIDUNIQIDENTIFIERINFO` is unchanged.
    GenerationAgain,
}

const STEPS: [Step; 7] = [
    Step::Token,
    Step::Generation,
    Step::CodePath,
    Step::Shape,
    Step::OpenFile,
    Step::Mapping,
    Step::GenerationAgain,
];

impl fmt::Display for Step {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Token => "1",
            Self::Generation => "2",
            Self::CodePath => "3",
            Self::Shape => "path shape",
            Self::OpenFile => "4",
            Self::Mapping => "5",
            Self::GenerationAgain => "6",
        })
    }
}

pub struct Check<'a> {
    stream: &'a UnixStream,
    /// The one path this install's daemon may have. M2S1-18 derives it from
    /// `own_install()`; here each case states it.
    expected: PathBuf,
    next: usize,
    /// What each step found, or why it refused.
    pub done: Vec<(Step, Result<String, String>)>,
    pub token: Option<AuditToken>,
    unique: Option<UniqueInfo>,
    pub path: Option<PathBuf>,
    /// Kept open to the end, so the file number can't be given to a new file.
    file: Option<(File, u32, u64)>,
}

impl<'a> Check<'a> {
    pub fn new(stream: &'a UnixStream, expected: PathBuf) -> Self {
        Self {
            stream,
            expected,
            next: 0,
            done: Vec::new(),
            token: None,
            unique: None,
            path: None,
            file: None,
        }
    }

    /// Runs the steps up to `last`, unless one refuses first.
    pub fn run_to(&mut self, last: Step) -> &mut Self {
        while let Some(step) = STEPS.get(self.next).copied() {
            if step > last || self.refused() {
                break;
            }
            let result = self.step(step);
            self.done.push((step, result));
            self.next += 1;
        }
        self
    }

    pub fn finish(&mut self) -> &mut Self {
        self.run_to(Step::GenerationAgain)
    }

    fn refused(&self) -> bool {
        matches!(self.done.last(), Some((_, Err(_))))
    }

    /// "accepted", or "refused at <step>".
    pub fn verdict(&self) -> String {
        match self.done.last() {
            Some((step, Err(_))) => format!("refused at {step}"),
            Some((Step::GenerationAgain, Ok(_))) => "accepted".into(),
            _ => "unfinished".into(),
        }
    }

    fn step(&mut self, step: Step) -> Result<String, String> {
        match step {
            Step::Token => {
                let token = AuditToken::of_peer(self.stream.as_fd())
                    .map_err(|e| format!("LOCAL_PEERTOKEN: {e}"))?;
                if token.euid() != euid() {
                    return Err("the peer is another user".into());
                }
                self.token = Some(token);
                Ok(format!(
                    "pid {}, pidversion {}",
                    token.pid(),
                    token.pidversion()
                ))
            }
            Step::Generation => {
                let token = self.pinned()?;
                let unique = mac::unique_info(token.pid()).map_err(|e| e.to_string())?;
                if unique.p_idversion != token.pidversion() {
                    return Err(format!(
                        "p_idversion {} is not the token's {}",
                        unique.p_idversion,
                        token.pidversion()
                    ));
                }
                self.unique = Some(unique);
                Ok(format!("p_uniqueid {}", unique.p_uniqueid))
            }
            Step::CodePath => {
                let path = mac::code_path(&self.pinned()?)?;
                let text = path.display().to_string();
                self.path = Some(path);
                Ok(text)
            }
            Step::Shape => {
                if self.path.as_ref() != Some(&self.expected) {
                    return Err(format!("not {}", self.expected.display()));
                }
                Ok("the install's atriumd".into())
            }
            Step::OpenFile => {
                let path = self.path.as_ref().ok_or("no path")?;
                let file = std::fs::OpenOptions::new()
                    .read(true)
                    .custom_flags(libc::O_NOFOLLOW)
                    .open(path)
                    .map_err(|e| format!("open: {e}"))?;
                let meta = file.metadata().map_err(|e| format!("fstat: {e}"))?;
                if !meta.is_file() {
                    return Err("not a regular file".into());
                }
                if meta.uid() != euid() && meta.uid() != 0 {
                    return Err("owned by another user".into());
                }
                if meta.mode() & 0o022 != 0 {
                    return Err(format!("mode {:04o}", meta.mode() & 0o7777));
                }
                // `st_dev` is signed and `vst_dev` is not: the same 32 bits.
                let (dev, ino) = (meta.dev() as u32, meta.ino());
                let text = format!("mode {:04o}, file {dev}:{ino}", meta.mode() & 0o7777);
                self.file = Some((file, dev, ino));
                Ok(text)
            }
            Step::Mapping => {
                let pid = self.pinned()?.pid();
                let (_, dev, ino) = self.file.as_ref().ok_or("no file")?;
                let region = mac::executable_regions(pid, 1)
                    .map_err(|e| format!("region walk: {e}"))?
                    .into_iter()
                    .next()
                    .ok_or("no file-backed executable region")?;
                if Some(&region.path) != self.path.as_ref() {
                    return Err(format!("mapped from {}", region.path.display()));
                }
                if (region.dev, region.ino) != (*dev, *ino) {
                    return Err(format!(
                        "mapped file {}:{}, opened file {dev}:{ino}",
                        region.dev, region.ino
                    ));
                }
                Ok(format!("same path and file at {:#x}", region.address))
            }
            Step::GenerationAgain => {
                let before = self.unique.ok_or("no first reading")?;
                let now = mac::unique_info(self.pinned()?.pid()).map_err(|e| e.to_string())?;
                if now.p_uniqueid != before.p_uniqueid {
                    return Err(format!(
                        "p_uniqueid {} became {}",
                        before.p_uniqueid, now.p_uniqueid
                    ));
                }
                if now.p_idversion != before.p_idversion {
                    return Err(format!(
                        "p_idversion {} became {} (p_uniqueid unchanged)",
                        before.p_idversion, now.p_idversion
                    ));
                }
                Ok("unchanged".into())
            }
        }
    }

    fn pinned(&self) -> Result<AuditToken, String> {
        self.token.ok_or_else(|| "no token".into())
    }

    /// Both parts of the proposed step 7 that come before `Hello`.
    pub fn before_hello(&self) -> Seventh {
        self.nothing_waiting()?;
        self.not_a_standard_stream()
    }

    /// The proposed step 7, before `Hello`: the peer sent nothing yet. A
    /// daemon speaks only when spoken to, and bytes already here could come
    /// from a process that was there before the pinned one.
    pub fn nothing_waiting(&self) -> Seventh {
        match mac::waiting(self.stream.as_fd()) {
            Ok(Waiting::Nothing) => Ok("nothing waits".into()),
            Ok(Waiting::Bytes) => refuse("the peer sent something before Hello"),
            Ok(Waiting::Closed) => Err(Not::Connected("the peer closed before Hello".into())),
            Err(e) => refuse(format!("recv: {e}")),
        }
    }

    /// The proposed step 7, before `Hello`: the pinned process doesn't have
    /// the connection as its standard input, output or error, where an
    /// inherited one would be used without the daemon's intent.
    pub fn not_a_standard_stream(&self) -> Seventh {
        let pid = self.pinned().map_err(Not::Verified)?.pid();
        let name = |pid, fd| {
            mac::unix_socket(pid, fd).map_err(|e| Not::Verified(format!("descriptor {fd}: {e}")))
        };
        let ours = name(std::process::id() as i32, self.stream.as_raw_fd())?
            .ok_or_else(|| Not::Verified("our own end has no name".into()))?;
        if ours.connected_to == 0 {
            return Err(Not::Connected("the peer closed before Hello".into()));
        }
        for fd in 0..=2 {
            if name(pid, fd)?.is_some_and(|theirs| theirs.own == ours.connected_to) {
                return refuse(format!("the connection is the peer's descriptor {fd}"));
            }
        }
        Ok("not a standard stream of the peer".into())
    }

    /// The proposed step 7, after the daemon's first frame: the socket's
    /// token again. Using the socket names the user in the token, so a reply
    /// from another process shows, unless the pinned one used it since.
    pub fn reply_is_from_pinned(&self, reply_len: usize) -> Seventh {
        let mut reply = vec![0; reply_len];
        let mut stream = self.stream;
        stream
            .read_exact(&mut reply)
            .map_err(|e| Not::Connected(format!("reading the reply: {e}")))?;
        let now = AuditToken::of_peer(self.stream.as_fd())
            .map_err(|e| Not::Verified(format!("LOCAL_PEERTOKEN after the reply: {e}")))?;
        if now != self.pinned().map_err(Not::Verified)? {
            return refuse(format!("the socket's last user is pid {}", now.pid()));
        }
        Ok("the token is unchanged after the reply".into())
    }
}

/// Why the proposed step 7 doesn't go on.
#[derive(Debug)]
pub enum Not {
    /// The peer may not be the pinned daemon.
    Verified(String),
    /// The peer went away, which says nothing about who it was.
    Connected(String),
}

pub type Seventh = Result<String, Not>;

fn refuse(why: impl Into<String>) -> Seventh {
    Err(Not::Verified(why.into()))
}

pub fn euid() -> u32 {
    // SAFETY: always succeeds and touches no memory.
    unsafe { libc::geteuid() }
}
