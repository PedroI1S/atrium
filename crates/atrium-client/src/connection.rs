//! The socket: connecting, the handshake, and the read and write loops.
//!
//! One task ([`run`]) owns the connection for the client's whole life. While
//! connected it has two helpers, one reading frames into the state and one
//! writing queued frames, so reading never waits on writing and neither
//! waits on a window.
//!
//! What ends a connection decides what happens next:
//! - the socket closed or stalled: reconnect at once, then with backoff
//!   (connections that keep dropping before [`SETTLED`] are spaced like
//!   failed attempts, so a daemon that welcomes and closes isn't hammered);
//! - nothing is listening, or it closed or exited before the handshake was
//!   over, or it has no place for the app ([`TOO_MANY_CLIENTS`]): call the
//!   start hook (again after a while, see [`starts`]), keep trying with
//!   backoff;
//! - the daemon answered any other `Incompatible`, the socket isn't safe, or the
//!   daemon broke the protocol: stop, and wait for [`crate::Client::reconnect`].
//!   None of these starts a daemon.

use std::io;
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use atrium_protocol::PROTOCOL_VERSION;
use atrium_protocol::limits::HELLO_TIMEOUT;
use atrium_protocol::wire::{ClientMessage, ClientRole, ServerMessage, StopMode};
use tokio::io::{AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::sync::mpsc;

use crate::codec::{self, Frame};
use crate::streams::{Drain, Inputs};
use crate::{
    CheckError, ClientOptions, ConnectionState, ConnectionVersion, PeerCheck, Shared, unverified,
};

/// A control frame for the daemon. `drain` is the terminal input that was
/// accepted before it and must be written first (S10): a detach or a close
/// never overtakes it.
pub(crate) struct Outbound {
    pub frame: Frame,
    pub drain: Option<Drain>,
}

pub(crate) enum Control {
    /// Only while the connection is still at this version, if one is given.
    Reconnect(Option<ConnectionVersion>),
    Shutdown,
}

/// The next request that still applies. Every place that reads `control`
/// reads it here: a reconnect meant for an earlier state must not cut an
/// attempt or a wait short, nor retry a refusal. Only this task changes the
/// connection state, so what is compared here stays true until the request
/// is carried out. Cancellation-safe: what is dropped didn't apply anyway.
async fn request(
    control: &mut mpsc::UnboundedReceiver<Control>,
    shared: &Shared,
) -> Option<Control> {
    loop {
        match control.recv().await {
            Some(Control::Reconnect(Some(version)))
                if version != shared.with(|state| state.connection_version()) => {}
            request => return request,
        }
    }
}

/// For connecting and each write. Reads have no deadline once the handshake
/// is over: an idle connection is normal.
const IO_TIMEOUT: Duration = Duration::from_secs(5);

/// For the answer to `Hello`. A full daemon lets the app wait for a place
/// for `HELLO_TIMEOUT` and 1 s more (`APP_PLACE_WAIT` in the daemon's
/// `server.rs`), so that the places of silent connections free in time. Giving
/// up before that would put the app at the end of the line again. The other
/// 2 s are for a slow machine.
const ANSWER_TIMEOUT: Duration = HELLO_TIMEOUT.saturating_add(Duration::from_secs(1 + 2));

/// The message of `Incompatible` from a daemon whose every place is taken
/// (`atrium_protocol::limits::MAX_CONNECTIONS`). It passes, unlike every
/// other refusal.
const TOO_MANY_CLIENTS: &str = "too many clients";

/// The start hook runs on the first failed attempt and every this many
/// after it.
const START_EVERY: u32 = 20;

/// The failed attempts in between on which it runs too: about 0.75 s, 2.5 s
/// and 6.5 s after the first.
const START_SOONER: [u32; 3] = [5, 7, 11];

/// Whether the start hook runs after this failed attempt.
///
/// Once isn't enough. A daemon that is ending stops listening first and gives
/// up its lock last, and a daemon started in between ends because of that
/// lock. The hook's answer doesn't always tell: it stops waiting for a daemon
/// that is slow to reach the lock. So it runs again whatever it answered, and
/// ever later: a daemon that holds the lock and never listens isn't met with
/// one start after another.
fn starts(attempt: u32) -> bool {
    attempt % START_EVERY == 1 || START_SOONER.contains(&attempt)
}

/// A connection that lasted this long was a working one. One that dropped
/// sooner is an early drop; the second in a row and those after it are
/// followed by a wait.
const SETTLED: Duration = Duration::from_secs(2);

/// How long to wait before the attempt after `attempt` failed ones.
fn backoff(attempt: u32) -> Duration {
    Duration::from_millis((25u64 << attempt.min(6)).min(1000))
}

/// Why a connection (or an attempt at one) ended.
enum Ended {
    /// The client is shutting down.
    Shutdown,
    /// Asked to try again now.
    Retry,
    /// It was up and dropped.
    Lost,
    /// Nothing is listening.
    Absent,
    /// Somebody listened, but went before the handshake was over, or has no
    /// place for the app yet.
    Unreachable,
    /// Not to be retried without being asked.
    Refused(ConnectionState),
}

/// Whether a failed start may pass, because another daemon is there: it holds
/// the lock that the new one needed, or it listens. The socket's file alone
/// says nothing, since a daemon that crashed leaves it behind.
///
/// `listened` is what the attempt before the start found. Only if nobody did
/// is the socket tried again, for a daemon that came up meanwhile: a full one
/// would hold a place for that question for seconds, and it may be the one
/// that the app's next attempt needs. If the daemon has ended since, this
/// start's error passes, and the next start's doesn't.
///
/// `InvalidInput` is the hook refusing to start anything (the app's
/// `ATRIUM_DAEMON`): trying again gives the same answer, whoever listens.
async fn is_transient_start_error(error: &io::Error, listened: bool, socket: &Path) -> bool {
    if error.kind() == io::ErrorKind::InvalidInput {
        return false;
    }
    error.kind() == io::ErrorKind::AddrInUse
        || error
            .to_string()
            .contains("another daemon is already running")
        || listened
        || within(UnixStream::connect(socket)).await.is_ok()
}

/// Reduces a potentially multi-line start-up error (e.g. a log or stderr tail)
/// to a single relevant line for `ConnectionState::Failed { message }`, which
/// has no separate details field.
fn one_line_failure(error: &io::Error) -> String {
    let text = error.to_string();
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    lines
        .iter()
        .rev()
        .find(|line| {
            line.contains("unsafe ")
                || line.contains("refused")
                || line.contains("panicked at")
                || line.contains("error:")
        })
        .or_else(|| lines.last())
        .map(|line| (*line).to_string())
        .unwrap_or_else(|| "starting the daemon failed".to_string())
}

fn failed(message: impl Into<String>) -> Ended {
    Ended::Refused(ConnectionState::Failed {
        message: message.into(),
    })
}

/// The daemon isn't the one S16 accepts. The window says only that; the log
/// says why. A refusal by the [`PeerCheck`] itself is logged by whoever made
/// the check.
fn refused(why: &str, path: &Path) -> Ended {
    eprintln!(
        "atrium: the daemon check failed: {why} ({})",
        path.display()
    );
    failed(unverified(path))
}

/// The [`PeerCheck`] didn't accept the peer. Only one that is proven to have
/// gone is tried again.
fn unchecked(error: CheckError) -> Ended {
    match error {
        CheckError::Gone => Ended::Unreachable,
        CheckError::Refused(path) => failed(unverified(&path)),
    }
}

struct Connection {
    reader: BufReader<OwnedReadHalf>,
    writer: OwnedWriteHalf,
    daemon_version: String,
    daemon_pid: u32,
}

pub(crate) async fn run(
    shared: Arc<Shared>,
    options: ClientOptions,
    check: PeerCheck,
    mut control: mpsc::UnboundedReceiver<Control>,
) {
    let mut attempt: u32 = 0;
    // Connections in a row that dropped before `SETTLED`.
    let mut early: u32 = 0;
    loop {
        attempt = attempt.saturating_add(1);
        shared.with_connection(|state| {
            state.set_connection(ConnectionState::Connecting { attempt });
        });
        let ended = tokio::select! {
            biased;
            message = request(&mut control, &shared) => match message {
                Some(Control::Reconnect(_)) => Ended::Retry,
                Some(Control::Shutdown) | None => Ended::Shutdown,
            },
            connection = connect(&options, &check, None, ANSWER_TIMEOUT) => match connection {
                Ok(connection) => {
                    attempt = 0;
                    let since = Instant::now();
                    let ended = session(&shared, connection, &mut control, &mut early).await;
                    if since.elapsed() >= SETTLED {
                        early = 0;
                    } else {
                        early = early.saturating_add(1);
                    }
                    ended
                }
                Err(ended) => ended,
            },
        };
        match ended {
            Ended::Shutdown => break,
            Ended::Retry => {
                attempt = 0;
                early = 0;
            }
            Ended::Lost => {
                shared.with_connection(|state| {
                    state.disconnected(ConnectionState::Connecting { attempt: 1 });
                });
                // After a working connection, or the first that dropped
                // early: at once. From the second early drop in a row the
                // daemon is accepting and dropping, and attempts are spaced.
                if early > 1 {
                    tokio::select! {
                        message = request(&mut control, &shared) => match message {
                            Some(Control::Reconnect(_)) => early = 0,
                            Some(Control::Shutdown) | None => break,
                        },
                        () = tokio::time::sleep(backoff(early)) => {}
                    }
                }
            }
            ended @ (Ended::Absent | Ended::Unreachable) => {
                let listened = matches!(ended, Ended::Unreachable);
                if starts(attempt)
                    && let Some(start) = options.start_daemon.clone()
                {
                    let failure = match tokio::task::spawn_blocking(move || start()).await {
                        Ok(Ok(())) => None,
                        Ok(Err(error)) => {
                            if is_transient_start_error(&error, listened, &options.socket).await {
                                None
                            } else {
                                Some(one_line_failure(&error))
                            }
                        }
                        Err(join_error) => {
                            Some(format!("starting the daemon failed: {join_error}"))
                        }
                    };
                    if let Some(message) = failure {
                        shared.with_connection(|s| {
                            s.disconnected(ConnectionState::Failed { message });
                        });
                        match request(&mut control, &shared).await {
                            Some(Control::Reconnect(_)) => {
                                attempt = 0;
                                early = 0;
                                continue;
                            }
                            Some(Control::Shutdown) | None => break,
                        }
                    }
                }
                tokio::select! {
                    message = request(&mut control, &shared) => match message {
                        Some(Control::Reconnect(_)) => {
                            attempt = 0;
                            early = 0;
                        }
                        Some(Control::Shutdown) | None => break,
                    },
                    () = tokio::time::sleep(backoff(attempt)) => {}
                }
            }
            Ended::Refused(state) => {
                shared.with_connection(|s| s.disconnected(state));
                match request(&mut control, &shared).await {
                    Some(Control::Reconnect(_)) => {
                        attempt = 0;
                        early = 0;
                    }
                    Some(Control::Shutdown) | None => break,
                }
            }
        }
    }
    shared.with_connection(|state| state.close());
}

/// Connects and shakes hands. `patience` is how long the daemon may take to
/// answer `Hello`: [`ANSWER_TIMEOUT`], or what a test leaves of it.
async fn connect(
    options: &ClientOptions,
    check: &PeerCheck,
    replace: Option<StopMode>,
    patience: Duration,
) -> Result<Connection, Ended> {
    match verify_socket(&options.socket) {
        Ok(()) => {}
        Err(SocketError::Missing) => return Err(Ended::Absent),
        Err(SocketError::Unsafe(why)) => {
            return Err(failed(format!(
                "the daemon's socket at {} isn't safe to use: {why}",
                options.socket.display()
            )));
        }
    }
    let stream = within(UnixStream::connect(&options.socket))
        .await
        .map_err(|e| match e.kind() {
            // Linux, when the listener's queue is full.
            io::ErrorKind::WouldBlock => Ended::Unreachable,
            _ => Ended::Absent,
        })?;
    // The checks above were on the path; this one is on the connection
    // itself, whatever the path named by the time it was made.
    same_user(stream.peer_cred().map(|peer| peer.uid()), options)?;
    let checked = if options.role == ClientRole::App {
        let peer = check(&stream).map_err(unchecked)?;
        // Only macOS's interim rule connects without a verified pid (S16).
        if !cfg!(target_os = "macos") && peer.pid.is_none() {
            return Err(refused("the check gave no pid", &peer.executable));
        }
        Some(peer)
    } else {
        None
    };
    let (reader, mut writer) = stream.into_split();
    let mut reader = BufReader::with_capacity(64 * 1024, reader);

    let hello = codec::encode(&ClientMessage::Hello {
        protocol_version: PROTOCOL_VERSION,
        client_name: options.name.clone(),
        role: options.role.clone(),
        replace,
    })
    .map_err(|_| failed("the client's name is too long for a frame"))?;
    within(writer.write_all(&hello))
        .await
        .map_err(|_| Ended::Unreachable)?;

    let answer = match within_limit(patience, codec::read_control(&mut reader)).await {
        Ok(payload) => payload,
        Err(e) if e.kind() == io::ErrorKind::InvalidData => {
            return Err(failed(format!("the daemon's handshake is invalid: {e}")));
        }
        // It closed or stalled before answering: it may be starting up or
        // shutting down.
        Err(_) => return Err(Ended::Unreachable),
    };
    if answer.len() > atrium_protocol::limits::MAX_RESPONSE_BYTES {
        return Err(failed("the daemon exceeded the handshake size limit"));
    }
    let response = serde_json::from_slice::<ServerMessage>(&answer);
    if let Some(peer) = checked
        && let Some(pid) = peer.pid
        && let Ok(
            ServerMessage::Welcome { daemon_pid, .. }
            | ServerMessage::Incompatible { daemon_pid, .. },
        ) = &response
    {
        if *daemon_pid != pid {
            return Err(refused(
                "its greeting names another process",
                &peer.executable,
            ));
        }
        // Waiting for the greeting can take seconds. Recheck the same
        // connected socket and lock before publishing authority or sending
        // subscriptions. A replacement Hello can itself release the lock.
        if replace.is_none() {
            let current = check(reader.get_ref().as_ref()).map_err(unchecked)?;
            if current.pid != Some(pid) || current.executable != peer.executable {
                return Err(refused(
                    "it changed while it was greeting",
                    &peer.executable,
                ));
            }
        }
    }
    match response {
        Ok(ServerMessage::Welcome {
            protocol_version,
            daemon_version,
            daemon_pid,
            role,
        }) => {
            if protocol_version != PROTOCOL_VERSION || role != options.role {
                return Err(failed(
                    "the daemon welcomed the client with another protocol version or role",
                ));
            }
            Ok(Connection {
                reader,
                writer,
                daemon_version,
                daemon_pid,
            })
        }
        // The right daemon, and full: the app gets in once a place frees.
        // Another version's daemon has to be replaced, full or not.
        Ok(ServerMessage::Incompatible {
            protocol_version,
            message,
            ..
        }) if options.role == ClientRole::App
            && protocol_version == PROTOCOL_VERSION
            && message == TOO_MANY_CLIENTS =>
        {
            Err(Ended::Unreachable)
        }
        Ok(ServerMessage::Incompatible {
            protocol_version,
            message,
            daemon_version,
            daemon_pid,
            running_turns,
        }) => Err(Ended::Refused(ConnectionState::Incompatible {
            protocol_version,
            message,
            daemon_version,
            daemon_pid,
            running_turns,
        })),
        Ok(_) => Err(failed("the daemon answered `Hello` with something else")),
        Err(e) => Err(failed(format!("the daemon's handshake is invalid: {e}"))),
    }
}

/// Whether the user the system names for the other end is this one.
///
/// macOS names nobody once the other end has closed (`ENOTCONN`). The socket
/// of a daemon that is exiting can still take a connection and close right
/// after it. That daemon has gone, like one that closes before it answers
/// `Hello`; nothing was sent to it.
fn same_user(peer: io::Result<u32>, options: &ClientOptions) -> Result<(), Ended> {
    match peer {
        Ok(uid) if uid == rustix::process::geteuid().as_raw() => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotConnected => Err(Ended::Unreachable),
        _ if options.role == ClientRole::App => {
            Err(refused("it isn't a process of this user", &options.socket))
        }
        Ok(_) => Err(failed(format!(
            "the process answering on {} belongs to another user",
            options.socket.display()
        ))),
        Err(e) => Err(failed(format!(
            "the process answering on {} can't be identified: {e}",
            options.socket.display()
        ))),
    }
}

/// A single fresh App handshake. Never enters a session, subscribes,
/// retries, or starts a process. The verifier must bind the fresh peer
/// to the original target before permitting the replacement Hello.
pub async fn replace_hello(
    options: &ClientOptions,
    check: PeerCheck,
    mode: StopMode,
    expected_protocol: u32,
    expected_pid: u32,
) -> Result<(), String> {
    if options.role != ClientRole::App
        || expected_protocol < 3
        || expected_protocol == PROTOCOL_VERSION
    {
        return Err("not an incompatible App connection".into());
    }
    match connect(options, &check, Some(mode), ANSWER_TIMEOUT).await {
        // A full daemon refuses without reading `Hello`: it wasn't asked to
        // stop.
        Err(Ended::Refused(ConnectionState::Incompatible {
            protocol_version,
            daemon_pid,
            message,
            ..
        })) if protocol_version == expected_protocol
            && daemon_pid == expected_pid
            && message != TOO_MANY_CLIENTS =>
        {
            Ok(())
        }
        Err(Ended::Refused(ConnectionState::Failed { message })) => Err(message),
        _ => Err(unverified(&options.socket)),
    }
}

async fn within<T>(io: impl Future<Output = io::Result<T>>) -> io::Result<T> {
    within_limit(IO_TIMEOUT, io).await
}

async fn within_limit<T>(
    limit: Duration,
    io: impl Future<Output = io::Result<T>>,
) -> io::Result<T> {
    tokio::time::timeout(limit, io)
        .await
        .unwrap_or_else(|_| Err(io::ErrorKind::TimedOut.into()))
}

/// Runs a connection until it ends.
async fn session(
    shared: &Arc<Shared>,
    connection: Connection,
    control: &mut mpsc::UnboundedReceiver<Control>,
    early: &mut u32,
) -> Ended {
    let Connection {
        reader,
        writer,
        daemon_version,
        daemon_pid,
    } = connection;
    let (frames, queue) = mpsc::unbounded_channel();
    let inputs = Arc::new(Inputs::default());
    shared.with_connection(|state| {
        state.streams.input = Some(inputs.clone());
        state.connected(frames, daemon_version, daemon_pid);
    });
    let mut read = tokio::spawn(read_loop(reader, shared.clone()));
    let mut write = tokio::spawn(write_loop(writer, queue, inputs));
    let mut reading = true;
    let ended = loop {
        tokio::select! {
            // A task that panicked counts as a lost connection.
            ended = &mut read => {
                reading = false;
                break ended.unwrap_or(Ended::Lost);
            }
            _ = &mut write => break Ended::Lost,
            message = request(control, shared) => match message {
                // Already connected. Being asked still clears the record
                // of early drops: the next reconnect is at once.
                Some(Control::Reconnect(_)) => *early = 0,
                Some(Control::Shutdown) | None => break Ended::Shutdown,
            },
        }
    };
    read.abort();
    write.abort();
    if reading {
        // The reader may be between parsing a message and applying it, and
        // an abort only lands where it next waits. It must be gone before
        // the state is told the connection ended: a message of this
        // connection applied after the next one subscribed would be taken
        // for one of the new replay.
        let _ = read.await;
    }
    ended
}

/// Reads frames into the state. The only reader of the socket, and never
/// cancelled between frames except with the connection.
async fn read_loop(mut reader: BufReader<OwnedReadHalf>, shared: Arc<Shared>) -> Ended {
    loop {
        let payload = match codec::read_frame(&mut reader).await {
            Ok(codec::Incoming::Control(payload)) => payload,
            Ok(codec::Incoming::Stream(id, bytes)) => {
                shared.with(|s| s.stream_event(id, crate::StreamEvent::Data(bytes)));
                continue;
            }
            Err(e) if e.kind() == io::ErrorKind::InvalidData => {
                return failed(format!("the daemon sent an invalid frame: {e}"));
            }
            Err(_) => return Ended::Lost,
        };
        let Ok(json) = String::from_utf8(payload) else {
            return failed("the daemon sent a frame that isn't UTF-8");
        };
        // Parsed outside the lock: a large event takes a while.
        let message = match serde_json::from_str::<ServerMessage>(&json) {
            Ok(message) => message,
            Err(e) => {
                return failed(format!(
                    "the daemon sent a message the client can't read: {e}"
                ));
            }
        };
        // M1 event frames can carry a 10 MiB stored event. All control
        // responses and updates must fit the smaller S14 bound.
        if json.len() > atrium_protocol::limits::MAX_RESPONSE_BYTES
            && !matches!(message, ServerMessage::Event { .. })
        {
            return failed("the daemon exceeded the control message size limit");
        }
        if let Err(violation) = shared.with(|state| state.on_message(message, Arc::from(json))) {
            return failed(format!("the daemon broke the protocol: {violation}"));
        }
    }
}

/// Writes queued frames. Ends when the queue closes (the state dropped the
/// connection) or a write fails or stalls.
async fn write_loop(
    mut writer: OwnedWriteHalf,
    mut queue: mpsc::UnboundedReceiver<Outbound>,
    inputs: Arc<Inputs>,
) {
    let mut controls = 0;
    loop {
        let input = async {
            loop {
                if let Some(frame) = inputs.pop(None) {
                    return frame;
                }
                inputs.ready.notified().await;
            }
        };
        let next = if controls >= 4
            && let Some(frame) = inputs.pop(None)
        {
            controls = 0;
            Outbound { frame, drain: None }
        } else {
            tokio::select! {
                biased;
                msg = queue.recv() => {
                    let Some(msg) = msg else {return};
                    controls = (controls + 1).min(4);
                    msg
                }
                frame = input => {
                    controls = 0;
                    Outbound {frame,drain:None}
                }
            }
        };
        // One deadline for the entire drain and control, even if the
        // socket makes slow progress. Other streams cannot delay a detach.
        if within(async {
            if let Some(drain) = next.drain {
                while let Some(frame) = inputs.pop(Some(&drain)) {
                    writer.write_all(&frame).await?;
                    controls = 1;
                }
            }
            writer.write_all(&next.frame).await
        })
        .await
        .is_err()
        {
            return;
        }
    }
}

enum SocketError {
    /// No socket (or no folder): the daemon isn't running.
    Missing,
    Unsafe(String),
}

/// The socket's folder must be a real directory, ours, closed to other
/// users, and the socket must be a socket of ours (`wire`, "Socket
/// security"). Otherwise something else could be answering.
fn verify_socket(socket: &Path) -> Result<(), SocketError> {
    let me = rustix::process::geteuid().as_raw();
    let stat = |path: &Path| match std::fs::symlink_metadata(path) {
        Ok(meta) => Ok(meta),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Err(SocketError::Missing),
        Err(e) => Err(SocketError::Unsafe(format!("{}: {e}", path.display()))),
    };
    let Some(folder) = socket.parent().filter(|p| !p.as_os_str().is_empty()) else {
        return Err(SocketError::Unsafe("the path has no folder".into()));
    };
    let meta = stat(folder)?;
    if !meta.file_type().is_dir() {
        return Err(SocketError::Unsafe(
            "its folder is a symlink or not a directory".into(),
        ));
    }
    if meta.uid() != me {
        return Err(SocketError::Unsafe(
            "its folder belongs to another user".into(),
        ));
    }
    if meta.mode() & 0o077 != 0 {
        return Err(SocketError::Unsafe(
            "its folder is open to other users".into(),
        ));
    }
    let meta = stat(socket)?;
    if !meta.file_type().is_socket() {
        return Err(SocketError::Unsafe("it is not a socket".into()));
    }
    if meta.uid() != me {
        return Err(SocketError::Unsafe("it belongs to another user".into()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn s14_input_gets_a_turn_after_four_ready_controls() {
        use tokio::io::AsyncReadExt;
        let (a, mut b) = UnixStream::pair().unwrap();
        let (_, writer) = a.into_split();
        let (queue, controls) = mpsc::unbounded_channel();
        let input = Arc::new(Inputs::default());
        for _ in 0..10 {
            queue
                .send(Outbound {
                    frame: vec![b'C'],
                    drain: None,
                })
                .unwrap();
        }
        for id in 1..=2 {
            input
                .push(id, &atrium_protocol::terminal::TerminalId("a".into()), b"S")
                .unwrap();
        }
        let task = tokio::spawn(write_loop(writer, controls, input));
        let mut bytes = [0; 30];
        within(b.read_exact(&mut bytes)).await.unwrap();
        task.abort();
        assert_eq!(
            bytes.to_vec(),
            [
                b"CCCC".to_vec(),
                codec::stream(1, b"S"),
                b"CCCC".to_vec(),
                codec::stream(2, b"S"),
                b"CC".to_vec()
            ]
            .concat()
        );
    }

    fn options(role: ClientRole) -> ClientOptions {
        ClientOptions {
            socket: "/run/atriumd.sock".into(),
            name: "test".into(),
            role,
            start_daemon: None,
        }
    }

    /// `None` when the peer is accepted or gone; the message when refused.
    fn refusal(answer: Result<(), Ended>) -> Option<String> {
        match answer {
            Err(Ended::Refused(ConnectionState::Failed { message })) => Some(message),
            _ => None,
        }
    }

    #[test]
    fn only_a_peer_that_closed_is_tried_again() {
        let me = rustix::process::geteuid().as_raw();
        let closed = || io::Error::from_raw_os_error(rustix::io::Errno::NOTCONN.raw_os_error());
        let other = || io::Error::from_raw_os_error(rustix::io::Errno::INVAL.raw_os_error());
        for (role, stranger, unknown) in [
            (
                ClientRole::App,
                unverified(Path::new("/run/atriumd.sock")),
                unverified(Path::new("/run/atriumd.sock")),
            ),
            (
                ClientRole::Dev,
                "the process answering on /run/atriumd.sock belongs to another user".into(),
                format!(
                    "the process answering on /run/atriumd.sock can't be identified: {}",
                    other()
                ),
            ),
        ] {
            let options = options(role);
            assert!(same_user(Ok(me), &options).is_ok());
            assert_eq!(
                refusal(same_user(Ok(me.wrapping_add(1)), &options)),
                Some(stranger)
            );
            assert_eq!(refusal(same_user(Err(other()), &options)), Some(unknown));
            assert!(matches!(
                same_user(Err(closed()), &options),
                Err(Ended::Unreachable)
            ));
        }
    }

    /// Linux still names a peer that closed; the handshake then finds that it
    /// is gone. macOS names nobody.
    #[tokio::test]
    async fn a_closed_connection_is_never_refused() {
        let folder = tempfile::tempdir_in("/tmp").unwrap();
        let socket = folder.path().join("sock");
        let listener = tokio::net::UnixListener::bind(&socket).unwrap();
        let stream = UnixStream::connect(&socket).await.unwrap();
        drop(listener.accept().await.unwrap());
        let peer = stream.peer_cred().map(|peer| peer.uid());
        #[cfg(target_os = "macos")]
        assert_eq!(
            peer.as_ref().unwrap_err().raw_os_error(),
            Some(rustix::io::Errno::NOTCONN.raw_os_error())
        );
        let answer = same_user(peer, &options(ClientRole::App));
        #[cfg(target_os = "macos")]
        assert!(matches!(answer, Err(Ended::Unreachable)));
        #[cfg(target_os = "linux")]
        assert!(answer.is_ok());
    }

    /// The daemon's `APP_PLACE_WAIT`, read from its source: the client doesn't
    /// depend on the daemon, and the two must not drift apart unnoticed.
    fn app_place_wait() -> Duration {
        let more = include_str!("../../atrium-daemon/src/server.rs")
            .split_once(
                "const APP_PLACE_WAIT: Duration = HELLO_TIMEOUT.saturating_add(Duration::from_secs(",
            )
            .and_then(|(_, rest)| rest.split_once("));"))
            .and_then(|(seconds, _)| seconds.parse().ok())
            .expect("APP_PLACE_WAIT is written another way: read it here, and keep ANSWER_TIMEOUT above it");
        HELLO_TIMEOUT + Duration::from_secs(more)
    }

    #[test]
    fn the_client_waits_longer_than_a_full_daemon_lets_the_app_wait() {
        let margin = Duration::from_secs(1);
        assert!(
            ANSWER_TIMEOUT >= app_place_wait() + margin,
            "the client waits {ANSWER_TIMEOUT:?}, the daemon {:?}",
            app_place_wait()
        );
    }

    /// The protocol crate has the message only in a comment.
    #[test]
    fn the_message_of_a_full_daemon_is_the_one_the_protocol_fixes() {
        assert!(
            include_str!("../../atrium-protocol/src/limits.rs").contains(&format!(
                "`Incompatible {{ message: \"{TOO_MANY_CLIENTS}\" }}`"
            ))
        );
    }

    /// A listening daemon and the app's options for it.
    fn daemon() -> (tempfile::TempDir, tokio::net::UnixListener, ClientOptions) {
        use std::os::unix::fs::PermissionsExt;
        let folder = tempfile::tempdir_in("/tmp").unwrap();
        std::fs::set_permissions(folder.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let socket = folder.path().join("sock");
        let listener = tokio::net::UnixListener::bind(&socket).unwrap();
        let options = ClientOptions {
            socket,
            ..options(ClientRole::App)
        };
        (folder, listener, options)
    }

    fn passes() -> PeerCheck {
        Arc::new(|_| {
            Ok(crate::CheckedPeer {
                pid: Some(42),
                executable: "/safe/atriumd".into(),
            })
        })
    }

    /// The longest wait the daemon allows, without the seconds: the app has
    /// only what is left of its limit after them. That is nothing if the
    /// limit is too short, however fast or slow the machine is.
    #[tokio::test]
    async fn the_app_gets_the_place_of_a_silent_connection_on_its_first_try() {
        use atrium_protocol::limits::MAX_CONNECTIONS;
        let (_folder, listener, options) = daemon();
        let places = Arc::new(tokio::sync::Semaphore::new(MAX_CONNECTIONS));
        let mut silent = Vec::new();
        for _ in 0..MAX_CONNECTIONS {
            let client = UnixStream::connect(&options.socket).await.unwrap();
            let (stream, _) = listener.accept().await.unwrap();
            let place = places.clone().try_acquire_owned().unwrap();
            silent.push((client, stream, place));
        }
        let full_daemon = async {
            let (mut app, _) = listener.accept().await.unwrap();
            assert!(places.try_acquire().is_err(), "every place is taken");
            // `Hello` is there, so the app waits for its answer. A limit that
            // is already over ends before this does.
            app.readable().await.unwrap();
            tokio::time::sleep(Duration::from_millis(50)).await;
            // The silent connections reach `HELLO_TIMEOUT`.
            drop(silent);
            let _place = places.acquire().await.unwrap();
            codec::read_control(&mut app).await.unwrap();
            let welcome = serde_json::to_vec(&ServerMessage::Welcome {
                protocol_version: PROTOCOL_VERSION,
                daemon_version: "0.1.0".into(),
                daemon_pid: 42,
                role: ClientRole::App,
            })
            .unwrap();
            let mut frame = (welcome.len() as u32 + 1).to_be_bytes().to_vec();
            frame.push(0);
            frame.extend_from_slice(&welcome);
            // Fails when the app has given up, which is asserted below.
            let _ = app.write_all(&frame).await;
        };
        let left = ANSWER_TIMEOUT.saturating_sub(app_place_wait());
        let check = passes();
        let (connection, ()) = tokio::join!(connect(&options, &check, None, left), full_daemon);
        assert!(connection.is_ok(), "the app gave up before its place freed");
    }

    /// `run` then does what it does whenever a daemon is unreachable.
    #[tokio::test]
    async fn a_daemon_that_never_answers_is_given_up_when_the_wait_is_over() {
        let (_folder, listener, options) = daemon();
        let patience = Duration::from_millis(100);
        let check = passes();
        // Far from both, so that a wait of `IO_TIMEOUT` is cut off here.
        let cut_off = IO_TIMEOUT / 2;
        let started = Instant::now();
        // `join!` keeps the accepted connection open until both are done.
        let (connection, _app) = tokio::join!(
            tokio::time::timeout(cut_off, connect(&options, &check, None, patience)),
            listener.accept()
        );
        assert!(matches!(
            connection.expect("no other limit applies"),
            Err(Ended::Unreachable)
        ));
        assert!(started.elapsed() >= patience);
    }

    /// The first start may meet the lock of a daemon that is ending. The next
    /// ones come soon, and never one right after another.
    #[test]
    fn the_start_hook_runs_again_soon_and_ever_later() {
        let mut waited = Duration::ZERO;
        let mut starting = Vec::new();
        for attempt in 1..=61 {
            if starts(attempt) {
                starting.push((attempt, waited.as_millis()));
            }
            waited += backoff(attempt);
        }
        assert_eq!(
            starting,
            [
                (1, 0),
                (5, 750),
                (7, 2_550),
                (11, 6_550),
                (21, 16_550),
                (41, 36_550),
                (61, 56_550),
            ]
        );
    }

    #[test]
    fn one_line_failure_picks_relevant_single_line() {
        let multi = io::Error::other(
            "starting atriumd\nunsafe runtime directory /tmp/x: permissions 0755, expected 0700\nsome trailing noise",
        );
        assert_eq!(
            one_line_failure(&multi),
            "unsafe runtime directory /tmp/x: permissions 0755, expected 0700"
        );

        let panic_tail = io::Error::other(
            "thread 'main' panicked at src/main.rs:10:5:\nnote: run with `RUST_BACKTRACE=1` environment variable to display a backtrace",
        );
        assert_eq!(
            one_line_failure(&panic_tail),
            "thread 'main' panicked at src/main.rs:10:5:"
        );

        let plain = io::Error::other("line one\nline two\n");
        assert_eq!(one_line_failure(&plain), "line two");
    }
}
