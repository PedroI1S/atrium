//! The app's check of its daemon, and replacing an older one (S16).
//!
//! An older daemon refused this app with `Incompatible`. The connection it
//! answered on was verified and its process pinned; that pin is the only
//! authority to stop it. Protocol 3 and later stop themselves when a fresh,
//! verified App connection asks. Protocol 2 (development only) is signalled
//! through the pin on Linux, and on macOS the user is asked to quit it.
//!
//! What [`Upgrade::replace`] does is decided by [`next`] from three facts:
//! whether the old process has exited, who holds the daemon lock, and the
//! system's rule. A daemon that has gone is success: nothing is sent, and the
//! app connects again. That never vouches for what answers next, which passes
//! the whole check from the beginning.
//!
//! A daemon can also go while the first connection to it is checked, and then
//! the check fails. If the connection or the pin proves it ([`Flaw::gone`]),
//! the client tries again; anything else is a refusal.

use std::fs::{File, OpenOptions, TryLockError};
use std::io::{self, Read};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

use atrium_client::{
    CheckError, CheckedPeer, Client, ClientOptions, ConnectionState, ConnectionVersion, PeerCheck,
    replace_hello, unverified,
};
use atrium_host::peer::{self, DaemonInstall, PeerError, VerifiedDaemon};
use atrium_host::supervise::ProcessIdentity;
use atrium_protocol::PROTOCOL_VERSION;
use atrium_protocol::wire::StopMode;
use tokio::net::UnixStream;
use tokio::task::{AbortHandle, JoinHandle};

const MAX_LOCK_BYTES: u64 = 8192;

/// How long [`Upgrade::replace`] waits for the older daemon before it
/// answers. The wait itself goes on: a running turn can take hours.
pub const REPLACE_LIMIT: Duration = Duration::from_secs(45);

/// How often the lock is looked at, until and after [`REPLACE_LIMIT`].
const POLL: Duration = Duration::from_millis(25);
const SLOW_POLL: Duration = Duration::from_millis(250);

/// How long a check that failed waits for the peer to close. A process that
/// exits loses its executable, and a daemon its lock, a moment before the
/// system closes its connections.
const EXIT_TIME: Duration = Duration::from_millis(200);

/// The daemon lock: free, or held by the process it names. The file is kept
/// open, so a wait polls the lock that was read and never a reopened path.
#[derive(Debug)]
enum Lock {
    Free,
    Held(File, ProcessIdentity),
}

fn read_lock(path: &Path) -> io::Result<Lock> {
    use rustix::fs::OFlags;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("it isn't a regular file"));
    }
    if released(&file)? {
        return Ok(Lock::Free);
    }
    let mut bytes = Vec::new();
    (&file).take(MAX_LOCK_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_LOCK_BYTES {
        return Err(io::Error::other("it is too large"));
    }
    // The parser's own message can quote the file, and this one is logged.
    let identity = serde_json::from_slice(&bytes)
        .map_err(|_| io::Error::other("it doesn't hold a process identity"))?;
    Ok(Lock::Held(file, identity))
}

/// Whether nobody holds the lock. Looking takes it, so it is given back at
/// once: a daemon that starts needs it.
fn released(lock: &File) -> io::Result<bool> {
    match lock.try_lock() {
        Ok(()) => lock.unlock().map(|()| true),
        Err(TryLockError::WouldBlock) => Ok(false),
        Err(TryLockError::Error(error)) => Err(error),
    }
}

/// What the check found wrong with a peer.
struct Flaw {
    path: PathBuf,
    /// For the log, like `why`, which must not quote a file's content.
    step: &'static str,
    why: String,
    /// Whether a daemon that exits can cause it.
    by_exit: bool,
    /// The process, if it was verified and only the lock was wrong.
    pin: Option<Box<VerifiedDaemon>>,
}

impl Flaw {
    fn of_process(path: PathBuf, error: &PeerError) -> Self {
        Self {
            path,
            step: "its process",
            why: error.to_string(),
            // Another user's process, or a system that can't check, is
            // refused whether or not the peer has closed.
            by_exit: matches!(error, PeerError::Inspect(_)),
            pin: None,
        }
    }

    fn of_lock(peer: VerifiedDaemon, why: String) -> Self {
        Self {
            path: peer.executable.clone(),
            step: "its lock file",
            why,
            by_exit: true,
            pin: Some(Box::new(peer)),
        }
    }

    /// Whether the peer is proven to have closed or exited. Neither `why` nor
    /// the lock counts as proof. Blocks for up to [`EXIT_TIME`].
    fn gone(&self, stream: &UnixStream) -> bool {
        self.by_exit && (closes(stream) || self.pin.as_deref().is_some_and(exited))
    }
}

/// Whether the other end closes the connection within [`EXIT_TIME`], or at
/// least the direction in which it would answer `Hello`. Only for a
/// connection whose check failed: it drops what the peer had sent.
fn closes(stream: &UnixStream) -> bool {
    use rustix::io::Errno;
    let until = Instant::now() + EXIT_TIME;
    let mut unread = [0u8; 4096];
    loop {
        // Not through Tokio, whose own record of the socket can be behind.
        // The socket is non-blocking.
        match rustix::io::read(stream, &mut unread) {
            // Linux says `ECONNRESET` when the peer never accepted the
            // connection, or left something unread.
            Ok(0) | Err(Errno::CONNRESET) => return true,
            Ok(_) | Err(Errno::INTR) => {}
            Err(Errno::AGAIN) => std::thread::sleep(Duration::from_millis(1)),
            Err(_) => return false,
        }
        if Instant::now() >= until {
            return false;
        }
    }
}

/// Whether the pinned process is known to have exited. Only an answer that
/// can mean nothing else counts.
fn exited(pin: &VerifiedDaemon) -> bool {
    #[cfg(target_os = "linux")]
    {
        let esrch = rustix::io::Errno::SRCH.raw_os_error();
        matches!(pin.signal(0), Err(error) if error.raw_os_error() == Some(esrch))
    }
    // Its pin can't be asked before M2S1-18.
    #[cfg(target_os = "macos")]
    {
        let _ = pin;
        false
    }
}

/// The sole exception to verification, removed with the macOS interim rule.
pub fn interim(error: &PeerError) -> bool {
    cfg!(target_os = "macos")
        && !peer::daemon_check_active()
        && matches!(error, PeerError::Unsupported)
}

/// What S16 lets this app do to an older daemon.
#[derive(Debug, Clone, Copy)]
struct Rule {
    /// `daemon_check_active()`: a daemon without a pin is refused.
    active: bool,
    /// Protocol 2 may be signalled, through the pin: a development install
    /// on Linux.
    signals: bool,
    /// Protocol 2 is the user's to quit: macOS.
    asks_to_quit: bool,
}

impl Rule {
    fn of(install: &DaemonInstall) -> Self {
        Self {
            active: peer::daemon_check_active(),
            signals: cfg!(target_os = "linux") && matches!(install, DaemonInstall::Dev { .. }),
            asks_to_quit: cfg!(target_os = "macos"),
        }
    }
}

/// The daemon that answered `Incompatible`, as that refusal and the check of
/// its connection describe it.
struct Old {
    pin: Option<Arc<VerifiedDaemon>>,
    protocol: u32,
    pid: u32,
    running_turns: u32,
}

impl Old {
    /// Whether the process is known to have exited, as in [`exited`].
    fn gone(&self) -> bool {
        #[cfg(target_os = "linux")]
        {
            self.pin.as_deref().is_some_and(exited)
        }
        // No pin to ask (S16). That no process has the pid proves the exit;
        // a process that has it proves nothing.
        #[cfg(target_os = "macos")]
        {
            matches!(atrium_host::supervise::identify(self.pid), Ok(None))
        }
    }
}

