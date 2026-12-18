//! S16 replacement. The original connection owns the authority to stop
//! an M1 daemon. Newer daemons stop themselves on a fresh App connection.
use std::fs::{File, OpenOptions, TryLockError};
use std::io::{self, Read};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use atrium_client::{CheckedPeer, ClientOptions, ConnectionState, PeerCheck, unverified};
use atrium_host::peer::{self, DaemonInstall, PeerError, VerifiedDaemon};
use atrium_host::supervise::ProcessIdentity;
use atrium_protocol::wire::StopMode;
use tokio::net::UnixStream;

const MAX_LOCK_BYTES: u64 = 8192;

fn read_lock(path: &Path) -> io::Result<(File, ProcessIdentity)> {
    use rustix::fs::OFlags;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32)
        .open(path)?;
    if !file.metadata()?.is_file() || !matches!(file.try_lock(), Err(TryLockError::WouldBlock)) {
        return Err(io::Error::other("expected a held daemon lock"));
    }
    let mut bytes = Vec::new();
    (&file).take(MAX_LOCK_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_LOCK_BYTES {
        return Err(io::Error::other("oversized lock"));
    }
    let id = serde_json::from_slice(&bytes)?;
    Ok((file, id))
}

/// The sole exception to verification, removed with the macOS interim rule.
pub fn interim(error: &PeerError) -> bool {
    cfg!(target_os = "macos")
        && !peer::daemon_check_active()
        && matches!(error, PeerError::Unsupported)
}

pub(crate) struct Upgrade {
    options: ClientOptions,
    install: DaemonInstall,
    lock: PathBuf,
    pin: Mutex<Option<Arc<VerifiedDaemon>>>,
}

impl Upgrade {
    pub fn new(options: ClientOptions, lock: PathBuf, install: DaemonInstall) -> Arc<Self> {
        Arc::new(Self {
            options,
            lock,
            install,
            pin: Mutex::new(None),
        })
    }

    fn path(&self) -> PathBuf {
        match &self.install {
            DaemonInstall::Dev { dir } => dir.join("atriumd"),
            DaemonInstall::Stable { root } => root.clone(),
        }
    }

    fn verify(&self, stream: &UnixStream) -> Result<Option<VerifiedDaemon>, PathBuf> {
        match peer::verify_daemon_peer(stream, &self.install) {
            Ok(peer) => {
                let (_, recorded) = read_lock(&self.lock).map_err(|_| peer.executable.clone())?;
                if recorded != peer.identity {
                    return Err(peer.executable);
                }
                Ok(Some(peer))
            }
            Err(error) if interim(&error) && matches!(self.install, DaemonInstall::Dev { .. }) => {
                Ok(None)
            }
            Err(_) => Err(self.path()),
        }
    }

    pub fn checker(self: &Arc<Self>) -> PeerCheck {
        let this = self.clone();
        Arc::new(move |stream| {
            let pin = this.verify(stream)?;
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

    pub async fn replace(
        self: &Arc<Self>,
        client: &atrium_client::Client,
        mode: StopMode,
    ) -> Result<(), String> {
        // The connection task publishes Connecting before updating the pin.
        // Read the refusal while holding the same lock to capture its pin.
        let (pin, state) = {
            let guard = self.pin.lock().unwrap_or_else(PoisonError::into_inner);
            let state = client.connection().borrow().clone();
            (guard.clone(), state)
        };
        let ConnectionState::Incompatible {
            protocol_version,
            daemon_pid,
            ..
        } = state
        else {
            return Err("the daemon is not an older one".into());
        };
        let path = pin
            .as_ref()
            .map_or_else(|| self.path(), |p| p.executable.clone());
        let refused = || unverified(&path);
        #[cfg(target_os = "macos")]
        if protocol_version == 2 {
            let name = read_lock(&self.lock)
                .ok()
                .map(|(_, id)| id)
                .filter(|id| id.pid == daemon_pid)
                .map_or_else(|| path.clone(), |id| id.executable);
            return Err(format!(
                "Please quit the older Atrium daemon (pid {daemon_pid}, {})",
                name.display()
            ));
        }
        let (lock, recorded) = read_lock(&self.lock).map_err(|_| refused())?;
        if recorded.pid != daemon_pid
            || pin
                .as_ref()
                .map_or(peer::daemon_check_active(), |p| p.identity != recorded)
        {
            return Err(refused());
        }
        match protocol_version {
            #[cfg(target_os = "linux")]
            2 if matches!(self.install, DaemonInstall::Dev { .. }) => {
                use rustix::process::Signal;
                let signal = match mode {
                    StopMode::WhenIdle => Signal::TERM,
                    StopMode::Now => Signal::INT,
                };
                pin.as_ref()
                    .ok_or_else(refused)?
                    .signal(signal.as_raw())
                    .map_err(|_| refused())?;
            }
            version if version >= 3 && version != atrium_protocol::PROTOCOL_VERSION => {
                let this = self.clone();
                let check: PeerCheck = Arc::new(move |stream| {
                    let fresh = this.verify(stream)?;
                    match (&pin, fresh) {
                        (Some(original), Some(next)) if original.identity == next.identity => {
                            #[cfg(target_os = "linux")]
                            original
                                .signal(0)
                                .map_err(|_| original.executable.clone())?;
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
                        _ => Err(this.path()),
                    }
                });
                atrium_client::replace_hello(&self.options, check, mode, version, daemon_pid)
                    .await?;
            }
            _ => return Err(refused()),
        }
        // Poll the descriptor we corroborated, never a reopened path.
        tokio::time::timeout(Duration::from_secs(45), async {
            loop {
                match lock.try_lock() {
                    Ok(()) => return Ok(()),
                    Err(TryLockError::WouldBlock) => {
                        tokio::time::sleep(Duration::from_millis(25)).await
                    }
                    Err(TryLockError::Error(e)) => return Err(e.to_string()),
                }
            }
        })
        .await
        .map_err(|_| "the older daemon is still running".to_string())?
    }
}

#[cfg(test)]
mod tests {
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

    #[test]
    fn a_lock_file_that_is_missing_unreadable_or_a_link_is_refused() {
        let folder = tempfile::tempdir().unwrap();
        let lock = folder.path().join("daemon.lock");
        assert!(read_lock(&lock).is_err());
        let held = File::create(&lock).unwrap();
        held.try_lock().unwrap();
        std::fs::write(&lock, b"not json").unwrap();
        assert!(read_lock(&lock).is_err());
        let identity = atrium_host::supervise::identify(std::process::id())
            .unwrap()
            .unwrap();
        std::fs::write(&lock, serde_json::to_vec(&identity).unwrap()).unwrap();
        assert_eq!(read_lock(&lock).unwrap().1, identity);
        let link = folder.path().join("link");
        std::os::unix::fs::symlink(&lock, &link).unwrap();
        assert!(read_lock(&link).is_err());
        drop(held);
        assert!(read_lock(&lock).is_err());
    }
}
