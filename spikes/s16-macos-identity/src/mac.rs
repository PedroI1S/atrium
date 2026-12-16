//! The macOS calls behind S16's steps, each wrapped once.

use std::ffi::OsStr;
use std::io;
use std::os::fd::{AsRawFd, BorrowedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;
use std::ptr;

/// `audit_token_t` of `<mach/message.h>`.
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct AuditToken {
    val: [u32; 8],
}

/// `struct proc_uniqidentifierinfo` of XNU's `bsd/sys/proc_info_private.h`
/// (xnu-12377.121.6). The macOS SDK has neither the struct nor the number.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct UniqueInfo {
    pub p_uuid: [u8; 16],
    pub p_uniqueid: u64,
    pub p_puniqueid: u64,
    pub p_idversion: i32,
    pub p_orig_ppidversion: i32,
    pub p_reserve2: u64,
    pub p_reserve3: u64,
}

const PROC_PIDUNIQIDENTIFIERINFO: libc::c_int = 17;
const _: () = assert!(size_of::<UniqueInfo>() == 56);

/// `struct proc_regioninfo` of the SDK's `<sys/proc_info.h>`.
#[repr(C)]
#[derive(Clone, Copy)]
struct RegionInfo {
    pri_protection: u32,
    pri_max_protection: u32,
    pri_inheritance: u32,
    pri_flags: u32,
    pri_offset: u64,
    /// `pri_behavior` to `pri_depth`: fourteen counters the check ignores.
    counters: [u32; 14],
    pri_address: u64,
    pri_size: u64,
}

/// `struct vinfo_stat` of the SDK's `<sys/proc_info.h>`.
#[repr(C)]
#[derive(Clone, Copy)]
struct VinfoStat {
    vst_dev: u32,
    vst_mode: u16,
    vst_nlink: u16,
    vst_ino: u64,
    vst_uid: u32,
    vst_gid: u32,
    /// The four times, each in seconds and nanoseconds.
    times: [i64; 8],
    vst_size: i64,
    vst_blocks: i64,
    vst_blksize: i32,
    vst_flags: u32,
    vst_gen: u32,
    vst_rdev: u32,
    vst_qspare: [i64; 2],
}

/// `struct proc_regionwithpathinfo`, with `vnode_info_path` written out.
#[repr(C)]
#[derive(Clone, Copy)]
struct RegionWithPath {
    region: RegionInfo,
    stat: VinfoStat,
    vi_type: i32,
    vi_pad: i32,
    vi_fsid: [i32; 2],
    vip_path: [u8; 1024],
}

/// The start of `struct socket_fdinfo` of the SDK's `<sys/proc_info.h>`, up to
/// the Unix socket's `unsi_conn_so`.
#[repr(C)]
#[derive(Clone, Copy)]
struct SocketFdInfo {
    file: [u32; 6],
    stat: VinfoStat,
    /// The kernel's name for this socket, the same for every copy of it.
    soi_so: u64,
    soi_pcb: u64,
    /// `soi_type` to the second `sockbuf_info`: the check ignores them.
    middle: [u32; 20],
    soi_kind: i32,
    rfu_1: u32,
    /// The name of the socket this one is connected to.
    unsi_conn_so: u64,
    rest: [u8; 520],
}

const PROC_PIDFDSOCKETINFO: libc::c_int = 3;
const SOCKINFO_UN: i32 = 3;
const PROX_FDTYPE_SOCKET: u32 = 2;
const PROC_PIDREGIONPATHINFO: libc::c_int = 8;
// The sizes a C program built against the SDK prints.
const _: () = assert!(size_of::<RegionInfo>() == 96);
const _: () = assert!(size_of::<VinfoStat>() == 136);
const _: () = assert!(size_of::<RegionWithPath>() == 1272);
const _: () = assert!(size_of::<SocketFdInfo>() == 792);
const _: () = assert!(std::mem::offset_of!(SocketFdInfo, soi_so) == 160);
const _: () = assert!(std::mem::offset_of!(SocketFdInfo, soi_kind) == 256);
const _: () = assert!(std::mem::offset_of!(SocketFdInfo, unsi_conn_so) == 264);

type CfTypeRef = *const libc::c_void;