/// What [`Upgrade::replace`] does next.
#[derive(Debug)]
enum Next {
    /// It has gone, or is going: nothing to stop. Connect again.
    Reconnect,
    /// Stop it, then wait for this lock.
    Stop(File),
    /// Only the user may stop it. The lock and its holder, when the lock is
    /// that daemon's.
    Quit(Option<(File, ProcessIdentity)>),
    /// Not proven to be the daemon. The reason is for the log.
    Refuse(&'static str),
}

/// S16's decision, for every state of the old process (`gone`) and the lock.
/// `pinned` is the identity that was verified; without one (macOS's interim
/// rule) the lock is compared with `pid`, the refusal's.
///
/// `lock` must be read before `gone` is asked. The other way around, a daemon
/// that exits in between and is followed by another would look like a process
/// that answers without holding the lock.
fn next(
    rule: Rule,
    protocol: u32,
    pid: u32,
    pinned: Option<&ProcessIdentity>,
    lock: io::Result<Lock>,
    gone: bool,
) -> Next {
    if rule.active && pinned.is_none() {
        return Next::Refuse("no verified daemon is pinned");
    }
    // Never signal a process that has exited, whatever the lock says: the
    // holder is then another daemon, and the next connection checks it.
    if gone {
        return Next::Reconnect;
    }
    let held = match lock {
        // It gave the lock up and is about to exit. A free lock is no reason
        // to signal anybody.
        Ok(Lock::Free) => return Next::Reconnect,
        Ok(Lock::Held(file, holder))
            if holder.pid == pid && pinned.is_none_or(|pinned| *pinned == holder) =>
        {
            Ok((file, holder))
        }
        Ok(Lock::Held(..)) => Err("the lock names another process"),
        Err(_) => Err("the lock file can't be read"),
    };
    if protocol == 2 && rule.asks_to_quit {
        return Next::Quit(held.ok());
    }
    match held {
        Err(why) => Next::Refuse(why),
        Ok((lock, _)) if protocol == 2 && rule.signals => Next::Stop(lock),
        Ok((lock, _)) if protocol >= 3 && protocol != PROTOCOL_VERSION => Next::Stop(lock),
        Ok(_) => Next::Refuse("its protocol can't be replaced from here"),
    }
}

/// An older daemon that was asked to stop, or that the user was asked to
/// quit, and what shows that it has gone.
struct Leaving {
    refusal: ConnectionVersion,
    old: Arc<Old>,
    lock: File,
    limit: Duration,
}

impl Leaving {
    /// Whether `client` is still at its refusal. After any change of the
    /// connection, nobody waits for it any more.
    fn is_current(&self, client: &Client) -> bool {
        client.connection_now().1 == self.refusal
    }
}

/// The wait for an older daemon to exit. At most one, and only the newest
/// [`Upgrade::replace`] has it: its own, or an earlier call's that it took
/// over.
#[derive(Default)]
struct Wait {
    turn: u64,
    /// The turn that [`Upgrade::cancel`] took last. The calls before it were
    /// cancelled, not just overtaken.
    cancelled: u64,
    task: Option<AbortHandle>,
    /// What `task` waits for. The task owns it.
    leaving: Weak<Leaving>,
}

impl Wait {
    fn runs(&self) -> bool {
        self.task.as_ref().is_some_and(|task| !task.is_finished())
    }

    fn end(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }

    /// Ends the wait, if any, and gives the turn to a new caller.
    fn next_turn(&mut self) -> u64 {
        self.end();
        self.turn += 1;
        self.turn
    }
}

/// One call of [`Upgrade::replace`], and what it answers: the refusal that
/// `client` was at. It may connect again only while both are current.
#[derive(Clone)]
struct Call {
    turn: u64,
    client: Client,
    refusal: ConnectionVersion,
}

type Log = Box<dyn Fn(&str) + Send + Sync>;

pub(crate) struct Upgrade {
    options: ClientOptions,
    install: DaemonInstall,
    lock: PathBuf,
    pin: Mutex<Option<Arc<VerifiedDaemon>>>,
    wait: Mutex<Wait>,
    log: Log,
}

impl Upgrade {
    pub fn new(options: ClientOptions, lock: PathBuf, install: DaemonInstall) -> Arc<Self> {
        Self::with_log(
            options,
            lock,
            install,
            Box::new(|line| eprintln!("atrium: {line}")),
        )
    }

    fn with_log(
        options: ClientOptions,
        lock: PathBuf,
        install: DaemonInstall,
        log: Log,
    ) -> Arc<Self> {
        Arc::new(Self {
            options,
            lock,
            install,
            pin: Mutex::new(None),
            wait: Mutex::default(),
            log,
        })
    }

    fn path(&self) -> PathBuf {
        match &self.install {
            DaemonInstall::Dev { dir } => dir.join("atriumd"),
            DaemonInstall::Stable { root } => root.clone(),
        }
    }

    /// The window only says that the daemon at `path` wasn't verified (S16);
    /// the log says which step failed. `why` must not quote a file's content.
    fn refuse(&self, path: PathBuf, step: &str, why: &dyn std::fmt::Display) -> PathBuf {
        (self.log)(&format!(
            "the daemon check failed at {step} ({}): {why}",
            path.display()
        ));
        path
    }

    /// S16's check of the process and its lock. Logs nothing yet.
    fn examine(&self, stream: &UnixStream) -> Result<Option<VerifiedDaemon>, Flaw> {
        match peer::verify_daemon_peer(stream, &self.install) {
            Ok(peer) => {
                let why = match read_lock(&self.lock) {
                    Ok(Lock::Held(_, holder)) if holder == peer.identity => return Ok(Some(peer)),
                    Ok(Lock::Held(..)) => "it names another process".to_string(),
                    Ok(Lock::Free) => "nobody holds it".to_string(),
                    Err(error) => error.to_string(),
                };
                Err(Flaw::of_lock(peer, why))
            }
            Err(error) if interim(&error) && matches!(self.install, DaemonInstall::Dev { .. }) => {
                Ok(None)
            }
            Err(error) => Err(Flaw::of_process(self.path(), &error)),
        }
    }

    /// The check where every failure is a refusal.
    fn verify(&self, stream: &UnixStream) -> Result<Option<VerifiedDaemon>, PathBuf> {
        self.examine(stream)
            .map_err(|flaw| self.refuse(flaw.path, flaw.step, &flaw.why))
    }

    pub fn checker(self: &Arc<Self>) -> PeerCheck {
        let this = self.clone();
        Arc::new(move |stream| {
            let pin = this.examine(stream).map_err(|flaw| {
                if flaw.gone(stream) {
                    CheckError::Gone
                } else {
                    CheckError::Refused(this.refuse(flaw.path, flaw.step, &flaw.why))
                }
            })?;
            let checked = CheckedPeer {
                pid: pin.as_ref().map(|p| p.pid),
                executable: pin
                    .as_ref()
                    .map_or_else(|| this.path(), |p| p.executable.clone()),
            };
            *this.pin.lock().unwrap_or_else(PoisonError::into_inner) = pin.map(Arc::new);
            Ok(checked)
        })
    }

    /// The check of the fresh connection that asks a daemon to stop: the
    /// whole check again, and the very process that was refused before. It
    /// never answers `Gone`: the request isn't repeated, and [`next`] decides
    /// what became of the daemon.
    fn same_daemon(self: &Arc<Self>, pin: Option<Arc<VerifiedDaemon>>) -> PeerCheck {
        let this = self.clone();
        Arc::new(move |stream| {
            let fresh = this.verify(stream).map_err(CheckError::Refused)?;
            match (&pin, fresh) {
                (Some(original), Some(next)) if original.identity == next.identity => {
                    #[cfg(target_os = "linux")]
                    original.signal(0).map_err(|error| {
                        CheckError::Refused(this.refuse(
                            original.executable.clone(),
                            "its first connection",
                            &error,
                        ))
                    })?;
                    Ok(CheckedPeer {
                        pid: Some(next.pid),
                        executable: next.executable,
                    })
                }
                #[cfg(target_os = "macos")]
                (None, None) if !peer::daemon_check_active() => Ok(CheckedPeer {
                    pid: None,
                    executable: this.path(),
                }),
                _ => Err(CheckError::Refused(this.refuse(
                    this.path(),
                    "its first connection",
                    &"another process answers now",
                ))),
            }
        })
    }

