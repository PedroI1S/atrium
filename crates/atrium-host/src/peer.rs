//! Peer verification for the daemon socket (contract §4, D-045).
//!
//! `App` authority is granted only when the connecting process is the Atrium
//! app. [`verify_app_connection`] checks that at `Hello`, and pins the process
//! (audit token on macOS, pidfd on Linux) so pid reuse can't swap it. On macOS
//! it also checks that the app holds the connection, and
//! [`VerifiedApp::still_holds`] checks that again for each later message. On
//! Linux that is a stated limit (D-P014).
//!
//! Platform minimums:
//! - **macOS 11+**: requires `LOCAL_PEERTOKEN`, `SecCodeCopyGuestWithAttributes`
//!   (`kSecGuestAttributeAudit`), and macOS 11+ linker-emitted ad-hoc code
//!   directory hashes for unsigned development binaries (`MacUnsigned`).
//! - **Linux 6.5+**: requires `SO_PEERPIDFD` to pin the peer process without
//!   `pidfd_open` PID-reuse races.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// What the daemon accepts as "the app".
///
/// - Release builds will compile it in once M8 packaging does (D-200; until
///   then a release daemon knows no app identity): `MacSigned` with the designated
///   requirement, or `Linux` with the packaged app path and `dev_ino: None`
///   (the daemon checks at runtime that the file and its folders are owned
///   by root and not writable by the user, so a same-user process can't
///   replace it). The data folder can't change it.
/// - Development builds read `Paths::app_identity` (mode 0600, owner checked),
///   written by the dev app at start. That file is as strong as the user's
///   own account, which is the documented same-UID limit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AppIdentity {
    /// macOS, signed build: the designated requirement (bundle id + team id).
    MacSigned { requirement: String },
    /// macOS, unsigned development build: executable path + cdhash.
    MacUnsigned { executable: PathBuf, cdhash: String },
    /// Linux: the installed binary by path. `dev_ino` (device, inode) is
    /// set only in development identities; release builds can't know it.
    Linux {
        executable: PathBuf,
        dev_ino: Option<(u64, u64)>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerInfo {
    pub pid: u32,
    pub uid: u32,
    pub executable: PathBuf,
}

#[derive(Debug, thiserror::Error)]
pub enum PeerError {
    #[error("peer is another user (uid {0})")]
    OtherUser(u32),
    #[error("peer is not the Atrium app: {0}")]
    NotApp(String),
    #[error("peer couldn't be inspected: {0}")]
    Inspect(String),
    /// [`verify_daemon_peer`] on macOS while [`MACOS_DAEMON_CHECK`] is `false`
    /// (contract S16's interim rule). A failure anywhere else.
    #[error("this system can't verify the daemon yet")]
    Unsupported,
    /// Only from `VerifiedDaemon::after_reply` on macOS: the system names no
    /// peer any more (`ENOTCONN`). A failed check like the others; the window
    /// adds a sentence (contract S16, T3).
    #[error("the peer closed the connection before it could be checked again")]
    Closed,
}

/// Verifies the peer of a connected unix socket against `expected`. Any
/// failure is an error; there is no partial success. The uid is checked
/// first.
/// - macOS: `LOCAL_PEERTOKEN` → `SecCodeCopyGuestWithAttributes`
///   (`kSecGuestAttributeAudit`); signed: `SecCodeCheckValidity` against the
///   requirement; unsigned: validates dynamic code with `SecCodeCheckValidity`
///   and compares the running process's cdhash (`kSecCodeInfoUnique` via
///   `SecCodeCopySigningInformation` with `kSecCSDynamicInformation`), never a
///   hash of the file on disk.
/// - Linux: `SO_PEERCRED`, then the peer's pidfd from `SO_PEERPIDFD`
///   (kernel 6.5+; without it, App authority is refused: no `pidfd_open`
///   fallback, which would race with pid reuse). `stat` `/proc/<pid>/exe`:
///   it must be `executable` (and match `dev_ino` when set; otherwise the
///   ownership check above), then `pidfd_send_signal(pidfd, 0)` must still
///   succeed, proving the process inspected is the one connected.
pub fn verify_app_peer(
    stream: &tokio::net::UnixStream,
    expected: &AppIdentity,
) -> Result<PeerInfo, PeerError> {
    let my_uid = crate::current_euid();
    let ucred = stream
        .peer_cred()
        .map_err(|e| PeerError::Inspect(format!("peer_cred failed: {e}")))?;
    if ucred.uid() != my_uid {
        return Err(PeerError::OtherUser(ucred.uid()));
    }
    platform::verify_peer(stream, my_uid, ucred.pid(), expected).map(|(peer, _)| peer)
}

/// The app, verified on one connection, kept for that connection.
///
/// On macOS the kernel names the process that last used the app's end, and
/// says so when it is asked. [`verify_app_peer`] therefore shows which
/// process that is, not that it holds the connection: a stranger can leave
/// the connection to a child, or send its commands at once, and then become
/// the app by `exec` (contract §4, rev 3.2). On Linux that stays a limit
/// (D-P014), and the two checks here add nothing.
#[derive(Debug)]
pub struct VerifiedApp {
    pub peer: PeerInfo,
    #[cfg(target_os = "macos")]
    pin: platform::Pin,
}

/// [`verify_app_peer`] for a connection that said `Hello { role: App }`, to
/// be called once `Hello` is read whole and before `Welcome` is written. On
/// macOS it also refuses a connection on which more already waits, or which
/// is one of the app's standard streams.
pub fn verify_app_connection(
    stream: &tokio::net::UnixStream,
    expected: &AppIdentity,
) -> Result<VerifiedApp, PeerError> {
    let my_uid = crate::current_euid();
    let ucred = stream
        .peer_cred()
        .map_err(|e| PeerError::Inspect(format!("peer_cred failed: {e}")))?;
    if ucred.uid() != my_uid {
        return Err(PeerError::OtherUser(ucred.uid()));
    }
    let (peer, _pin) = platform::verify_peer(stream, my_uid, ucred.pid(), expected)?;
    #[cfg(target_os = "macos")]
    platform::before_welcome(stream, peer.pid, &_pin)?;
    Ok(VerifiedApp {
        peer,
        #[cfg(target_os = "macos")]
        pin: _pin,
    })
}

impl VerifiedApp {
    /// Whether the app is still the last process that used its end. To be
    /// called once a message is read whole, before anything in it is acted
    /// on. An app that closed the connection can't be named any more, and
    /// that is an error too.
    pub fn still_holds(&self, stream: &tokio::net::UnixStream) -> Result<(), PeerError> {
        #[cfg(target_os = "macos")]
        return platform::same_user(stream, &self.pin);
        #[cfg(not(target_os = "macos"))]
        {
            let _ = stream;
            Ok(())
        }
    }
}

/// The identity of the running executable, for the app to write at install.
pub fn current_app_identity() -> std::io::Result<AppIdentity> {
    platform::current_identity()
}

// ---------------------------------------------------------------------------
// The app checks its daemon (M2 stage 1 contract `m2-stage1.md` §3.5, S16).
// Declarations are the contract's; bodies (and private fields) are M2S1-09's.
// ---------------------------------------------------------------------------

/// Whether [`verify_daemon_peer`] checks the daemon on Linux. M2S1-09 sets it.
/// `scripts/install-stable` reads this line at the commit it installs (S17):
/// keep it on one line, in this form.
pub const LINUX_DAEMON_CHECK: bool = true;
/// The same for macOS. M2S1-18 sets it; until then S16's interim rule applies
/// (D-245).
pub const MACOS_DAEMON_CHECK: bool = false;

/// Whether this system's app checks its daemon (S16).
pub const fn daemon_check_active() -> bool {
    if cfg!(target_os = "macos") {
        MACOS_DAEMON_CHECK
    } else {
        LINUX_DAEMON_CHECK
    }
}

/// Where this app's own daemon must live (S16, S17).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DaemonInstall {
    /// Development: `<dir>/atriumd`, `dir` being the app executable's folder.
    Dev { dir: PathBuf },
    /// Stable: `<root>/<40-hex commit>/…/atriumd`, `root` holding
    /// `.atrium-install-root`.
    Stable { root: PathBuf },
}