// SAFETY: these match `<bsm/libbsm.h>`: pure functions of a token passed by
// value.
#[link(name = "bsm")]
unsafe extern "C" {
    fn audit_token_to_pid(token: AuditToken) -> libc::pid_t;
    fn audit_token_to_pidversion(token: AuditToken) -> libc::c_int;
    fn audit_token_to_euid(token: AuditToken) -> libc::uid_t;
}

// SAFETY: this matches the SDK's `<libproc.h>` (macOS 11+).
unsafe extern "C" {
    fn proc_pidpath_audittoken(
        token: *mut AuditToken,
        buffer: *mut libc::c_void,
        size: u32,
    ) -> libc::c_int;
}

// SAFETY: these match `<CoreFoundation/CoreFoundation.h>` on LP64 macOS. The
// two callback tables are only passed on by address.
#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFTypeDictionaryKeyCallBacks: libc::c_void;
    static kCFTypeDictionaryValueCallBacks: libc::c_void;
    fn CFRelease(cf: CfTypeRef);
    fn CFDataCreate(allocator: CfTypeRef, bytes: *const u8, length: isize) -> CfTypeRef;
    fn CFDictionaryCreate(
        allocator: CfTypeRef,
        keys: *const CfTypeRef,
        values: *const CfTypeRef,
        count: isize,
        key_callbacks: *const libc::c_void,
        value_callbacks: *const libc::c_void,
    ) -> CfTypeRef;
    fn CFURLGetFileSystemRepresentation(
        url: CfTypeRef,
        resolve_against_base: u8,
        buffer: *mut u8,
        length: isize,
    ) -> u8;
}

// SAFETY: these match `<Security/SecCode.h>` and `<Security/SecStaticCode.h>`.
#[link(name = "Security", kind = "framework")]
unsafe extern "C" {
    static kSecGuestAttributeAudit: CfTypeRef;
    fn SecCodeCopyGuestWithAttributes(
        host: CfTypeRef,
        attributes: CfTypeRef,
        flags: u32,
        guest: *mut CfTypeRef,
    ) -> i32;
    fn SecCodeCopyPath(code: CfTypeRef, flags: u32, path: *mut CfTypeRef) -> i32;
    fn SecCodeCheckValidity(code: CfTypeRef, flags: u32, requirement: CfTypeRef) -> i32;
}

/// A non-null CoreFoundation object this value owns one reference to.
struct Cf(CfTypeRef);

impl Cf {
    /// # Safety
    ///
    /// `raw` is null, or came from a Create/Copy call whose reference the
    /// caller gives up.
    unsafe fn owned(raw: CfTypeRef) -> Option<Self> {
        (!raw.is_null()).then_some(Self(raw))
    }
}

impl Drop for Cf {
    fn drop(&mut self) {
        // SAFETY: `owned`'s contract: non-null, one reference, released once.
        unsafe { CFRelease(self.0) }
    }
}

impl AuditToken {
    /// `LOCAL_PEERTOKEN` on a connected Unix socket.
    pub fn of_peer(socket: BorrowedFd<'_>) -> io::Result<Self> {
        let mut token = Self { val: [0; 8] };
        let mut len = size_of::<Self>() as libc::socklen_t;
        // SAFETY: the descriptor is live, and `len` bounds the write to
        // `token`, which is plain integers.
        let rc = unsafe {
            libc::getsockopt(
                socket.as_raw_fd(),
                libc::SOL_LOCAL,
                libc::LOCAL_PEERTOKEN,
                (&raw mut token).cast(),
                &mut len,
            )
        };
        if rc != 0 {
            return Err(io::Error::last_os_error());
        }
        if len as usize != size_of::<Self>() {
            return Err(io::Error::other(format!("a token of {len} bytes")));
        }
        Ok(token)
    }

    pub fn pid(&self) -> i32 {
        // SAFETY: a pure function of the value.
        unsafe { audit_token_to_pid(*self) }
    }

    pub fn pidversion(&self) -> i32 {
        // SAFETY: a pure function of the value.
        unsafe { audit_token_to_pidversion(*self) }
    }

    pub fn euid(&self) -> u32 {
        // SAFETY: a pure function of the value.
        unsafe { audit_token_to_euid(*self) }
    }
}