    /// Stops the older daemon that refused `client`, and connects again once
    /// it has exited. Answers after at most about `limit`; the wait goes on
    /// until the daemon exits, or a reconnect or the end of the client
    /// cancels it. A newer call ends this one, and takes the wait over until
    /// it has its own: if it fails, the daemon that was asked still exits.
    ///
    /// `Ok` means the app is connecting again, that this call was cancelled,
    /// or that the daemon was asked to finish its running turns first and is
    /// still at it.
    pub async fn replace(
        self: &Arc<Self>,
        client: &Client,
        mode: StopMode,
        limit: Duration,
    ) -> Result<(), String> {
        let turn = self.take_turn(client);
        // The connection task publishes Connecting before updating the pin.
        // Read the refusal while holding the same lock to capture its pin.
        let (pin, (state, refusal)) = {
            let guard = self.pin.lock().unwrap_or_else(PoisonError::into_inner);
            (guard.clone(), client.connection_now())
        };
        let call = Call {
            turn,
            client: client.clone(),
            refusal,
        };
        let ConnectionState::Incompatible {
            protocol_version: protocol,
            daemon_pid: pid,
            running_turns,
            ..
        } = state
        else {
            return Err("the daemon is not an older one".into());
        };
        let old = Arc::new(Old {
            pin,
            protocol,
            pid,
            running_turns,
        });
        let path = old
            .pin
            .as_ref()
            .map_or_else(|| self.path(), |p| p.executable.clone());
        let leaving = |lock| {
            Arc::new(Leaving {
                refusal,
                old: old.clone(),
                lock,
                limit,
            })
        };

        let lock = match self.next(&old) {
            Next::Reconnect => {
                self.reconnect(&call);
                return Ok(());
            }
            Next::Refuse(why) => {
                return Err(unverified(&self.refuse(path, "replacing it", &why)));
            }
            Next::Quit(held) => {
                let name = held
                    .as_ref()
                    .map_or(path, |(_, holder)| holder.executable.clone());
                if let Some((lock, _)) = held {
                    self.wait_for_exit(&call, leaving(lock));
                }
                return Err(format!(
                    "Please quit the older Atrium daemon (pid {pid}, {})",
                    name.display()
                ));
            }
            Next::Stop(lock) => lock,
        };
        let leaving = leaving(lock);
        let stopped = self.stop(&old, mode).await;
        if self.superseded(&call) {
            self.end_stale_wait(client);
            if stopped.is_ok() {
                self.hand_over(&call, leaving);
            }
            return Ok(());
        }
        if let Err(error) = stopped {
            // It may have exited by itself before it could be asked.
            return match self.next(&old) {
                Next::Reconnect => {
                    self.reconnect(&call);
                    Ok(())
                }
                _ => Err(error),
            };
        }
        let finishing = mode == StopMode::WhenIdle && old.running_turns > 0;
        let Some(mut wait) = self.wait_for_exit(&call, leaving.clone()) else {
            self.hand_over(&call, leaving);
            return Ok(());
        };
        // Only the wait may keep the lock file and the pin open.
        drop((old, leaving));
        match tokio::time::timeout(limit, &mut wait).await {
            Ok(Ok(exited)) => exited,
            Ok(Err(error)) if error.is_cancelled() => Ok(()),
            Ok(Err(error)) => Err(error.to_string()),
            Err(_) if finishing || self.superseded(&call) => Ok(()),
            Err(_) => {
                Err("the older daemon is still running; Atrium connects again when it stops".into())
            }
        }
    }

    fn next(&self, old: &Old) -> Next {
        let lock = read_lock(&self.lock);
        let pinned = old.pin.as_ref().map(|pin| &pin.identity);
        next(
            Rule::of(&self.install),
            old.protocol,
            old.pid,
            pinned,
            lock,
            old.gone(),
        )
    }

    /// Asks `old` to stop. Only after [`next`] said `Stop`.
    async fn stop(self: &Arc<Self>, old: &Old, mode: StopMode) -> Result<(), String> {
        #[cfg(target_os = "linux")]
        if old.protocol == 2 {
            use rustix::process::Signal;
            let signal = match mode {
                StopMode::WhenIdle => Signal::TERM,
                StopMode::Now => Signal::INT,
            };
            let pin = old.pin.as_ref().ok_or_else(|| unverified(&self.path()))?;
            return pin.signal(signal.as_raw()).map_err(|error| {
                unverified(&self.refuse(pin.executable.clone(), "stopping it", &error))
            });
        }
        let check = self.same_daemon(old.pin.clone());
        replace_hello(&self.options, check, mode, old.protocol, old.pid).await
    }

    fn waiting(&self) -> MutexGuard<'_, Wait> {
        self.wait.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Ends the wait, if any, and every call: none of them starts another.
    /// Returns the turn of the caller, who alone may start the next one.
    pub fn cancel(&self) -> u64 {
        let mut wait = self.waiting();
        wait.cancelled = wait.next_turn();
        wait.cancelled
    }

    /// Gives a new call the turn, and with it the wait of the call before, if
    /// it still runs and `client` is still at its refusal. It goes on until
    /// the new call has its own. The call before ends.
    fn take_turn(self: &Arc<Self>, client: &Client) -> u64 {
        let mut wait = self.waiting();
        let running = wait.runs().then(|| wait.leaving.upgrade()).flatten();
        let turn = wait.next_turn();
        if let Some(leaving) = running.filter(|leaving| leaving.is_current(client)) {
            self.start_wait(&mut wait, client, leaving, std::future::ready(()));
        }
        turn
    }

    /// For a `call` that lost its turn while it asked `leaving` to stop: the
    /// newer call waits for it, unless it waits already. It may have failed
    /// by now, and then nobody else would. A call that was cancelled, or
    /// whose refusal has passed, leaves nothing to wait for.
    fn hand_over(self: &Arc<Self>, call: &Call, leaving: Arc<Leaving>) {
        let mut wait = self.waiting();
        if call.turn >= wait.cancelled && !wait.runs() && leaving.is_current(&call.client) {
            self.start_wait(&mut wait, &call.client, leaving, std::future::ready(()));
        }
    }

    /// Ends a wait whose refusal has passed now, not at its next look.
    fn end_stale_wait(&self, client: &Client) {
        let mut wait = self.waiting();
        let leaving = wait.leaving.upgrade();
        if leaving.is_some_and(|leaving| !leaving.is_current(client)) {
            wait.end();
        }
    }

    pub fn is_waiting(&self) -> bool {
        self.waiting().runs()
    }

    /// Whether `call` has nothing left to do or to report: a newer one took
    /// its turn, or the connection is no longer the refusal it answers.
    fn superseded(&self, call: &Call) -> bool {
        self.waiting().turn != call.turn || call.client.connection_now().1 != call.refusal
    }

    /// Connects again, unless `call` is superseded. The turn is compared
    /// under the same lock as in [`Upgrade::cancel`], because aborting a task
    /// doesn't stop one that is already past its last wait. The refusal is
    /// compared by the connection task, when it carries the request out.
    fn reconnect(&self, call: &Call) {
        let wait = self.waiting();
        if wait.turn == call.turn {
            call.client.reconnect_from(call.refusal);
        }
    }

    /// Waits in a task until the daemon has released its lock or exited, then
    /// connects again. `None` when the turn has passed. Any change of the
    /// connection ends it too, at the next look: somebody reconnected, or
    /// the client is closing.
    fn wait_for_exit(
        self: &Arc<Self>,
        call: &Call,
        leaving: Arc<Leaving>,
    ) -> Option<JoinHandle<Result<(), String>>> {
        self.wait_for_exit_with(call, leaving, std::future::ready(()))
    }

    /// [`Upgrade::wait_for_exit`], with something to await between seeing
    /// the exit and connecting again. Only the tests hold it up there, where
    /// the connection can still change.
    fn wait_for_exit_with(
        self: &Arc<Self>,
        call: &Call,
        leaving: Arc<Leaving>,
        saw_exit: impl Future<Output = ()> + Send + 'static,
    ) -> Option<JoinHandle<Result<(), String>>> {
        let mut wait = self.waiting();
        if wait.turn != call.turn {
            return None;
        }
        // A wait that can't start leaves the one that runs alone.
        if let Err(error) = released(&leaving.lock) {
            return Some(tokio::spawn(std::future::ready(Err(error.to_string()))));
        }
        Some(self.start_wait(&mut wait, &call.client, leaving, saw_exit))
    }