/// A daemon peer verified through the connection's pin (pidfd on Linux,
/// audit token on macOS), kept for the connection.
#[derive(Debug)]
pub struct VerifiedDaemon {
    pub pid: u32,
    pub executable: PathBuf,
    pub identity: crate::supervise::ProcessIdentity,
    #[allow(dead_code)]
    pin: DaemonPin,
}

/// The pidfd (Linux) or audit token (macOS). M2S1-09 defines it.
#[derive(Debug)]
struct DaemonPin {
    #[cfg(target_os = "linux")]
    pidfd: std::os::fd::OwnedFd,
}

#[cfg(target_os = "linux")]
impl VerifiedDaemon {
    /// `pidfd_send_signal` only; `ESRCH` once it has exited. There is no
    /// macOS signal (S16).
    pub fn signal(&self, sig: i32) -> std::io::Result<()> {
        use std::os::fd::AsRawFd;
        // SAFETY: the peer pidfd remains owned throughout this syscall.
        // With flags zero the kernel supplies the signal information.
        let rc = unsafe {
            libc::syscall(
                libc::SYS_pidfd_send_signal,
                self.pin.pidfd.as_raw_fd(),
                sig,
                std::ptr::null::<libc::c_void>(),
                0u32,
            )
        };
        if rc == 0 {
            Ok(())
        } else {
            Err(std::io::Error::last_os_error())
        }
    }
}

/// What [`VerifiedDaemon::before_hello`] found (S16, step 7).
#[cfg(target_os = "macos")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BeforeHello {
    /// Nothing waits, and none of the process's standard streams is the
    /// connection. `Hello` may be sent, at once.
    Ready,
    /// The peer closed first, and nothing waits: the daemon is unreachable,
    /// which says nothing about its identity.
    Closed,
}

/// S16, step 7: the handshake must come from the verified process. The kernel
/// makes the audit token when it is asked, for the process that last used the
/// daemon's end, so [`verify_daemon_peer`] alone doesn't show who holds the
/// connection.
///
/// Both together show that the same program of the same process was the last to
/// use the daemon's end, before and after. They don't show that nobody else
/// has a copy of the connection (S16, "What stays open").
#[cfg(target_os = "macos")]
impl VerifiedDaemon {
    /// The last thing before `Hello` is written, with no wait in between and
    /// nothing read from `stream` yet. First the process's descriptors 0, 1
    /// and 2, then the look at what waits: a reply that somebody queues while
    /// the descriptors are read is still seen.
    pub fn before_hello(&self, stream: &tokio::net::UnixStream) -> Result<BeforeHello, PeerError> {
        let _ = (stream, &self.pin);
        unimplemented!("M2S1-18")
    }

    /// Once the first frame is read whole from the same `stream`, before it is
    /// parsed or used in any other way. Every error is a failure,
    /// [`PeerError::Closed`] (`ENOTCONN`) included.
    pub fn after_reply(&self, stream: &tokio::net::UnixStream) -> Result<(), PeerError> {
        let _ = (stream, &self.pin);
        unimplemented!("M2S1-18")
    }

    /// Whether `other` is the same process, with no `exec` in between: the
    /// audit tokens are equal. `identity` doesn't show an `exec` of the same
    /// file. For a replacement, which uses a fresh connection (S16).
    pub fn is_same_process(&self, other: &VerifiedDaemon) -> bool {
        let _ = (&self.pin, &other.pin);
        unimplemented!("M2S1-18")
    }
}

/// S16: pins the connected process exactly as [`verify_app_peer`] does, then
/// checks the executable path's shape, its folders and the executable itself
/// through the pin. Any failure is an error. On macOS it answers
/// [`PeerError::Unsupported`] while [`MACOS_DAEMON_CHECK`] is `false`.
pub fn verify_daemon_peer(
    stream: &tokio::net::UnixStream,
    install: &DaemonInstall,
) -> Result<VerifiedDaemon, PeerError> {
    #[cfg(target_os = "macos")]
    {
        let _ = (stream, install);
        Err(PeerError::Unsupported)
    }
    #[cfg(target_os = "linux")]
    {
        platform::verify_daemon(stream, install)
    }
}

/// This app's own daemon, both parts from one look at the app's own path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnDaemon {
    /// What [`verify_daemon_peer`] checks against.
    pub install: DaemonInstall,
    /// `atriumd` next to the app's file, in every kind of install: the daemon
    /// that this app starts.
    pub executable: PathBuf,
}

/// The app calls this once, when it starts, and keeps the answer (S16). On
/// macOS the app's own path is the one `proc_pidpath` gives for its pid, which
/// isn't always `realpath`'s; on Linux it is the canonical one.
pub fn own_daemon() -> std::io::Result<OwnDaemon> {
    unimplemented!("M2S1-18")
}

/// This app's own install, from its executable's canonical path. M2S1-18
/// replaces it by [`own_daemon`].
pub fn own_install() -> std::io::Result<DaemonInstall> {
    let exe = std::env::current_exe()?.canonicalize()?;
    install_for(&exe)
}

fn commit_folder(dir: &std::path::Path) -> bool {
    dir.file_name().is_some_and(|name| {
        let bytes = name.as_encoded_bytes();
        bytes.len() == 40 && bytes.iter().all(u8::is_ascii_hexdigit)
    })
}