/// `proc_pidinfo(PROC_PIDUNIQIDENTIFIERINFO)`. Refuses any answer that isn't
/// exactly the size of the struct.
pub fn unique_info(pid: i32) -> io::Result<UniqueInfo> {
    // Larger than the struct, so a kernel with a bigger one says so.
    let mut buffer = [0u64; 32];
    clear_errno();
    // SAFETY: the kernel writes at most the length it is given.
    let got = unsafe {
        libc::proc_pidinfo(
            pid,
            PROC_PIDUNIQIDENTIFIERINFO,
            0,
            buffer.as_mut_ptr().cast(),
            size_of_val(&buffer) as libc::c_int,
        )
    };
    let got = written(got)?;
    if got != size_of::<UniqueInfo>() {
        return Err(io::Error::other(format!(
            "PROC_PIDUNIQIDENTIFIERINFO returned {got} bytes, not {}",
            size_of::<UniqueInfo>()
        )));
    }
    // SAFETY: the buffer is larger than the struct, aligned for `u64` (its
    // strictest field), and every bit pattern is a valid value.
    Ok(unsafe { buffer.as_ptr().cast::<UniqueInfo>().read() })
}

/// `SecCodeCopyGuestWithAttributes` with the audit token, then
/// `SecCodeCopyPath`.
pub fn code_path(token: &AuditToken) -> Result<PathBuf, String> {
    let code = guest(token)?;
    let mut url: CfTypeRef = ptr::null();
    // SAFETY: `code` is a live `SecCodeRef`, which the call accepts for a
    // `SecStaticCodeRef`; on success `url` holds a reference we own.
    let status = unsafe { SecCodeCopyPath(code.0, 0, &mut url) };
    if status != 0 {
        return Err(format!("SecCodeCopyPath: OSStatus {status}"));
    }
    // SAFETY: the Copy rule, as above.
    let url = unsafe { Cf::owned(url) }.ok_or("SecCodeCopyPath gave null")?;
    let mut buffer = [0u8; libc::PATH_MAX as usize];
    // SAFETY: `url` is a live `CFURLRef` and the length is the buffer's.
    let ok = unsafe {
        CFURLGetFileSystemRepresentation(url.0, 1, buffer.as_mut_ptr(), buffer.len() as isize)
    };
    if ok == 0 {
        return Err("the code's URL has no file path".into());
    }
    Ok(path_from(&buffer))
}

/// `SecCodeCheckValidity` with no requirement. Not one of S16's steps: the
/// overwritten-in-place case asks what it says.
pub fn code_validity(token: &AuditToken) -> Result<(), String> {
    let code = guest(token)?;
    // SAFETY: `code` is a live `SecCodeRef`; a null requirement is allowed.
    match unsafe { SecCodeCheckValidity(code.0, 0, ptr::null()) } {
        0 => Ok(()),
        status => Err(format!("OSStatus {status}")),
    }
}

fn guest(token: &AuditToken) -> Result<Cf, String> {
    // SAFETY: CFData copies the token's bytes. The dictionary retains its key
    // (a constant of Security) and its value. Both results follow the Create
    // rule, and `guest` the Copy rule on success.
    unsafe {
        let data = Cf::owned(CFDataCreate(
            ptr::null(),
            ptr::from_ref(token).cast(),
            size_of::<AuditToken>() as isize,
        ))
        .ok_or("CFDataCreate gave null")?;
        let keys = [kSecGuestAttributeAudit];
        let values = [data.0];
        let attributes = Cf::owned(CFDictionaryCreate(
            ptr::null(),
            keys.as_ptr(),
            values.as_ptr(),
            1,
            &raw const kCFTypeDictionaryKeyCallBacks,
            &raw const kCFTypeDictionaryValueCallBacks,
        ))
        .ok_or("CFDictionaryCreate gave null")?;
        let mut guest: CfTypeRef = ptr::null();
        let status = SecCodeCopyGuestWithAttributes(ptr::null(), attributes.0, 0, &mut guest);
        if status != 0 {
            return Err(format!("SecCodeCopyGuestWithAttributes: OSStatus {status}"));
        }
        Cf::owned(guest).ok_or_else(|| "SecCodeCopyGuestWithAttributes gave null".into())
    }
}