    /// Starts the wait of the call whose turn it is, in place of the one that
    /// runs, if any.
    fn start_wait(
        self: &Arc<Self>,
        wait: &mut Wait,
        client: &Client,
        leaving: Arc<Leaving>,
        saw_exit: impl Future<Output = ()> + Send + 'static,
    ) -> JoinHandle<Result<(), String>> {
        let this = self.clone();
        let call = Call {
            turn: wait.turn,
            client: client.clone(),
            refusal: leaving.refusal,
        };
        wait.leaving = Arc::downgrade(&leaving);
        let task = tokio::spawn(async move {
            let since = Instant::now();
            loop {
                if this.superseded(&call) {
                    return Ok(());
                }
                if released(&leaving.lock).map_err(|error| error.to_string())? || leaving.old.gone()
                {
                    saw_exit.await;
                    this.reconnect(&call);
                    return Ok(());
                }
                let pause = if since.elapsed() < leaving.limit {
                    POLL
                } else {
                    SLOW_POLL
                };
                tokio::time::sleep(pause).await;
            }
        });
        if let Some(earlier) = wait.task.replace(task.abort_handle()) {
            earlier.abort();
        }
        task
    }
}

#[cfg(test)]
mod tests {
    use atrium_protocol::wire::{ClientMessage, ClientRole, ServerMessage};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::UnixListener;

    use super::*;

    #[test]
    fn only_unsupported_on_interim_macos_skips_verification() {
        assert_eq!(
            interim(&PeerError::Unsupported),
            cfg!(target_os = "macos") && !peer::daemon_check_active()
        );
        assert!(!interim(&PeerError::OtherUser(1234)));
        assert!(!interim(&PeerError::Inspect("failed".into())));
    }

    fn identity() -> ProcessIdentity {
        atrium_host::supervise::identify(std::process::id())
            .unwrap()
            .unwrap()
    }

    #[test]
    fn a_lock_file_that_is_missing_unreadable_or_a_link_is_refused() {
        let folder = tempfile::tempdir().unwrap();
        let lock = folder.path().join("daemon.lock");
        assert!(read_lock(&lock).is_err());
        assert!(read_lock(folder.path()).is_err());
        let held = File::create(&lock).unwrap();
        held.try_lock().unwrap();
        std::fs::write(&lock, b"\"a secret\"").unwrap();
        let why = read_lock(&lock).unwrap_err().to_string();
        assert!(!why.contains("secret"), "{why}");
        std::fs::write(&lock, vec![b' '; MAX_LOCK_BYTES as usize + 1]).unwrap();
        assert!(read_lock(&lock).is_err());
        let identity = identity();
        std::fs::write(&lock, serde_json::to_vec(&identity).unwrap()).unwrap();
        assert!(matches!(read_lock(&lock), Ok(Lock::Held(_, id)) if id == identity));
        let link = folder.path().join("link");
        std::os::unix::fs::symlink(&lock, &link).unwrap();
        assert!(read_lock(&link).is_err());
        held.unlock().unwrap();
        assert!(matches!(read_lock(&lock), Ok(Lock::Free)));
        // Looking at a free lock leaves it free for a daemon that starts.
        held.try_lock().unwrap();
    }

    #[tokio::test]
    async fn a_failed_check_is_gone_only_when_the_peer_closed() {
        use std::io::Write;
        use std::os::unix::net::UnixStream as Peer;
        let flaw = |error| Flaw::of_process("/dev/atriumd".into(), &error);
        // What the check says when the process has exited. The text alone
        // proves nothing.
        let missing = || {
            flaw(PeerError::Inspect(
                "No such file or directory (os error 2)".into(),
            ))
        };
        // `sent` is what the peer never reads.
        let pair = |sent: &[u8]| {
            let (mut ours, peer) = Peer::pair().unwrap();
            ours.write_all(sent).unwrap();
            ours.set_nonblocking(true).unwrap();
            (UnixStream::from_std(ours).unwrap(), peer)
        };

        let (stream, mut peer) = pair(b"");
        assert!(!missing().gone(&stream), "it lives");
        peer.write_all(b"unasked").unwrap();
        assert!(!missing().gone(&stream), "it lives and talks");
        peer.write_all(b"last words").unwrap();
        drop(peer);
        assert!(missing().gone(&stream));
        // It has gone, but that isn't why the check failed.
        for error in [PeerError::Unsupported, PeerError::OtherUser(1234)] {
            assert!(!flaw(error).gone(&stream));
        }

        let (stream, peer) = pair(b"unread");
        drop(peer);
        assert!(missing().gone(&stream));

        // A process that exits closes a moment after the check has failed.
        let (stream, peer) = pair(b"");
        let exits = std::thread::spawn(move || {
            std::thread::sleep(EXIT_TIME / 10);
            drop(peer);
        });
        assert!(missing().gone(&stream));
        exits.join().unwrap();
    }

    /// The daemon exits with the connection still in its queue.
    #[tokio::test]
    async fn a_connection_that_was_never_accepted_closes_with_its_daemon() {
        let folder = tempfile::tempdir_in("/tmp").unwrap();
        let socket = folder.path().join("sock");
        let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        let stream = UnixStream::connect(&socket).await.unwrap();
        assert!(!closes(&stream));
        drop(listener);
        assert!(closes(&stream));
    }

    const LINUX: Rule = Rule {
        active: true,
        signals: true,
        asks_to_quit: false,
    };
    const LINUX_STABLE: Rule = Rule {
        signals: false,
        ..LINUX
    };
    const MACOS_INTERIM: Rule = Rule {
        active: false,
        signals: false,
        asks_to_quit: true,
    };

    /// The whole table of finding 2, for both systems. The Linux states that
    /// can occur are also run against real processes in
    /// `tests/m2s1_bridge.rs`.
    #[test]
    fn what_replacing_does_in_every_state() {
        let mine = identity();
        let mut reused = mine.clone();
        reused.start_time += 1;
        let mut other = mine.clone();
        other.pid += 1;
        let file = || tempfile::tempfile().unwrap();
        let held = |id: &ProcessIdentity| Ok(Lock::Held(file(), id.clone()));
        let unreadable = || Err(io::Error::other("unreadable"));
        let decide = |rule: Rule, protocol, lock, gone| {
            let pinned = rule.active.then_some(&mine);
            match next(rule, protocol, mine.pid, pinned, lock, gone) {
                Next::Reconnect => "reconnect",
                Next::Stop(_) => "stop",
                Next::Quit(Some(_)) => "quit, wait",
                Next::Quit(None) => "quit",
                Next::Refuse(_) => "refuse",
            }
        };
        let older = [3, 4].map(|v| if v == PROTOCOL_VERSION { v + 2 } else { v });
        for rule in [LINUX, LINUX_STABLE, MACOS_INTERIM] {
            for protocol in [2, older[0], older[1]] {
                for lock in [held(&mine), held(&reused), held(&other), unreadable()] {
                    assert_eq!(decide(rule, protocol, lock, true), "reconnect", "{rule:?}");
                }
                for gone in [true, false] {
                    assert_eq!(decide(rule, protocol, Ok(Lock::Free), gone), "reconnect");
                }
            }
            for protocol in older {
                assert_eq!(decide(rule, protocol, held(&mine), false), "stop");
                assert_eq!(decide(rule, protocol, held(&other), false), "refuse");
                assert_eq!(decide(rule, protocol, unreadable(), false), "refuse");
            }
            for protocol in [0, 1, PROTOCOL_VERSION] {
                assert_eq!(decide(rule, protocol, held(&mine), false), "refuse");
            }
        }
        // Without a pin the lock can only be compared by pid.
        for protocol in older {
            assert_eq!(decide(LINUX, protocol, held(&reused), false), "refuse");
            assert_eq!(
                decide(MACOS_INTERIM, protocol, held(&reused), false),
                "stop"
            );
        }
        for (rule, when_held, when_not) in [
            (LINUX, "stop", "refuse"),
            (LINUX_STABLE, "refuse", "refuse"),
            (MACOS_INTERIM, "quit, wait", "quit"),
        ] {
            assert_eq!(decide(rule, 2, held(&mine), false), when_held, "{rule:?}");
            assert_eq!(decide(rule, 2, held(&other), false), when_not, "{rule:?}");
            assert_eq!(decide(rule, 2, unreadable(), false), when_not, "{rule:?}");
        }
        // The check is active and nothing was verified: not even a dead
        // process or a free lock makes that a success.
        for (lock, gone) in [(Ok(Lock::Free), true), (held(&mine), false)] {
            assert!(matches!(
                next(LINUX, older[0], mine.pid, None, lock, gone),
                Next::Refuse(_)
            ));
        }
    }

    const LIMIT: Duration = Duration::from_secs(10);