fn install_for(exe: &std::path::Path) -> std::io::Result<DaemonInstall> {
    let dir = exe
        .parent()
        .ok_or_else(|| std::io::Error::other("no executable directory"))?;
    #[cfg(target_os = "linux")]
    let version = Some(dir);
    #[cfg(target_os = "macos")]
    let version = dir
        .ends_with("Atrium.app/Contents/MacOS")
        .then(|| dir.ancestors().nth(3))
        .flatten();
    if let Some(version) = version
        && let Some(root) = version.parent()
    {
        match root.join(".atrium-install-root").symlink_metadata() {
            Ok(meta) if meta.is_file() && commit_folder(version) => {
                return Ok(DaemonInstall::Stable {
                    root: root.to_owned(),
                });
            }
            Ok(_) => return Err(std::io::Error::other("invalid stable installation")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    Ok(DaemonInstall::Dev {
        dir: dir.to_owned(),
    })
}

#[cfg(target_os = "macos")]
mod platform {
    use std::ffi::OsStr;
    use std::io;
    use std::os::fd::{AsFd, AsRawFd, BorrowedFd};
    use std::os::unix::ffi::OsStrExt;
    use std::path::PathBuf;
    use std::ptr;

    use super::{AppIdentity, PeerError, PeerInfo};

    type CFTypeRef = *const libc::c_void;
    type CFTypeID = usize;
    type CFAllocatorRef = *const libc::c_void;
    type CFDataRef = *const libc::c_void;
    type CFDictionaryRef = *const libc::c_void;
    type CFStringRef = *const libc::c_void;
    type CFURLRef = *const libc::c_void;
    type CFIndex = isize;
    type CFStringEncoding = u32;
    type Boolean = u8;
    type OSStatus = i32;
    type SecCSFlags = u32;
    type SecCodeRef = *const libc::c_void;
    type SecStaticCodeRef = *const libc::c_void;
    type SecRequirementRef = *const libc::c_void;

    const K_CF_STRING_ENCODING_UTF8: CFStringEncoding = 0x0800_0100;
    const K_SEC_CS_DEFAULT_FLAGS: SecCSFlags = 0;
    const K_SEC_CS_DYNAMIC_INFORMATION: SecCSFlags = 1 << 3;
    const ERR_SEC_SUCCESS: OSStatus = 0;
    const ERR_SEC_CS_UNSIGNED: OSStatus = -67062;

    #[repr(C)]
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    struct AuditToken {
        val: [u32; 8],
    }

    /// The whole token that the app was verified by.
    #[derive(Debug)]
    pub(super) struct Pin(AuditToken);

    /// The start of `struct socket_fdinfo` (`<sys/proc_info.h>`), up to the
    /// Unix socket's `unsi_conn_so`. The asserts hold the layout that a C
    /// program built against the SDK prints.
    #[repr(C)]
    struct SocketFdInfo {
        file_and_stat: [u64; 20],
        /// The kernel's name for this socket, the same for every copy of it.
        soi_so: u64,
        /// `soi_pcb` to the second `sockbuf_info`, which the check ignores.
        middle: [u64; 11],
        soi_kind: i32,
        rfu_1: u32,
        /// The name of the socket this one is connected to; 0 without one.
        unsi_conn_so: u64,
        rest: [u64; 65],
    }

    const PROC_PIDFDSOCKETINFO: libc::c_int = 3;
    const SOCKINFO_UN: i32 = 3;
    const _: () = assert!(size_of::<SocketFdInfo>() == 792);
    const _: () = assert!(std::mem::offset_of!(SocketFdInfo, soi_so) == 160);
    const _: () = assert!(std::mem::offset_of!(SocketFdInfo, soi_kind) == 256);
    const _: () = assert!(std::mem::offset_of!(SocketFdInfo, unsi_conn_so) == 264);

    #[repr(C)]
    struct CFDictionaryKeyCallBacks {
        version: CFIndex,
        retain: *const libc::c_void,
        release: *const libc::c_void,
        copy_description: *const libc::c_void,
        equal: *const libc::c_void,
        hash: *const libc::c_void,
    }

    #[repr(C)]
    struct CFDictionaryValueCallBacks {
        version: CFIndex,
        retain: *const libc::c_void,
        release: *const libc::c_void,
        copy_description: *const libc::c_void,
        equal: *const libc::c_void,
    }

    // SAFETY: Declarations match `<bsm/libbsm.h>` on macOS (`audit_token_t` is
    // `unsigned int val[8]`, passed by value on Darwin ABI).
    #[link(name = "bsm")]
    unsafe extern "C" {
        fn audit_token_to_euid(atoken: AuditToken) -> libc::uid_t;
        fn audit_token_to_pid(atoken: AuditToken) -> libc::pid_t;
    }

    // SAFETY: Declarations match Apple's `<CoreFoundation/CoreFoundation.h>` on
    // LP64 macOS (`CFTypeID` = `unsigned long`, `CFIndex` = `long`,
    // `Boolean` = `unsigned char`).
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        static kCFTypeDictionaryKeyCallBacks: CFDictionaryKeyCallBacks;
        static kCFTypeDictionaryValueCallBacks: CFDictionaryValueCallBacks;

        fn CFRelease(cf: CFTypeRef);
        fn CFGetTypeID(cf: CFTypeRef) -> CFTypeID;
        fn CFDataGetTypeID() -> CFTypeID;
        fn CFURLGetTypeID() -> CFTypeID;
        fn CFDataCreate(allocator: CFAllocatorRef, bytes: *const u8, length: CFIndex) -> CFDataRef;
        fn CFDataGetBytePtr(the_data: CFDataRef) -> *const u8;
        fn CFDataGetLength(the_data: CFDataRef) -> CFIndex;
        fn CFDictionaryCreate(
            allocator: CFAllocatorRef,
            keys: *const *const libc::c_void,
            values: *const *const libc::c_void,
            num_values: CFIndex,
            key_call_backs: *const CFDictionaryKeyCallBacks,
            value_call_backs: *const CFDictionaryValueCallBacks,
        ) -> CFDictionaryRef;
        fn CFDictionaryGetValue(
            the_dict: CFDictionaryRef,
            key: *const libc::c_void,
        ) -> *const libc::c_void;
        fn CFStringCreateWithBytes(
            alloc: CFAllocatorRef,
            bytes: *const u8,
            num_bytes: CFIndex,
            encoding: CFStringEncoding,
            is_external_representation: Boolean,
        ) -> CFStringRef;
        fn CFURLGetFileSystemRepresentation(
            url: CFURLRef,
            resolve_against_base: Boolean,
            buffer: *mut u8,
            max_buf_len: CFIndex,
        ) -> Boolean;
    }

    // SAFETY: Declarations match Apple's public `<Security/CSCommon.h>`,
    // `<Security/SecCode.h>`, `<Security/SecStaticCode.h>`, and
    // `<Security/SecRequirement.h>` headers in `Security.framework`.
    #[link(name = "Security", kind = "framework")]
    unsafe extern "C" {
        static kSecGuestAttributeAudit: CFStringRef;
        static kSecCodeInfoUnique: CFStringRef;
        static kSecCodeInfoMainExecutable: CFStringRef;

        fn SecCodeCopySelf(flags: SecCSFlags, self_code: *mut SecCodeRef) -> OSStatus;
        fn SecCodeCopyGuestWithAttributes(
            host: SecCodeRef,
            attributes: CFDictionaryRef,
            flags: SecCSFlags,
            guest: *mut SecCodeRef,
        ) -> OSStatus;
        fn SecCodeCheckValidity(
            code: SecCodeRef,
            flags: SecCSFlags,
            requirement: SecRequirementRef,
        ) -> OSStatus;
        fn SecCodeCopySigningInformation(
            code: SecStaticCodeRef,
            flags: SecCSFlags,
            information: *mut CFDictionaryRef,
        ) -> OSStatus;
        fn SecRequirementCreateWithString(
            text: CFStringRef,
            flags: SecCSFlags,
            requirement: *mut SecRequirementRef,
        ) -> OSStatus;
    }

    /// Owns a non-null CoreFoundation reference obtained from a Create/Copy API.
    struct CfRef(CFTypeRef);

    impl CfRef {
        /// Takes ownership of a CoreFoundation pointer returned under the
        /// Create or Copy rule.
        ///
        /// # Safety
        ///
        /// `ptr` must be either null or a valid CoreFoundation object reference
        /// with a +1 retain count whose ownership the caller transfers to
        /// `Self` (never an unowned Get-rule reference).
        unsafe fn from_create_rule(ptr: CFTypeRef) -> Option<Self> {
            (!ptr.is_null()).then_some(Self(ptr))
        }

        fn as_ptr(&self) -> CFTypeRef {
            self.0
        }
    }

    impl Drop for CfRef {
        fn drop(&mut self) {
            // SAFETY: `self.0` is guaranteed non-null and +1 owned by
            // `CfRef::from_create_rule`'s invariant, released once on drop.
            unsafe { CFRelease(self.0) };
        }
    }

    struct SigningDetails {
        cdhash_hex: Option<String>,
        executable: Option<PathBuf>,
    }

    fn hex_lower(bytes: &[u8]) -> String {
        let mut out = String::with_capacity(bytes.len() * 2);
        for &b in bytes {
            use std::fmt::Write;
            let _ = write!(&mut out, "{b:02x}");
        }
        out
    }

    fn is_valid_cdhash_hex(s: &str) -> bool {
        !s.is_empty() && s.len().is_multiple_of(2) && s.bytes().all(|b| b.is_ascii_hexdigit())
    }

    fn peer_audit_token(fd: BorrowedFd<'_>) -> Result<(AuditToken, u32, u32), PeerError> {
        let expected_len = std::mem::size_of::<AuditToken>() as libc::socklen_t;
        let mut len = expected_len;
        let mut token = AuditToken { val: [0; 8] };
        // SAFETY: `token` is a plain `[u32; 8]` C struct, `fd` is a live
        // borrowed socket fd, and `&mut len` bounds `getsockopt` writes to
        // `sizeof(AuditToken)`.
        let rc = unsafe {
            libc::getsockopt(
                fd.as_raw_fd(),
                libc::SOL_LOCAL,
                libc::LOCAL_PEERTOKEN,
                (&raw mut token).cast::<libc::c_void>(),
                &mut len,
            )
        };
        if rc != 0 {
            return Err(PeerError::Inspect(format!(
                "LOCAL_PEERTOKEN failed: {}",
                io::Error::last_os_error()
            )));
        }
        if len != expected_len {
            return Err(PeerError::Inspect(format!(
                "short LOCAL_PEERTOKEN length {len}"
            )));
        }
        // SAFETY: `getsockopt` succeeded and wrote a complete `AuditToken`
        // (`len == sizeof(AuditToken)` checked above). `audit_token_to_*` are
        // pure functions reading `token` by value.
        let (euid, pid) = unsafe { (audit_token_to_euid(token), audit_token_to_pid(token)) };
        let pid_u32 = u32::try_from(pid)
            .ok()
            .filter(|&p| p > 0)
            .ok_or_else(|| PeerError::Inspect(format!("invalid peer pid {pid}")))?;
        Ok((token, euid, pid_u32))
    }

    /// The Unix socket that descriptor `fd` of process `pid` is. `None`: it
    /// isn't open, or it is something else.
    fn unix_socket(pid: u32, fd: libc::c_int) -> Result<Option<SocketFdInfo>, PeerError> {
        let failed = |why: String| PeerError::Inspect(format!("descriptor {fd} of {pid}: {why}"));
        let pid = libc::pid_t::try_from(pid).map_err(|_| failed("an invalid pid".into()))?;
        let size = size_of::<SocketFdInfo>();
        // SAFETY: the struct is plain integers, for which zero is valid;
        // `__error` is this thread's own `errno`; and the kernel writes at
        // most the length it is given.
        let (info, got) = unsafe {
            let mut info: SocketFdInfo = std::mem::zeroed();
            *libc::__error() = 0;
            let got = libc::proc_pidfdinfo(
                pid,
                fd,
                PROC_PIDFDSOCKETINFO,
                (&raw mut info).cast(),
                size as libc::c_int,
            );
            (info, got)
        };
        // A failure is 0 as well as -1.
        if got <= 0 {
            let error = io::Error::last_os_error();
            return match error.raw_os_error() {
                Some(libc::EBADF | libc::ENOTSOCK) => Ok(None),
                _ => Err(failed(error.to_string())),
            };
        }
        if usize::try_from(got) != Ok(size) {
            return Err(failed(format!("an answer of {got} bytes")));
        }
        Ok((info.soi_kind == SOCKINFO_UN).then_some(info))
    }

    /// Contract §4, rev 3.2, rule 1: what must hold between `Hello` and
    /// `Welcome`.
    pub(super) fn before_welcome(
        stream: &tokio::net::UnixStream,
        app: u32,
        pin: &Pin,
    ) -> Result<(), PeerError> {
        let mut byte = 0u8;
        // SAFETY: the descriptor is live, and one byte may be written to
        // `byte`. Nothing is taken out of the socket.
        let waiting = unsafe {
            libc::recv(
                stream.as_raw_fd(),
                (&raw mut byte).cast(),
                1,
                libc::MSG_PEEK | libc::MSG_DONTWAIT,
            )
        };
        match waiting {
            0 => return Err(PeerError::Inspect("the peer closed".into())),
            1.. => {
                return Err(PeerError::NotApp(
                    "the peer sent more before it was welcomed".into(),
                ));
            }
            _ => {
                let error = io::Error::last_os_error();
                if error.kind() != io::ErrorKind::WouldBlock {
                    return Err(PeerError::Inspect(format!("recv failed: {error}")));
                }
            }
        }

        let own = unix_socket(std::process::id(), stream.as_raw_fd())?
            .ok_or_else(|| PeerError::Inspect("the connection isn't a Unix socket".into()))?;
        if own.unsi_conn_so == 0 {
            return Err(PeerError::Inspect("the peer closed".into()));
        }
        for fd in 0..=2 {
            if unix_socket(app, fd)?.is_some_and(|stream| stream.soi_so == own.unsi_conn_so) {
                return Err(PeerError::NotApp(format!(
                    "the connection is the app's descriptor {fd}"
                )));
            }
        }
        // Last, so that the bare pid above was the verified process's.
        same_user(stream, pin)
    }

    /// Whether the kernel still names the process that was verified.
    pub(super) fn same_user(stream: &tokio::net::UnixStream, pin: &Pin) -> Result<(), PeerError> {
        let (token, _, pid) = peer_audit_token(stream.as_fd())?;
        if token != pin.0 {
            return Err(PeerError::NotApp(format!(
                "another process used the connection (pid {pid})"
            )));
        }
        Ok(())
    }

    fn sec_code_from_token(token: &AuditToken) -> Result<CfRef, PeerError> {
        let token_bytes = ptr::from_ref(token).cast::<u8>();
        let token_len = std::mem::size_of::<AuditToken>() as CFIndex;
        // SAFETY: `token_bytes` points to `size_of::<AuditToken>()` initialized
        // bytes valid during `CFDataCreate`, which copies them and returns null
        // or a +1 owned `CFDataRef` under the Create rule.
        let audit_data =
            unsafe { CfRef::from_create_rule(CFDataCreate(ptr::null(), token_bytes, token_len)) }
                .ok_or_else(|| PeerError::Inspect("CFDataCreate for audit token failed".into()))?;

        // SAFETY: `kSecGuestAttributeAudit` is an immutable `CFStringRef`
        // constant exported by `Security.framework`, and `audit_data` is a live
        // `CFDataRef`. `CFDictionaryCreate` retains key and value using Core
        // Foundation's standard type callbacks and returns null or a +1 owned
        // `CFDictionaryRef` under the Create rule.
        let attrs = unsafe {
            let key = kSecGuestAttributeAudit;
            if key.is_null() {
                return Err(PeerError::Inspect("kSecGuestAttributeAudit is null".into()));
            }
            let keys: [*const libc::c_void; 1] = [key];
            let values: [*const libc::c_void; 1] = [audit_data.as_ptr()];
            CfRef::from_create_rule(CFDictionaryCreate(
                ptr::null(),
                keys.as_ptr(),
                values.as_ptr(),
                1,
                &raw const kCFTypeDictionaryKeyCallBacks,
                &raw const kCFTypeDictionaryValueCallBacks,
            ))
        }
        .ok_or_else(|| {
            PeerError::Inspect("CFDictionaryCreate for guest attributes failed".into())
        })?;

        // SAFETY: `host` is null (system host), `attrs.as_ptr()` is a live
        // `CFDictionaryRef` kept alive by `attrs`, and `&mut code_raw` is a
        // valid out pointer. On `ERR_SEC_SUCCESS`, `SecCodeCopyGuestWithAttributes`
        // writes a +1 owned `SecCodeRef` under the Copy rule.
        unsafe {
            let mut code_raw: SecCodeRef = ptr::null();
            let status = SecCodeCopyGuestWithAttributes(
                ptr::null(),
                attrs.as_ptr(),
                K_SEC_CS_DEFAULT_FLAGS,
                &mut code_raw,
            );
            if status == ERR_SEC_CS_UNSIGNED {
                return Err(PeerError::NotApp("peer binary is unsigned".into()));
            }
            if status != ERR_SEC_SUCCESS {
                return Err(PeerError::Inspect(format!(
                    "SecCodeCopyGuestWithAttributes failed (OSStatus {status})"
                )));
            }
            CfRef::from_create_rule(code_raw).ok_or_else(|| {
                PeerError::Inspect("SecCodeCopyGuestWithAttributes returned null".into())
            })
        }
    }

    fn check_code_validity(code: &CfRef, requirement: Option<&str>) -> Result<(), PeerError> {
        let req_ref = match requirement {
            None => None,
            Some(req_str) => {
                let len = CFIndex::try_from(req_str.len())
                    .map_err(|_| PeerError::NotApp("requirement string too long".into()))?;
                // SAFETY: `req_str.as_ptr()` is valid for `len` UTF-8 bytes
                // during `CFStringCreateWithBytes`, which copies them and
                // returns null or a +1 owned `CFStringRef`. On `ERR_SEC_SUCCESS`,
                // `SecRequirementCreateWithString` writes a +1 owned
                // `SecRequirementRef` to `raw_req`.
                let created = unsafe {
                    let Some(cf_str) = CfRef::from_create_rule(CFStringCreateWithBytes(
                        ptr::null(),
                        req_str.as_ptr(),
                        len,
                        K_CF_STRING_ENCODING_UTF8,
                        0,
                    )) else {
                        return Err(PeerError::Inspect("CFStringCreateWithBytes failed".into()));
                    };
                    let mut raw_req: SecRequirementRef = ptr::null();
                    let status = SecRequirementCreateWithString(
                        cf_str.as_ptr(),
                        K_SEC_CS_DEFAULT_FLAGS,
                        &mut raw_req,
                    );
                    if status != ERR_SEC_SUCCESS {
                        return Err(PeerError::NotApp(format!(
                            "invalid designated requirement (OSStatus {status})"
                        )));
                    }
                    CfRef::from_create_rule(raw_req).ok_or_else(|| {
                        PeerError::NotApp("SecRequirementCreateWithString returned null".into())
                    })?
                };
                Some(created)
            }
        };

        let raw_req = req_ref.as_ref().map_or(ptr::null(), CfRef::as_ptr);
        // SAFETY: `code.as_ptr()` is a live dynamic `SecCodeRef`, and `raw_req`
        // is either null (validate dynamic code signature) or a live
        // `SecRequirementRef` kept alive by `req_ref` across this call.
        let status =
            unsafe { SecCodeCheckValidity(code.as_ptr(), K_SEC_CS_DEFAULT_FLAGS, raw_req) };
        if status != ERR_SEC_SUCCESS {
            return Err(PeerError::NotApp(format!(
                "code signature check failed (OSStatus {status})"
            )));
        }
        Ok(())
    }

    /// Reads signing information for a live `SecCodeRef`
    /// (`kSecCSDynamicInformation`). The returned `kSecCodeInfoUnique` and
    /// `kSecCodeInfoMainExecutable` are the code's static view (Security
    /// resolves the code to its static code internally); they are trusted only
    /// because `check_code_validity` ran first on the same dynamic `SecCodeRef`,
    /// which fails (`errSecCSStaticCodeChanged`) unless the running process's
    /// cdhash matches. That call order is load-bearing: never read these values
    /// before the validity check.
    fn extract_dynamic_signing_details(code: &CfRef) -> Result<SigningDetails, String> {
        // SAFETY: `code.as_ptr()` is a valid live `SecCodeRef`, which
        // `SecCodeCopySigningInformation` accepts (a `SecCode` is a
        // `SecStaticCode` subtype). On `ERR_SEC_SUCCESS`, `raw_dict` is a
        // +1 owned `CFDictionaryRef` under the Copy rule. Dictionary values are
        // unowned borrows tied to `dict`'s lifetime, runtime-type-checked with
        // `CFGetTypeID` before reading `CFData` or `CFURL` bytes.
        unsafe {
            let mut raw_dict: CFDictionaryRef = ptr::null();
            let info_status = SecCodeCopySigningInformation(
                code.as_ptr(),
                K_SEC_CS_DYNAMIC_INFORMATION,
                &mut raw_dict,
            );
            if info_status != ERR_SEC_SUCCESS {
                return Err(format!(
                    "SecCodeCopySigningInformation failed (OSStatus {info_status})"
                ));
            }
            let dict = CfRef::from_create_rule(raw_dict)
                .ok_or_else(|| "SecCodeCopySigningInformation returned null".to_string())?;

            let unique_val = CFDictionaryGetValue(dict.as_ptr(), kSecCodeInfoUnique);
            let cdhash_hex =
                if !unique_val.is_null() && CFGetTypeID(unique_val) == CFDataGetTypeID() {
                    let len = CFDataGetLength(unique_val);
                    let ptr = CFDataGetBytePtr(unique_val);
                    if len > 0 && !ptr.is_null() {
                        let bytes = std::slice::from_raw_parts(ptr, len as usize);
                        Some(hex_lower(bytes))
                    } else {
                        None
                    }
                } else {
                    None
                };

            let exe_val = CFDictionaryGetValue(dict.as_ptr(), kSecCodeInfoMainExecutable);
            let executable = if !exe_val.is_null() && CFGetTypeID(exe_val) == CFURLGetTypeID() {
                let mut buf = [0u8; libc::PATH_MAX as usize];
                let ok = CFURLGetFileSystemRepresentation(
                    exe_val,
                    1,
                    buf.as_mut_ptr(),
                    buf.len() as CFIndex,
                );
                if ok != 0 {
                    let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
                    let raw_path = PathBuf::from(OsStr::from_bytes(&buf[..end]));
                    Some(std::fs::canonicalize(&raw_path).unwrap_or(raw_path))
                } else {
                    None
                }
            } else {
                None
            };

            Ok(SigningDetails {
                cdhash_hex,
                executable,
            })
        }
    }

    pub(super) fn verify_peer(
        stream: &tokio::net::UnixStream,
        my_uid: u32,
        _cred_pid: Option<libc::pid_t>,
        expected: &AppIdentity,
    ) -> Result<(PeerInfo, Pin), PeerError> {
        let (token, token_euid, pid) = peer_audit_token(stream.as_fd())?;
        if token_euid != my_uid {
            return Err(PeerError::OtherUser(token_euid));
        }

        let code = sec_code_from_token(&token)?;

        match expected {
            AppIdentity::MacSigned { requirement } => {
                check_code_validity(&code, Some(requirement))?;
                let details = extract_dynamic_signing_details(&code).map_err(PeerError::Inspect)?;
                let executable = match details.executable {
                    Some(p) => p,
                    None => crate::supervise::identify(pid)
                        .map_err(|e| PeerError::Inspect(e.to_string()))?
                        .map(|i| i.executable)
                        .ok_or_else(|| PeerError::Inspect("peer executable unavailable".into()))?,
                };
                let peer = PeerInfo {
                    pid,
                    uid: my_uid,
                    executable,
                };
                Ok((peer, Pin(token)))
            }
            AppIdentity::MacUnsigned {
                executable: expected_exe,
                cdhash: expected_cdhash,
            } => {
                if !is_valid_cdhash_hex(expected_cdhash) {
                    return Err(PeerError::NotApp("expected cdhash is invalid".into()));
                }
                // Validate the dynamic running code object against the expected
                // cdhash requirement first so any post-launch on-disk replacement
                // (`errSecCSStaticCodeChanged`) or signature mismatch fails closed
                // before inspecting signing dictionary fields.
                let cdhash_req = format!("cdhash H\"{expected_cdhash}\"");
                check_code_validity(&code, Some(&cdhash_req))?;

                let details = extract_dynamic_signing_details(&code).map_err(|e| {
                    PeerError::NotApp(format!("cannot read peer dynamic signing info: {e}"))
                })?;
                let Some(actual_cdhash) = details.cdhash_hex else {
                    return Err(PeerError::NotApp("peer code object has no cdhash".into()));
                };
                if !actual_cdhash.eq_ignore_ascii_case(expected_cdhash) {
                    return Err(PeerError::NotApp(format!(
                        "cdhash mismatch (peer {actual_cdhash})"
                    )));
                }
                let executable = details.executable.ok_or_else(|| {
                    PeerError::Inspect("peer code object has no main executable".into())
                })?;
                let expected_norm =
                    std::fs::canonicalize(expected_exe).unwrap_or_else(|_| expected_exe.clone());
                if executable != *expected_exe && executable != expected_norm {
                    return Err(PeerError::NotApp(format!(
                        "executable mismatch (peer {})",
                        executable.display()
                    )));
                }
                let peer = PeerInfo {
                    pid,
                    uid: my_uid,
                    executable,
                };
                Ok((peer, Pin(token)))
            }
            AppIdentity::Linux { .. } => Err(PeerError::NotApp(
                "Linux app identity cannot verify a macOS peer".into(),
            )),
        }
    }

    pub(super) fn current_identity() -> io::Result<AppIdentity> {
        // SAFETY: `SecCodeCopySelf` writes a +1 owned `SecCodeRef` to `raw_self`
        // under the Copy rule when returning `ERR_SEC_SUCCESS`.
        let self_code = unsafe {
            let mut raw_self: SecCodeRef = ptr::null();
            let status = SecCodeCopySelf(K_SEC_CS_DEFAULT_FLAGS, &mut raw_self);
            if status != ERR_SEC_SUCCESS {
                return Err(io::Error::other(format!(
                    "SecCodeCopySelf failed (OSStatus {status})"
                )));
            }
            CfRef::from_create_rule(raw_self)
                .ok_or_else(|| io::Error::other("SecCodeCopySelf returned null"))?
        };
        check_code_validity(&self_code, None).map_err(io::Error::other)?;
        let details = extract_dynamic_signing_details(&self_code).map_err(io::Error::other)?;
        let cdhash = details
            .cdhash_hex
            .ok_or_else(|| io::Error::other("current executable has no code-object cdhash"))?;
        let executable = match details.executable {
            Some(p) => p,
            None => {
                let exe = std::env::current_exe()?;
                std::fs::canonicalize(&exe).unwrap_or(exe)
            }
        };
        Ok(AppIdentity::MacUnsigned { executable, cdhash })
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use std::io;
    use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
    use std::os::unix::fs::MetadataExt;
    use std::path::Path;
    use std::ptr;

    use super::{AppIdentity, PeerError, PeerInfo};

    fn peer_pidfd(fd: BorrowedFd<'_>) -> Result<OwnedFd, PeerError> {
        let mut raw_pidfd: libc::c_int = -1;
        let expected_len = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
        let mut len = expected_len;
        // SAFETY: `fd` is a valid borrowed Unix socket fd, and `raw_pidfd` and
        // `len` are valid mutable stack locals (`len` initialized to
        // `sizeof(c_int)`). When `getsockopt(SO_PEERPIDFD)` returns `0` and
        // writes a non-negative descriptor to `raw_pidfd`, ownership of that new
        // open fd belongs to the caller, so we wrap it in `OwnedFd` immediately
        // before checking `len` so it cannot leak. Wrapping before the `len`
        // check is sound because the kernel clamps `len` to `sizeof(int)` and,
        // with `optlen == sizeof(int)`, always writes the whole `int`: a short
        // write that could leave a foreign positive value can't happen.
        let pidfd = unsafe {
            let rc = libc::getsockopt(
                fd.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_PEERPIDFD,
                (&raw mut raw_pidfd).cast::<libc::c_void>(),
                &mut len,
            );
            if rc != 0 {
                return Err(PeerError::Inspect(format!(
                    "SO_PEERPIDFD failed (kernel 6.5+ required): {}",
                    io::Error::last_os_error()
                )));
            }
            if raw_pidfd < 0 {
                return Err(PeerError::Inspect("invalid SO_PEERPIDFD descriptor".into()));
            }
            OwnedFd::from_raw_fd(raw_pidfd)
        };
        if len != expected_len {
            return Err(PeerError::Inspect(format!(
                "unexpected SO_PEERPIDFD length {len}"
            )));
        }
        Ok(pidfd)
    }

    fn verify_pidfd_alive(pidfd: BorrowedFd<'_>) -> Result<(), PeerError> {
        let sig: libc::c_int = 0;
        let flags: libc::c_uint = 0;
        // SAFETY: `pidfd` is a valid open pidfd; signal `0` with null `siginfo_t`
        // and flags `0` performs a kernel existence check without sending a signal.
        let rc = unsafe {
            libc::syscall(
                libc::SYS_pidfd_send_signal,
                pidfd.as_raw_fd(),
                sig,
                ptr::null::<libc::c_void>(),
                flags,
            )
        };
        if rc == 0 {
            Ok(())
        } else {
            Err(PeerError::Inspect(format!(
                "pidfd_send_signal(0) failed: {}",
                io::Error::last_os_error()
            )))
        }
    }

    // S16. Share the socket pinning primitive with M1. A pathname, even
    // if it still exists, cannot tell us the mode of a replaced binary.
    fn trusted(owner: u32, mode: u32, uid: u32) -> bool {
        (owner == 0 || owner == uid) && mode & 0o022 == 0
    }

    fn inspect(e: io::Error) -> PeerError {
        PeerError::Inspect(e.to_string())
    }

    /// The reason the app logs. A umask of 002 makes Cargo's folders
    /// group-writable, so it says what it found.
    fn unsafe_file(what: &str, meta: &std::fs::Metadata) -> PeerError {
        PeerError::Inspect(format!(
            "{what} must belong to you or root and be writable only by its owner, \
             but it has uid {} and mode {:04o}",
            meta.uid(),
            meta.mode() & 0o7777
        ))
    }

    /// `path` is opened, `shown` is what the reason calls it.
    fn directory(path: &Path, shown: &Path, uid: u32) -> Result<std::fs::File, PeerError> {
        use std::os::unix::fs::OpenOptionsExt;
        let file = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_PATH | libc::O_NOFOLLOW | libc::O_DIRECTORY)
            .open(path)
            .map_err(inspect)?;
        let meta = file.metadata().map_err(inspect)?;
        if !trusted(meta.uid(), meta.mode(), uid) {
            return Err(unsafe_file(
                &format!("the daemon's folder {}", shown.display()),
                &meta,
            ));
        }
        Ok(file)
    }

    pub(super) fn verify_daemon(
        stream: &tokio::net::UnixStream,
        install: &super::DaemonInstall,
    ) -> Result<super::VerifiedDaemon, PeerError> {
        let cred = stream.peer_cred().map_err(inspect)?;
        check_socket(stream, cred.uid(), cred.pid(), install)
    }

    fn check_socket(
        stream: &tokio::net::UnixStream,
        uid: u32,
        pid: Option<i32>,
        install: &super::DaemonInstall,
    ) -> Result<super::VerifiedDaemon, PeerError> {
        if uid != crate::current_euid() {
            return Err(PeerError::OtherUser(uid));
        }
        let pid =
            pid.filter(|p| *p > 0)
                .ok_or_else(|| PeerError::Inspect("missing daemon pid".into()))? as u32;
        // SO_PEERPIDFD binds the pin to this socket, even on PID reuse.
        let pidfd = peer_pidfd(stream.as_fd())?;
        inspect_daemon(pidfd, pid, install)
    }

    fn inspect_daemon(
        pidfd: OwnedFd,
        pid: u32,
        install: &super::DaemonInstall,
    ) -> Result<super::VerifiedDaemon, PeerError> {
        use super::DaemonInstall;
        use std::os::unix::fs::OpenOptionsExt;
        let uid = crate::current_euid();

        let proc_exe = format!("/proc/{pid}/exe");
        let binary = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_PATH)
            .open(&proc_exe)
            .map_err(inspect)?;
        let meta = binary.metadata().map_err(inspect)?;
        if !meta.is_file() || !trusted(meta.uid(), meta.mode(), uid) {
            return Err(unsafe_file("the daemon's executable", &meta));
        }
        let pinned = format!("/proc/self/fd/{}", binary.as_raw_fd());
        let reported = std::fs::read_link(&pinned).map_err(inspect)?;
        let mut identity = crate::supervise::identify(pid)
            .map_err(inspect)?
            .ok_or_else(|| PeerError::Inspect("daemon exited".into()))?;
        if identity.executable != reported {
            return Err(PeerError::Inspect("daemon changed executable".into()));
        }
        let dir = reported
            .parent()
            .ok_or_else(|| PeerError::Inspect("missing daemon directory".into()))?;
        let executable = dir.join("atriumd");
        if reported != executable && reported != dir.join("atriumd (deleted)") {
            return Err(PeerError::Inspect("unexpected daemon name".into()));
        }
        let folder = match install {
            DaemonInstall::Dev { dir: expected } if dir == expected => directory(dir, dir, uid)?,
            DaemonInstall::Stable { root }
                if dir.parent() == Some(root) && super::commit_folder(dir) =>
            {
                let base = directory(root, root, uid)?;
                let relative = Path::new(&format!("/proc/self/fd/{}", base.as_raw_fd()))
                    .join(dir.file_name().unwrap());
                directory(&relative, dir, uid)?
            }
            _ => {
                return Err(PeerError::Inspect(format!(
                    "it runs from {}, which isn't this app's install",
                    dir.display()
                )));
            }
        };
        let at = format!("/proc/self/fd/{}", folder.as_raw_fd());
        if std::fs::read_link(&at).map_err(inspect)? != dir {
            return Err(PeerError::Inspect("daemon directory changed".into()));
        }
        if reported != executable && meta.nlink() != 0 {
            // A rebuild can unlink this dentry but leave a hard link in
            // Cargo's deps folder. Rule out a literal suffixed filename
            // relative to the checked directory. The process path and
            // inode must still agree below, after the lookup.
            match std::fs::symlink_metadata(Path::new(&at).join("atriumd (deleted)")) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                _ => return Err(PeerError::Inspect("ambiguous deleted executable".into())),
            }
        }
        if reported == executable {
            let disk =
                std::fs::symlink_metadata(Path::new(&at).join("atriumd")).map_err(inspect)?;
            if (disk.dev(), disk.ino()) != (meta.dev(), meta.ino()) {
                return Err(PeerError::Inspect("daemon file changed".into()));
            }
        }
        let current = std::fs::metadata(&proc_exe).map_err(inspect)?;
        if (current.dev(), current.ino()) != (meta.dev(), meta.ino())
            || std::fs::read_link(&proc_exe).map_err(inspect)? != reported
        {
            return Err(PeerError::Inspect(
                "daemon changed during verification".into(),
            ));
        }
        verify_pidfd_alive(pidfd.as_fd())?;
        // The lock was written before a possible unlink.
        identity.executable = executable.clone();
        Ok(super::VerifiedDaemon {
            pid,
            executable,
            identity,
            pin: super::DaemonPin { pidfd },
        })
    }

    #[cfg(test)]
    mod daemon_tests {
        use super::super::DaemonInstall;
        use super::*;
        use std::{
            fs,
            os::unix::fs::{DirBuilderExt, PermissionsExt},
            time::Duration,
        };
        use tokio::net::UnixListener;

        #[test]
        fn fixture() {
            use std::io::Read;
            if let Some(socket) = std::env::var_os("ATRIUM_PIN_TEST_SOCKET") {
                let mut s = std::os::unix::net::UnixStream::connect(socket).unwrap();
                s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
                let _ = s.read(&mut [0]);
            }
        }

        struct Folder(std::path::PathBuf);
        impl Drop for Folder {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }

        #[tokio::test]
        async fn socket_pin_outlives_the_pid_and_rejects_a_valid_substitute() {
            let dir = std::env::temp_dir().join(format!("atrium-pin-{}", std::process::id()));
            fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
            let _cleanup = Folder(dir.clone());
            let dir = dir.canonicalize().unwrap();
            let exe = dir.join("atriumd");
            fs::copy(std::env::current_exe().unwrap(), &exe).unwrap();
            fs::set_permissions(&exe, fs::Permissions::from_mode(0o755)).unwrap();
            let socket = dir.join("sock");
            let listener = UnixListener::bind(&socket).unwrap();
            let spawn = || {
                let mut command = tokio::process::Command::new(&exe);
                command
                    .args(["--exact", "peer::platform::daemon_tests::fixture"])
                    .env_clear()
                    .env("ATRIUM_PIN_TEST_SOCKET", &socket)
                    .kill_on_drop(true);
                // Another test's fork may hold the copy's writable descriptor
                // until its own exec (ETXTBSY).
                for _ in 0..500 {
                    match command.spawn() {
                        Err(e) if e.kind() == io::ErrorKind::ExecutableFileBusy => {
                            std::thread::sleep(Duration::from_millis(10));
                        }
                        child => return child.unwrap(),
                    }
                }
                panic!("the fixture's executable stayed busy");
            };
            let install = DaemonInstall::Dev { dir: dir.clone() };
            tokio::time::timeout(Duration::from_secs(15), async {
                let mut old = spawn();
                let (stale, _) = listener.accept().await.unwrap();
                let pin = peer_pidfd(stale.as_fd()).unwrap();
                old.kill().await.unwrap();
                let mut next = spawn();
                let (live, _) = listener.accept().await.unwrap();
                let valid = super::super::verify_daemon_peer(&live, &install).unwrap();
                assert_eq!(Some(valid.pid), next.id());
                let uid = crate::current_euid();
                // As if the kernel had given the dead peer's pid to `next`,
                // whose /proc entry, executable and folder all pass. Only
                // the pin can tell: its liveness (H1), and that it comes
                // from the socket and not from the pid (H2).
                assert!(matches!(inspect_daemon(pin,valid.pid,&install),
                    Err(PeerError::Inspect(reason)) if reason.contains("pidfd_send_signal")));
                assert!(check_socket(&stale, uid, Some(valid.pid as i32), &install).is_err());
                assert!(matches!(
                    check_socket(&live, uid.wrapping_add(1), Some(valid.pid as i32), &install),
                    Err(PeerError::OtherUser(_))
                ));
                next.kill().await.unwrap();
            })
            .await
            .unwrap();
        }
    }

    #[test]
    fn daemon_foreign_owner_is_refused_even_with_safe_mode() {
        assert!(!trusted(1234, 0o755, 1235));
        assert!(trusted(0, 0o755, 1235));
        assert!(trusted(1235, 0o755, 1235));
    }

    fn check_root_owned_tree(
        expected_exe: &Path,
        proc_dev_ino: (u64, u64),
    ) -> Result<(), PeerError> {
        if !expected_exe.is_absolute() {
            return Err(PeerError::NotApp(
                "release Linux executable path must be absolute".into(),
            ));
        }
        let disk_meta = std::fs::metadata(expected_exe).map_err(|e| {
            PeerError::NotApp(format!("cannot stat {}: {e}", expected_exe.display()))
        })?;
        if (disk_meta.dev(), disk_meta.ino()) != proc_dev_ino {
            return Err(PeerError::NotApp(
                "peer inode does not match packaged executable on disk".into(),
            ));
        }

        for ancestor in expected_exe.ancestors() {
            if ancestor.as_os_str().is_empty() {
                continue;
            }
            let meta = std::fs::symlink_metadata(ancestor).map_err(|e| {
                PeerError::NotApp(format!("cannot lstat {}: {e}", ancestor.display()))
            })?;
            if meta.uid() != 0 {
                return Err(PeerError::NotApp(format!(
                    "{} is not owned by root (uid {})",
                    ancestor.display(),
                    meta.uid()
                )));
            }
            if !meta.file_type().is_symlink() && (meta.mode() & 0o022) != 0 {
                return Err(PeerError::NotApp(format!(
                    "{} is writable by group or others (mode {:o})",
                    ancestor.display(),
                    meta.mode() & 0o7777
                )));
            }
        }

        let canonical = std::fs::canonicalize(expected_exe).map_err(|e| {
            PeerError::NotApp(format!(
                "cannot canonicalize {}: {e}",
                expected_exe.display()
            ))
        })?;
        let canon_meta = std::fs::metadata(&canonical)
            .map_err(|e| PeerError::NotApp(format!("cannot stat {}: {e}", canonical.display())))?;
        if (canon_meta.dev(), canon_meta.ino()) != proc_dev_ino {
            return Err(PeerError::NotApp(
                "canonical executable inode changed during check".into(),
            ));
        }
        for ancestor in canonical.ancestors() {
            if ancestor.as_os_str().is_empty() {
                continue;
            }
            let meta = std::fs::symlink_metadata(ancestor).map_err(|e| {
                PeerError::NotApp(format!("cannot lstat {}: {e}", ancestor.display()))
            })?;
            if meta.uid() != 0 || meta.file_type().is_symlink() || (meta.mode() & 0o022) != 0 {
                return Err(PeerError::NotApp(format!(
                    "{} is not root-owned non-writable",
                    ancestor.display()
                )));
            }
        }
        Ok(())
    }

    pub(super) fn verify_peer(
        stream: &tokio::net::UnixStream,
        my_uid: u32,
        cred_pid: Option<libc::pid_t>,
        expected: &AppIdentity,
    ) -> Result<(PeerInfo, ()), PeerError> {
        let raw_pid = cred_pid
            .filter(|&p| p > 0)
            .ok_or_else(|| PeerError::Inspect("SO_PEERCRED returned no pid".into()))?;
        let pid =
            u32::try_from(raw_pid).map_err(|_| PeerError::Inspect("negative peer pid".into()))?;

        // Obtain the kernel-pinned pidfd from SO_PEERPIDFD before inspecting /proc.
        let pidfd = peer_pidfd(stream.as_fd())?;

        let (expected_exe, expected_dev_ino) = match expected {
            AppIdentity::Linux {
                executable,
                dev_ino,
            } => (executable, *dev_ino),
            AppIdentity::MacSigned { .. } | AppIdentity::MacUnsigned { .. } => {
                return Err(PeerError::NotApp(
                    "macOS app identity cannot verify a Linux peer".into(),
                ));
            }
        };

        let proc_exe = format!("/proc/{pid}/exe");
        let actual_exe = std::fs::read_link(&proc_exe)
            .map_err(|e| PeerError::Inspect(format!("readlink {proc_exe}: {e}")))?;
        let proc_meta = std::fs::metadata(&proc_exe)
            .map_err(|e| PeerError::Inspect(format!("stat {proc_exe}: {e}")))?;

        if actual_exe != *expected_exe {
            return Err(PeerError::NotApp(format!(
                "executable mismatch (peer {})",
                actual_exe.display()
            )));
        }

        let proc_dev_ino = (proc_meta.dev(), proc_meta.ino());
        match expected_dev_ino {
            Some(dev_ino) => {
                if proc_dev_ino != dev_ino {
                    return Err(PeerError::NotApp("executable dev/ino mismatch".into()));
                }
            }
            None => {
                check_root_owned_tree(expected_exe, proc_dev_ino)?;
            }
        }

        // Prove the process inspected through `/proc/<pid>/exe` is still the
        // exact process pinned by `SO_PEERPIDFD` at connect time.
        verify_pidfd_alive(pidfd.as_fd())?;

        let peer = PeerInfo {
            pid,
            uid: my_uid,
            executable: actual_exe,
        };
        Ok((peer, ()))
    }

    pub(super) fn current_identity() -> io::Result<AppIdentity> {
        let executable = std::fs::read_link("/proc/self/exe")?;
        let meta = std::fs::metadata("/proc/self/exe")?;
        Ok(AppIdentity::Linux {
            executable,
            dev_ino: Some((meta.dev(), meta.ino())),
        })
    }
}