/// The public call that reads the program's path through the token: the
/// kernel answers `ESRCH` unless the pid still has the token's pidversion.
pub fn token_path(token: &AuditToken) -> io::Result<PathBuf> {
    let mut token = *token;
    let mut buffer = [0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    clear_errno();
    // SAFETY: the token is a local copy, and the size is the buffer's.
    let got = unsafe {
        proc_pidpath_audittoken(&mut token, buffer.as_mut_ptr().cast(), buffer.len() as u32)
    };
    written(got)?;
    Ok(path_from(&buffer))
}

/// `proc_pidpath` on this process: the path of the program that runs, not of
/// whatever its path holds now.
pub fn own_path() -> io::Result<PathBuf> {
    let mut buffer = [0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    clear_errno();
    // SAFETY: the size is the buffer's.
    let got = unsafe {
        libc::proc_pidpath(
            std::process::id() as i32,
            buffer.as_mut_ptr().cast(),
            buffer.len() as u32,
        )
    };
    written(got)?;
    Ok(path_from(&buffer))
}

/// `F_GETPATH`: the path the kernel gives an open file. It is the same
/// spelling as a process's path, unlike `realpath` (see the data volume case).
pub fn path_of_file(file: &std::fs::File) -> io::Result<PathBuf> {
    let mut buffer = [0u8; libc::PATH_MAX as usize];
    // SAFETY: the descriptor is live, and the call writes at most
    // `MAXPATHLEN` bytes, which is `PATH_MAX`.
    let rc = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETPATH, buffer.as_mut_ptr()) };
    if rc < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(path_from(&buffer))
}

/// A file-backed region of a process.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Region {
    pub address: u64,
    pub size: u64,
    pub path: PathBuf,
    pub dev: u32,
    pub ino: u64,
}

/// More regions than any daemon has: a walk this long is refused.
const MAX_REGIONS: usize = 100_000;

/// The file-backed executable regions of a process, by address, at most
/// `limit` of them.
pub fn executable_regions(pid: i32, limit: usize) -> io::Result<Vec<Region>> {
    let mut found = Vec::new();
    let mut address = 0u64;
    for _ in 0..MAX_REGIONS {
        let Some(raw) = region_at(pid, address)? else {
            return Ok(found);
        };
        let executable = raw.region.pri_protection & libc::VM_PROT_EXECUTE as u32 != 0;
        // The kernel leaves the file's part zeroed for a region without one.
        if executable && raw.stat.vst_ino != 0 {
            found.push(Region {
                address: raw.region.pri_address,
                size: raw.region.pri_size,
                path: path_from(&raw.vip_path),
                dev: raw.stat.vst_dev,
                ino: raw.stat.vst_ino,
            });
            if found.len() == limit {
                return Ok(found);
            }
        }
        address = raw
            .region
            .pri_address
            .checked_add(raw.region.pri_size)
            .filter(|next| *next > address)
            .ok_or_else(|| io::Error::other("the region walk doesn't advance"))?;
    }
    Err(io::Error::other("too many regions"))
}

/// The region that holds `address`, or the next one above it. `None` above
/// the last region.
fn region_at(pid: i32, address: u64) -> io::Result<Option<RegionWithPath>> {
    // SAFETY: the struct is plain integers, for which zero is valid.
    let mut raw: RegionWithPath = unsafe { std::mem::zeroed() };
    clear_errno();
    // SAFETY: the kernel writes at most the length it is given.
    let got = unsafe {
        libc::proc_pidinfo(
            pid,
            PROC_PIDREGIONPATHINFO,
            address,
            (&raw mut raw).cast(),
            size_of::<RegionWithPath>() as libc::c_int,
        )
    };
    match written(got) {
        Ok(got) if got == size_of::<RegionWithPath>() => Ok(Some(raw)),
        Ok(got) => Err(io::Error::other(format!("a region of {got} bytes"))),
        // The kernel's answer when nothing is mapped at or above `address`.
        Err(error) if error.raw_os_error() == Some(libc::EINVAL) => Ok(None),
        Err(error) => Err(error),
    }
}

/// Whether a process has nothing mapped in the `size` bytes at `address`.
pub fn is_unmapped(pid: i32, address: u64, size: u64) -> io::Result<bool> {
    Ok(region_at(pid, address)?.is_none_or(|next| next.region.pri_address >= address + size))
}

/// The length a libproc call wrote. These calls say a failure with 0 as well
/// as with -1, and 0 without an `errno` must not read an older call's.
fn written(got: libc::c_int) -> io::Result<usize> {
    let error = io::Error::last_os_error();
    match usize::try_from(got) {
        Ok(0) => Err(match error.raw_os_error() {
            None | Some(0) => io::Error::other("a libproc call wrote nothing"),
            Some(_) => error,
        }),
        Ok(got) => Ok(got),
        Err(_) => Err(error),
    }
}