    /// A client that has given up until it is asked again: nothing listens,
    /// and nothing may be started.
    async fn given_up(folder: &Path) -> (Arc<Upgrade>, Client) {
        use std::os::unix::fs::PermissionsExt;
        let dir = folder.canonicalize().unwrap();
        // A temporary folder follows the umask. One that others can read is
        // refused before anything would be started.
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        let options = ClientOptions {
            socket: dir.join("daemon.sock"),
            name: "upgrade-test".into(),
            role: ClientRole::App,
            start_daemon: Some(Arc::new(|| {
                Err(io::Error::new(io::ErrorKind::InvalidInput, "no daemon"))
            })),
        };
        let lock = dir.join("daemon.lock");
        let upgrade = Upgrade::new(options.clone(), lock, DaemonInstall::Dev { dir });
        let client = Client::start_checked(options, upgrade.checker());
        let mut states = client.connection();
        let gave_up = |s: &ConnectionState| matches!(s, ConnectionState::Failed { .. });
        let settled = tokio::time::timeout(LIMIT, states.wait_for(gave_up)).await;
        let message = "no daemon".into();
        assert_eq!(
            *settled.unwrap().unwrap(),
            ConnectionState::Failed { message }
        );
        (upgrade, client)
    }

    /// A call that answers what `client` is at now.
    fn call(turn: u64, client: &Client) -> Call {
        Call {
            turn,
            client: client.clone(),
            refusal: client.connection_now().1,
        }
    }

    /// Somebody else reconnects, and that newer connection fails too.
    /// Returns what watches it from there.
    async fn newer_failure(client: &Client) -> tokio::sync::watch::Receiver<ConnectionState> {
        let mut states = client.connection();
        client.reconnect();
        let failed_again = async {
            loop {
                states.changed().await.unwrap();
                if matches!(*states.borrow_and_update(), ConnectionState::Failed { .. }) {
                    break;
                }
            }
        };
        tokio::time::timeout(LIMIT, failed_again).await.unwrap();
        states
    }

    /// An older daemon that never goes: this process.
    fn old() -> Arc<Old> {
        Arc::new(Old {
            pin: None,
            protocol: 4,
            pid: std::process::id(),
            running_turns: 0,
        })
    }

    fn leaving(call: &Call, lock: File) -> Arc<Leaving> {
        Arc::new(Leaving {
            refusal: call.refusal,
            old: old(),
            lock,
            limit: LIMIT,
        })
    }

