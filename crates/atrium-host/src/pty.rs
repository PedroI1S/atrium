//! Terminals: a login shell on a pseudo-terminal (M2 stage 1 contract
//! `m2-stage1.md` §3.5, S10, S13).
//!
//! **Declarations are the contract's; bodies (and private fields) are
//! M2S1-04's.** The terminal owns the shell's session: `close` ends every
//! member of it, on an explicit close and after the shell exits on its own.
//! Processes that `setsid` leave the session and aren't covered.

use std::ffi::OsString;
use std::io;
use std::path::PathBuf;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

use atrium_protocol::thread::Cleanup;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

use crate::supervise::ProcessIdentity;

/// The platform handles. M2S1-04 defines them.
#[derive(Debug)]
struct Inner;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PtySpec {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub cwd: PathBuf,
    pub env: Vec<(OsString, OsString)>,
    pub cols: u16,
    pub rows: u16,
}

/// A running terminal. `identity` is the shell's: the session leader.
#[derive(Debug)]
pub struct Pty {
    pub identity: ProcessIdentity,
    #[allow(dead_code)]
    inner: Inner,
}

/// The terminal's output. Never back-pressures the shell: the daemon drains
/// it continuously (S10).
#[derive(Debug)]
pub struct PtyReader {
    #[allow(dead_code)]
    inner: Inner,
}

/// The terminal's input.
#[derive(Debug)]
pub struct PtyWriter {
    #[allow(dead_code)]
    inner: Inner,
}

impl Pty {
    pub fn spawn(spec: PtySpec) -> io::Result<(Pty, PtyReader, PtyWriter)> {
        let _ = spec;
        unimplemented!("M2S1-04")
    }

    pub fn resize(&self, cols: u16, rows: u16) -> io::Result<()> {
        let _ = (cols, rows);
        unimplemented!("M2S1-04")
    }

    /// `SIGHUP`, then `SIGKILL`, every member of the session, re-enumerating
    /// until it is empty or `GROUP_DRAIN_TIMEOUT` passes; also after the
    /// shell exited on its own. `Verified` only once the session is empty.
    pub fn close(&mut self, grace: Duration) -> crate::BoxFuture<'_, Cleanup> {
        let _ = grace;
        unimplemented!("M2S1-04")
    }
}

/// Recovery: [`crate::supervise::kill_recorded`]'s rules with the session in
/// place of the group.
pub fn kill_recorded_session(recorded: &ProcessIdentity) -> Cleanup {
    let _ = recorded;
    unimplemented!("M2S1-04")
}

impl AsyncRead for PtyReader {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let _ = (cx, buf);
        unimplemented!("M2S1-04")
    }
}

impl AsyncWrite for PtyWriter {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let _ = (cx, buf);
        unimplemented!("M2S1-04")
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let _ = cx;
        unimplemented!("M2S1-04")
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let _ = cx;
        unimplemented!("M2S1-04")
    }
}