/// One descriptor of a process, when it is a socket: the kernel's name for
/// the socket, and for the Unix socket it is connected to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SocketName {
    pub own: u64,
    pub connected_to: u64,
}

/// `proc_pidfdinfo(PROC_PIDFDSOCKETINFO)`. `None`: the descriptor isn't open,
/// or isn't a Unix socket.
pub fn unix_socket(pid: i32, fd: i32) -> io::Result<Option<SocketName>> {
    // SAFETY: the struct is plain integers, for which zero is valid.
    let mut raw: SocketFdInfo = unsafe { std::mem::zeroed() };
    clear_errno();
    // SAFETY: the kernel writes at most the length it is given.
    let got = unsafe {
        libc::proc_pidfdinfo(
            pid,
            fd,
            PROC_PIDFDSOCKETINFO,
            (&raw mut raw).cast(),
            size_of::<SocketFdInfo>() as libc::c_int,
        )
    };
    match written(got) {
        Ok(got) if got != size_of::<SocketFdInfo>() => {
            Err(io::Error::other(format!("a socket of {got} bytes")))
        }
        Ok(_) if raw.soi_kind != SOCKINFO_UN => Ok(None),
        Ok(_) => Ok(Some(SocketName {
            own: raw.soi_so,
            connected_to: raw.unsi_conn_so,
        })),
        // Not open, or open on something that isn't a socket.
        Err(error) if matches!(error.raw_os_error(), Some(libc::EBADF | libc::ENOTSOCK)) => {
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

/// This process's open sockets, by descriptor.
pub fn own_sockets() -> io::Result<Vec<i32>> {
    // `struct proc_fdinfo`: the descriptor and its type.
    let mut list: Vec<[u32; 2]> = Vec::new();
    let count = loop {
        clear_errno();
        // SAFETY: the kernel writes at most the length it is given. Without a
        // buffer it only answers the size it would need.
        let got = unsafe {
            libc::proc_pidinfo(
                std::process::id() as i32,
                libc::PROC_PIDLISTFDS,
                0,
                if list.is_empty() {
                    ptr::null_mut()
                } else {
                    list.as_mut_ptr().cast()
                },
                size_of_val(&list[..]) as libc::c_int,
            )
        };
        let count = written(got)? / size_of::<[u32; 2]>();
        // A full list may have been cut short.
        if count < list.len() {
            break count;
        }
        list.resize(count + 32, [0; 2]);
    };
    Ok(list[..count]
        .iter()
        .filter(|[_, kind]| *kind == PROX_FDTYPE_SOCKET)
        .map(|[fd, _]| *fd as i32)
        .collect())
}

/// What the next read on a socket would meet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Waiting {
    Nothing,
    Bytes,
    /// The other end closed, with nothing left to read.
    Closed,
}

/// Looks without taking anything out. `poll` can't tell the last two apart.
pub fn waiting(socket: BorrowedFd<'_>) -> io::Result<Waiting> {
    let mut byte = 0u8;
    // SAFETY: the descriptor is live, and one byte may be written to `byte`.
    let got = unsafe {
        libc::recv(
            socket.as_raw_fd(),
            (&raw mut byte).cast(),
            1,
            libc::MSG_PEEK | libc::MSG_DONTWAIT,
        )
    };
    match got {
        0 => Ok(Waiting::Closed),
        1.. => Ok(Waiting::Bytes),
        _ => match io::Error::last_os_error() {
            error if error.kind() == io::ErrorKind::WouldBlock => Ok(Waiting::Nothing),
            // macOS says this when the other end is gone.
            error if error.kind() == io::ErrorKind::ConnectionReset => Ok(Waiting::Closed),
            error => Err(error),
        },
    }
}

fn clear_errno() {
    // SAFETY: the address of this thread's own `errno`.
    unsafe { *libc::__error() = 0 }
}

fn path_from(buffer: &[u8]) -> PathBuf {
    let end = buffer.iter().position(|b| *b == 0).unwrap_or(buffer.len());
    PathBuf::from(OsStr::from_bytes(&buffer[..end]))
}