    async fn until(mut met: impl FnMut() -> bool) {
        let polls = async {
            while !met() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        tokio::time::timeout(LIMIT, polls).await.unwrap();
    }

    /// The app's next `Hello`, and what it asks for. Skips connections that
    /// the app gave up before it said anything.
    async fn hello(listener: &UnixListener) -> (UnixStream, Option<StopMode>) {
        let said = async {
            loop {
                let (mut stream, _) = listener.accept().await.unwrap();
                let Ok(length) = stream.read_u32().await else {
                    continue;
                };
                let mut frame = vec![0; length as usize];
                stream.read_exact(&mut frame).await.unwrap();
                let ClientMessage::Hello { replace, .. } =
                    serde_json::from_slice(&frame[1..]).unwrap()
                else {
                    panic!("not a Hello");
                };
                return (stream, replace);
            }
        };
        tokio::time::timeout(LIMIT, said).await.unwrap()
    }

    /// Answers `Hello` as the older daemon `pid`.
    async fn refuse(stream: &mut UnixStream, pid: u32) {
        let message = serde_json::to_vec(&ServerMessage::Incompatible {
            protocol_version: 4,
            message: "old".into(),
            daemon_version: "old".into(),
            daemon_pid: pid,
            running_turns: 1,
        })
        .unwrap();
        let mut frame = (message.len() as u32 + 1).to_be_bytes().to_vec();
        frame.push(0);
        frame.extend(message);
        stream.write_all(&frame).await.unwrap();
    }

    /// A client that the older daemon `pid` refused. The test answers for
    /// that daemon, so this client doesn't check it; `replace` does.
    async fn refused(
        dir: &Path,
        listener: &UnixListener,
        pid: u32,
        log: Log,
    ) -> (Arc<Upgrade>, Client) {
        let options = ClientOptions {
            socket: dir.join("daemon.sock"),
            name: "upgrade-test".into(),
            role: ClientRole::App,
            start_daemon: None,
        };
        let install = DaemonInstall::Dev { dir: dir.into() };
        let upgrade = Upgrade::with_log(options.clone(), dir.join("daemon.lock"), install, log);
        let executable = dir.join("atriumd");
        let check: PeerCheck = Arc::new(move |_| {
            Ok(CheckedPeer {
                pid: Some(pid),
                executable: executable.clone(),
            })
        });
        let client = Client::start_checked(options, check);
        refuse(&mut hello(listener).await.0, pid).await;
        until(|| is_refused(&client)).await;
        (upgrade, client)
    }

    fn is_refused(client: &Client) -> bool {
        matches!(
            client.connection_now().0,
            ConnectionState::Incompatible { .. }
        )
    }

    /// An app that an older daemon refused, and that daemon's lock. The lock
    /// file is empty, so `replace` refuses to ask the daemon.
    struct App {
        _folder: tempfile::TempDir,
        dir: PathBuf,
        held: Arc<File>,
        listener: UnixListener,
        upgrade: Arc<Upgrade>,
        client: Client,
    }

    impl App {
        /// `exits`: the daemon releases its lock while a call is refused.
        async fn new(exits: bool) -> Self {
            use std::os::unix::fs::PermissionsExt;
            let folder = tempfile::tempdir().unwrap();
            let dir = folder.path().canonicalize().unwrap();
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
            let held = Arc::new(File::create(dir.join("daemon.lock")).unwrap());
            held.try_lock().unwrap();
            let listener = UnixListener::bind(dir.join("daemon.sock")).unwrap();
            let lock = held.clone();
            let log = Box::new(move |_: &str| {
                if exits {
                    lock.unlock().unwrap();
                }
            });
            let (upgrade, client) = refused(&dir, &listener, std::process::id(), log).await;
            Self {
                _folder: folder,
                dir,
                held,
                listener,
                upgrade,
                client,
            }
        }

        fn lock(&self) -> File {
            File::open(self.dir.join("daemon.lock")).unwrap()
        }

        /// A call that asked the daemon to stop, and waits.
        fn first_waits(&self) -> JoinHandle<Result<(), String>> {
            let first = call(self.upgrade.cancel(), &self.client);
            self.upgrade
                .wait_for_exit(&first, leaving(&first, self.lock()))
                .unwrap()
        }

        async fn replace(&self) -> Result<(), String> {
            let now = StopMode::Now;
            self.upgrade.replace(&self.client, now, LIMIT).await
        }

        async fn replace_fails(&self) {
            let message = unverified(&self.dir.join("atriumd"));
            assert_eq!(self.replace().await, Err(message));
        }

        /// The app connects again by itself.
        async fn connects(&self) {
            assert_eq!(hello(&self.listener).await.1, None);
        }

        /// Somebody reconnects, and the older daemon refuses the app again.
        async fn refused_again(&self) {
            let before = self.client.connection_now().1;
            self.client.reconnect();
            let (mut stream, asked) = hello(&self.listener).await;
            assert_eq!(asked, None);
            refuse(&mut stream, std::process::id()).await;
            until(|| self.client.connection_now().1 != before && is_refused(&self.client)).await;
        }

        async fn closes(&self) {
            self.client.shutdown();
            until(|| self.client.connection_now().0 == ConnectionState::Closed).await;
        }

        /// The lock names this process, so `replace` asks it to stop. Only
        /// under the interim rule, where a daemon isn't checked.
        #[cfg(target_os = "macos")]
        fn can_be_asked(&self) {
            let lock = self.dir.join("daemon.lock");
            std::fs::write(lock, serde_json::to_vec(&identity()).unwrap()).unwrap();
        }
    }

    /// The daemon was asked by the first call. It exits after the second
    /// one, or in the middle of it.
    #[tokio::test]
    async fn a_call_that_fails_leaves_the_wait_before_it() {
        for exits_meanwhile in [false, true] {
            let app = App::new(exits_meanwhile).await;
            let first = app.first_waits();
            app.replace_fails().await;
            // The first call has nothing left to report (`replace`).
            let ended = tokio::time::timeout(LIMIT, first).await.unwrap();
            assert!(ended.unwrap_err().is_cancelled());
            if !exits_meanwhile {
                assert!(app.upgrade.is_waiting());
                app.held.unlock().unwrap();
            }
            app.connects().await;
            app.client.shutdown();
        }
    }

    #[tokio::test]
    async fn a_call_that_fails_starts_no_wait_of_its_own() {
        let app = App::new(false).await;
        app.replace_fails().await;
        assert!(!app.upgrade.is_waiting());
        // Nor does it bring one back that was cancelled.
        let _first = app.first_waits();
        app.upgrade.cancel();
        app.replace_fails().await;
        assert!(!app.upgrade.is_waiting());
        app.client.shutdown();
    }

    /// The older daemon keeps its lock, so only the change of the connection
    /// can end the wait.
    #[tokio::test]
    async fn a_wait_that_a_failed_call_left_ends_with_its_refusal() {
        for reconnects in [true, false] {
            let app = App::new(false).await;
            let _first = app.first_waits();
            app.replace_fails().await;
            assert!(app.upgrade.is_waiting());
            let stale = call(0, &app.client);
            if reconnects {
                app.refused_again().await;
            } else {
                app.closes().await;
            }
            until(|| !app.upgrade.is_waiting()).await;
            // A wait that hasn't looked since: the next call doesn't take it
            // over, not even until that look.
            let turn = app.upgrade.cancel();
            let stale = Call { turn, ..stale };
            app.upgrade
                .wait_for_exit(&stale, leaving(&stale, app.lock()))
                .unwrap();
            assert!(app.upgrade.is_waiting());
            assert!(app.replace().await.is_err());
            assert!(!app.upgrade.is_waiting());
            app.client.shutdown();
        }
    }

    /// The daemon agreed to stop, but the call that asked had lost its turn.
    #[tokio::test]
    async fn only_a_call_that_was_overtaken_hands_its_wait_over() {
        let app = App::new(false).await;
        let asked = call(app.upgrade.take_turn(&app.client), &app.client);
        let hand_over = || {
            app.upgrade.hand_over(&asked, leaving(&asked, app.lock()));
            app.upgrade.is_waiting()
        };
        app.replace_fails().await;
        assert!(hand_over());

        app.upgrade.cancel();
        assert!(!hand_over(), "it was cancelled");
        app.replace_fails().await;
        assert!(!hand_over(), "a newer call doesn't undo that");
        app.client.shutdown();
    }

    #[tokio::test]
    async fn a_call_whose_refusal_has_passed_hands_nothing_over() {
        for reconnects in [true, false] {
            let app = App::new(false).await;
            let asked = call(app.upgrade.take_turn(&app.client), &app.client);
            if reconnects {
                app.refused_again().await;
            } else {
                app.closes().await;
            }
            app.upgrade.hand_over(&asked, leaving(&asked, app.lock()));
            assert!(!app.upgrade.is_waiting());
            app.client.shutdown();
        }
    }

    /// Something else still holds what the wait was for.
    #[tokio::test]
    async fn a_wait_that_ended_by_itself_is_not_taken_over() {
        let app = App::new(false).await;
        let first = call(app.upgrade.cancel(), &app.client);
        let broken = leaving(&first, no_lock());
        let ended = {
            let mut wait = app.upgrade.waiting();
            let ready = std::future::ready(());
            app.upgrade
                .start_wait(&mut wait, &app.client, broken.clone(), ready)
        };
        let ended = tokio::time::timeout(LIMIT, ended).await;
        assert!(ended.unwrap().unwrap().is_err());
        app.replace_fails().await;
        assert!(!app.upgrade.is_waiting());
        drop(broken);
        app.client.shutdown();
    }

    /// A lock that can't even be looked at.
    fn no_lock() -> File {
        #[cfg(target_os = "linux")]
        {
            let path = rustix::fs::OFlags::PATH.bits() as i32;
            let mut options = OpenOptions::new();
            options.read(true).custom_flags(path).open("/").unwrap()
        }
        #[cfg(target_os = "macos")]
        {
            let (socket, _) = std::os::unix::net::UnixStream::pair().unwrap();
            File::from(std::os::fd::OwnedFd::from(socket))
        }
    }

    #[tokio::test]
    async fn only_a_newer_wait_that_starts_replaces_the_one_before() {
        let app = App::new(false).await;
        let first = call(app.upgrade.cancel(), &app.client);
        let earlier = leaving(&first, app.lock());
        app.upgrade.wait_for_exit(&first, earlier.clone()).unwrap();

        let second = call(app.upgrade.take_turn(&app.client), &app.client);
        let wait = |lock| app.upgrade.wait_for_exit(&second, leaving(&second, lock));
        let ended = tokio::time::timeout(LIMIT, wait(no_lock()).unwrap()).await;
        assert!(ended.unwrap().unwrap().is_err());
        assert!(app.upgrade.is_waiting());

        let held = tempfile::NamedTempFile::new().unwrap();
        held.as_file().try_lock().unwrap();
        wait(File::open(held.path()).unwrap()).unwrap();
        // Nobody released the first lock: that wait was ended.
        until(|| Arc::strong_count(&earlier) == 1).await;
        assert!(app.upgrade.is_waiting());
        held.as_file().unlock().unwrap();
        app.connects().await;
        app.client.shutdown();
    }

    /// Without a check (the interim rule) this test can be the daemon that
    /// is asked. On Linux, see `linux::a_request_that_fails_leaves_the_wait_before_it`.
    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn interim_a_request_that_fails_leaves_the_wait_before_it() {
        let app = App::new(false).await;
        app.can_be_asked();
        let _first = app.first_waits();
        let (failed, asked) = tokio::join!(app.replace(), async {
            // Hangs up without an answer.
            hello(&app.listener).await.1
        });
        assert_eq!(asked, Some(StopMode::Now));
        assert!(failed.is_err());
        assert!(app.upgrade.is_waiting());
        app.held.unlock().unwrap();
        app.connects().await;
        app.client.shutdown();
    }

    /// The daemon hears the first call only after the second has failed. It
    /// stops all the same, so somebody has to wait for it.
    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn interim_a_request_that_a_failed_call_overtook_is_waited_for() {
        let app = App::new(false).await;
        app.can_be_asked();
        let (first, ()) = tokio::join!(app.replace(), async {
            let (mut stream, asked) = hello(&app.listener).await;
            assert_eq!(asked, Some(StopMode::Now));
            std::fs::write(app.dir.join("daemon.lock"), b"{").unwrap();
            app.replace_fails().await;
            assert!(!app.upgrade.is_waiting());
            refuse(&mut stream, std::process::id()).await;
        });
        assert_eq!(first, Ok(()));
        assert!(app.upgrade.is_waiting());
        app.held.unlock().unwrap();
        app.connects().await;
        app.client.shutdown();
    }

    /// The daemon agrees to stop after the call was cancelled, or after
    /// somebody reconnected. Nobody waits, not even until the next look.
    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn interim_a_request_that_nobody_needs_any_more_leaves_no_wait() {
        for cancelled in [true, false] {
            let app = App::new(false).await;
            app.can_be_asked();
            // The second call takes this wait over. It looks rarely, so it
            // won't have noticed by itself that the connection changed.
            let first = call(app.upgrade.cancel(), &app.client);
            let rarely = Arc::new(Leaving {
                refusal: first.refusal,
                old: old(),
                lock: app.lock(),
                limit: Duration::ZERO,
            });
            app.upgrade.wait_for_exit(&first, rarely).unwrap();
            let (second, ()) = tokio::join!(app.replace(), async {
                let (mut stream, asked) = hello(&app.listener).await;
                assert_eq!(asked, Some(StopMode::Now));
                assert!(app.upgrade.is_waiting());
                if cancelled {
                    app.upgrade.cancel();
                } else {
                    app.refused_again().await;
                }
                refuse(&mut stream, std::process::id()).await;
            });
            assert_eq!(second, Ok(()));
            assert!(!app.upgrade.is_waiting(), "cancelled: {cancelled}");
            app.client.shutdown();
        }
    }

    /// While `replace` waits for its answer, it holds nothing that the wait
    /// needs: the lock file and the pin close with the wait.
    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn interim_only_the_wait_keeps_the_lock_file_and_the_pin() {
        let app = App::new(false).await;
        app.can_be_asked();
        let (answer, ()) = tokio::join!(app.replace(), async {
            let (mut stream, _) = hello(&app.listener).await;
            refuse(&mut stream, std::process::id()).await;
            until(|| app.upgrade.is_waiting()).await;
            let leaving = app.upgrade.waiting().leaving.clone();
            assert_eq!(leaving.strong_count(), 1);
            let old = Arc::downgrade(&leaving.upgrade().unwrap().old);
            assert_eq!(old.strong_count(), 1);
            app.held.unlock().unwrap();
        });
        assert_eq!(answer, Ok(()));
        app.connects().await;
        app.client.shutdown();
    }

    /// A cancelled wait can be past its last pause already, where aborting
    /// its task is too late. Its turn still stops it.
    #[tokio::test]
    async fn a_turn_that_has_passed_neither_waits_nor_connects() {
        let folder = tempfile::tempdir().unwrap();
        let (upgrade, client) = given_up(folder.path()).await;
        let mut states = client.connection();
        let passed = call(upgrade.cancel(), &client);
        let current = call(upgrade.cancel(), &client);
        assert!(upgrade.superseded(&passed));
        assert!(!upgrade.superseded(&current));
        upgrade.reconnect(&passed);
        let quiet = tokio::time::timeout(Duration::from_millis(200), states.changed()).await;
        assert!(quiet.is_err(), "a passed turn connected");
        let held = tempfile::NamedTempFile::new().unwrap();
        held.as_file().try_lock().unwrap();
        let wait = |call| {
            let lock = File::open(held.path()).unwrap();
            upgrade.wait_for_exit(call, leaving(call, lock))
        };
        assert!(wait(&passed).is_none());
        assert!(!upgrade.is_waiting());
        let waiting = wait(&current).unwrap();
        assert!(upgrade.is_waiting());

        upgrade.reconnect(&current);
        let changed = tokio::time::timeout(LIMIT, states.changed()).await;
        changed.unwrap().unwrap();
        assert!(upgrade.superseded(&current));
        // That change of the connection ended the wait.
        let ended = tokio::time::timeout(LIMIT, waiting).await;
        ended.unwrap().unwrap().unwrap();
        client.shutdown();
    }

    /// Nobody replaced again, but the connection isn't at the refusal that
    /// the call answers any more. Its turn alone lets it do nothing.
    #[tokio::test]
    async fn a_call_whose_refusal_has_passed_neither_waits_nor_connects() {
        let folder = tempfile::tempdir().unwrap();
        let (upgrade, client) = given_up(folder.path()).await;
        let call = call(upgrade.cancel(), &client);
        let mut states = newer_failure(&client).await;
        assert!(upgrade.superseded(&call));
        upgrade.reconnect(&call);
        let quiet = tokio::time::timeout(Duration::from_millis(200), states.changed()).await;
        assert!(quiet.is_err(), "the newer connection was replaced");
        // The older daemon still has its lock, and nothing changes any more.
        let held = tempfile::NamedTempFile::new().unwrap();
        held.as_file().try_lock().unwrap();
        let lock = File::open(held.path()).unwrap();
        let waiting = upgrade.wait_for_exit(&call, leaving(&call, lock)).unwrap();
        let ended = tokio::time::timeout(LIMIT, waiting).await;
        ended.unwrap().unwrap().unwrap();
        client.shutdown();
    }

    /// The wait saw the older daemon go and is past every look at the
    /// connection when somebody reconnects. Its own request is all that is
    /// left, and the newer connection's failure stays.
    #[tokio::test]
    async fn a_wait_that_saw_the_exit_leaves_a_newer_connection_alone() {
        let folder = tempfile::tempdir().unwrap();
        let (upgrade, client) = given_up(folder.path()).await;
        let call = call(upgrade.cancel(), &client);
        let held = tempfile::NamedTempFile::new().unwrap();
        held.as_file().try_lock().unwrap();
        let lock = File::open(held.path()).unwrap();
        let (exit_seen, sees_exit) = tokio::sync::oneshot::channel();
        let (resume, resumed) = tokio::sync::oneshot::channel();
        let hold = async move {
            exit_seen.send(()).unwrap();
            resumed.await.unwrap();
        };
        let waiting = upgrade
            .wait_for_exit_with(&call, leaving(&call, lock), hold)
            .unwrap();
        held.as_file().unlock().unwrap();
        tokio::time::timeout(LIMIT, sees_exit)
            .await
            .unwrap()
            .unwrap();
        let mut states = newer_failure(&client).await;
        resume.send(()).unwrap();
        let ended = tokio::time::timeout(LIMIT, waiting).await;
        ended.unwrap().unwrap().unwrap();
        let quiet = tokio::time::timeout(Duration::from_millis(200), states.changed()).await;
        assert!(quiet.is_err(), "the newer connection was replaced");
        client.shutdown();
    }

    #[cfg(target_os = "linux")]
    mod linux {
        use std::os::unix::fs::PermissionsExt;
        use std::sync::mpsc;

        use super::*;

        fn options(socket: PathBuf) -> ClientOptions {
            ClientOptions {
                socket,
                name: "upgrade-test".into(),
                role: ClientRole::App,
                start_daemon: None,
            }
        }

        fn logged(lock: PathBuf, dir: &Path) -> (Arc<Upgrade>, mpsc::Receiver<String>) {
            let (lines, log) = mpsc::channel();
            let upgrade = Upgrade::with_log(
                options(dir.join("daemon.sock")),
                lock,
                DaemonInstall::Dev { dir: dir.into() },
                Box::new(move |line| lines.send(line.into()).unwrap()),
            );
            (upgrade, log)
        }

        /// A process that fails the check is refused by the check itself,
        /// not only by the client's own guard against a missing pid, and
        /// the log says what failed and where.
        #[tokio::test]
        async fn a_failed_check_is_an_error_and_its_reason_is_logged() {
            let folder = tempfile::tempdir().unwrap();
            let lock = folder.path().join("daemon.lock");
            let (upgrade, log) = logged(lock, folder.path());
            // This test's own process: right user, wrong executable.
            let (stream, _other) = UnixStream::pair().unwrap();
            let path = folder.path().join("atriumd");
            assert_eq!(
                upgrade.checker()(&stream).err(),
                Some(CheckError::Refused(path.clone()))
            );
            let line = log.try_recv().unwrap();
            assert!(line.contains("its process"), "{line}");
            assert!(line.contains(&path.display().to_string()), "{line}");
            assert!(line.contains("unexpected daemon name"), "{line}");
            assert!(log.try_recv().is_err(), "one line for each failure");
        }

        #[test]
        fn daemon_fixture() {
            use std::io::Read;
            if let Some(socket) = std::env::var_os("ATRIUM_UPGRADE_TEST_SOCKET") {
                let mut stream = std::os::unix::net::UnixStream::connect(socket).unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(30)))
                    .unwrap();
                let _ = stream.read(&mut [0]);
            }
        }

        /// Takes connections into its queue and never answers.
        #[test]
        fn listening_fixture() {
            if let Some(socket) = std::env::var_os("ATRIUM_UPGRADE_TEST_LISTEN") {
                let _listener = std::os::unix::net::UnixListener::bind(socket).unwrap();
                std::thread::sleep(Duration::from_secs(30));
            }
        }

        struct Fixture {
            folder: tempfile::TempDir,
            dir: PathBuf,
            listener: UnixListener,
        }

        impl Fixture {
            fn new() -> Self {
                let folder = tempfile::tempdir().unwrap();
                let dir = folder.path().canonicalize().unwrap();
                std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
                let exe = dir.join("atriumd");
                std::fs::copy(std::env::current_exe().unwrap(), &exe).unwrap();
                std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
                let listener = UnixListener::bind(dir.join("daemon.sock")).unwrap();
                Self {
                    folder,
                    dir,
                    listener,
                }
            }

            /// Runs one of the tests above in its own process, as the
            /// `atriumd` of this folder. `var` tells it which socket.
            async fn spawn(&self, test: &str, var: &str, socket: &Path) -> tokio::process::Child {
                let mut command = tokio::process::Command::new(self.dir.join("atriumd"));
                command
                    .args(["--exact", &format!("upgrade::tests::linux::{test}")])
                    .env_clear()
                    .env(var, socket)
                    .stdout(std::process::Stdio::null())
                    .kill_on_drop(true);
                tokio::time::timeout(Duration::from_secs(10), async {
                    loop {
                        // Another test's fork may hold the copy's writable
                        // descriptor until its own exec (ETXTBSY).
                        match command.spawn() {
                            Err(e) if e.kind() == io::ErrorKind::ExecutableFileBusy => {
                                tokio::time::sleep(Duration::from_millis(10)).await;
                            }
                            child => return child.unwrap(),
                        }
                    }
                })
                .await
                .unwrap()
            }

            /// A process that passes the check, connected.
            async fn daemon(&self) -> (tokio::process::Child, UnixStream) {
                let socket = self.dir.join("daemon.sock");
                let child = self
                    .spawn("daemon_fixture", "ATRIUM_UPGRADE_TEST_SOCKET", &socket)
                    .await;
                let (stream, _) =
                    tokio::time::timeout(Duration::from_secs(10), self.listener.accept())
                        .await
                        .unwrap()
                        .unwrap();
                (child, stream)
            }
        }

        /// The connection that asks for the stop must be to the process that
        /// was refused. Another daemon can pass the whole check and hold the
        /// lock by then; it was never the one to replace.
        #[tokio::test]
        async fn another_verified_daemon_is_not_the_one_to_replace() {
            let fixture = Fixture::new();
            let lock = fixture.folder.path().join("daemon.lock");
            let held = File::create(&lock).unwrap();
            held.try_lock().unwrap();
            let name = |child: &tokio::process::Child| {
                let id = atrium_host::supervise::identify(child.id().unwrap());
                std::fs::write(&lock, serde_json::to_vec(&id.unwrap().unwrap()).unwrap()).unwrap();
            };
            let (upgrade, log) = logged(lock.clone(), &fixture.dir);
            let (mut first, to_first) = fixture.daemon().await;
            name(&first);
            let pin = Arc::new(upgrade.verify(&to_first).unwrap().unwrap());
            let check = upgrade.same_daemon(Some(pin));
            assert_eq!(check(&to_first).unwrap().pid, first.id());

            let (mut second, to_second) = fixture.daemon().await;
            name(&second);
            assert_eq!(
                upgrade.verify(&to_second).unwrap().unwrap().pid,
                second.id().unwrap()
            );
            assert!(check(&to_second).is_err());
            assert!(log.try_recv().unwrap().contains("another process"));

            // The lock's own refusals name the step and quote nothing.
            std::fs::write(&lock, b"\"a secret\"").unwrap();
            assert!(upgrade.verify(&to_second).is_err());
            let line = log.try_recv().unwrap();
            assert!(line.contains("its lock file"), "{line}");
            assert!(!line.contains("secret"), "{line}");
            assert!(first.try_wait().unwrap().is_none());
            assert!(second.try_wait().unwrap().is_none());
            first.kill().await.unwrap();
            second.kill().await.unwrap();
        }

        /// The daemon is the one that refused the app and holds its lock, so
        /// it may be asked. But this test answers on the socket, not that
        /// daemon, and the request fails.
        #[tokio::test]
        async fn a_request_that_fails_leaves_the_wait_before_it() {
            let fixture = Fixture::new();
            let lock = fixture.dir.join("daemon.lock");
            let held = File::create(&lock).unwrap();
            held.try_lock().unwrap();
            let (mut daemon, stream) = fixture.daemon().await;
            let pid = daemon.id().unwrap();
            let id = atrium_host::supervise::identify(pid).unwrap().unwrap();
            std::fs::write(&lock, serde_json::to_vec(&id).unwrap()).unwrap();
            let (lines, log) = mpsc::channel();
            let log_line = Box::new(move |line: &str| lines.send(line.to_string()).unwrap());
            let (upgrade, client) = refused(&fixture.dir, &fixture.listener, pid, log_line).await;
            let pin = upgrade.verify(&stream).unwrap().map(Arc::new);
            *upgrade.pin.lock().unwrap() = pin;

            let first = call(upgrade.cancel(), &client);
            let asked = leaving(&first, File::open(&lock).unwrap());
            upgrade.wait_for_exit(&first, asked).unwrap();
            let failed = upgrade.replace(&client, StopMode::Now, LIMIT).await;
            assert_eq!(failed, Err(unverified(&fixture.dir.join("atriumd"))));
            let line = log.try_recv().unwrap();
            assert!(line.contains("its process"), "it was never asked: {line}");
            assert!(upgrade.is_waiting());
            held.unlock().unwrap();
            assert_eq!(hello(&fixture.listener).await.1, None);
            client.shutdown();
            daemon.kill().await.unwrap();
        }

        /// The kill can land anywhere in the check, which still passes while
        /// the signal is on its way. The first answer after that, and every
        /// later one, is that the daemon has gone.
        #[tokio::test]
        async fn a_daemon_that_exits_during_its_check_is_gone() {
            let fixture = Fixture::new();
            let lock = fixture.dir.join("daemon.lock");
            let held = File::create(&lock).unwrap();
            held.try_lock().unwrap();
            let (upgrade, log) = logged(lock.clone(), &fixture.dir);
            let check = upgrade.checker();
            for _ in 0..5 {
                let (mut daemon, stream) = fixture.daemon().await;
                let id = atrium_host::supervise::identify(daemon.id().unwrap());
                std::fs::write(&lock, serde_json::to_vec(&id.unwrap().unwrap()).unwrap()).unwrap();
                assert!(check(&stream).is_ok());
                daemon.start_kill().unwrap();
                let until = Instant::now() + LIMIT;
                let error = loop {
                    assert!(Instant::now() < until, "a killed daemon still passes");
                    if let Err(error) = check(&stream) {
                        break error;
                    }
                };
                assert_eq!(error, CheckError::Gone);
                daemon.wait().await.unwrap();
                assert_eq!(check(&stream).err(), Some(CheckError::Gone));
            }
            assert!(log.try_recv().is_err(), "nobody was refused");
        }

        /// A free lock proves nothing. The pin does, also when something else
        /// keeps the connection open.
        #[tokio::test]
        async fn a_free_lock_is_a_refusal_until_the_process_has_exited() {
            let fixture = Fixture::new();
            let lock = fixture.dir.join("daemon.lock");
            File::create(&lock).unwrap();
            let (upgrade, log) = logged(lock, &fixture.dir);
            let (mut daemon, stream) = fixture.daemon().await;
            assert_eq!(
                upgrade.checker()(&stream).err(),
                Some(CheckError::Refused(fixture.dir.join("atriumd")))
            );
            let line = log.try_recv().unwrap();
            assert!(line.contains("its lock file"), "{line}");
            assert!(line.contains("nobody holds it"), "{line}");

            let Err(flaw) = upgrade.examine(&stream) else {
                panic!("a free lock passed");
            };
            let (open, _other) = UnixStream::pair().unwrap();
            assert!(!flaw.gone(&open));
            daemon.kill().await.unwrap();
            assert!(flaw.gone(&open));
        }

        /// The whole client: the daemon exits between `connect` and the check.
        #[tokio::test]
        async fn a_daemon_that_exits_before_its_check_is_tried_again() {
            let fixture = Fixture::new();
            let socket = fixture.dir.join("own.sock");
            let mut daemon = fixture
                .spawn("listening_fixture", "ATRIUM_UPGRADE_TEST_LISTEN", &socket)
                .await;
            let listens = async {
                while UnixStream::connect(&socket).await.is_err() {
                    assert!(daemon.try_wait().unwrap().is_none());
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            };
            tokio::time::timeout(LIMIT, listens).await.unwrap();

            let (upgrade, log) = logged(fixture.dir.join("daemon.lock"), &fixture.dir);
            let check = upgrade.checker();
            let daemon = Mutex::new(daemon);
            let (answer, answers) = mpsc::channel();
            let exits_first: PeerCheck = Arc::new(move |stream| {
                let mut daemon = daemon.lock().unwrap();
                daemon.start_kill().unwrap();
                while daemon.try_wait().unwrap().is_none() {
                    std::thread::sleep(Duration::from_millis(1));
                }
                let checked = check(stream);
                answer.send(checked.as_ref().err().cloned()).unwrap();
                checked
            });
            let (start, mut starts) = tokio::sync::mpsc::unbounded_channel();
            let options = ClientOptions {
                start_daemon: Some(Arc::new(move || {
                    let _ = start.send(());
                    Ok(())
                })),
                ..options(socket)
            };
            let client = Client::start_checked(options, exits_first);
            let started = tokio::time::timeout(LIMIT, starts.recv()).await;
            started.unwrap().unwrap();
            assert_eq!(answers.try_recv().unwrap(), Some(CheckError::Gone));
            let state = client.connection_now().0;
            assert!(
                matches!(state, ConnectionState::Connecting { .. }),
                "{state:?}"
            );
            assert!(log.try_recv().is_err(), "nobody was refused");
            client.shutdown();
        }
    }
}
