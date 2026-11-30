//! Landlock + seccomp: the Linux sandbox used when bubblewrap cannot be (not installed, or
//! unprivileged user namespaces are switched off).
//!
//! * **Files:** a Landlock ruleset that handles every *write* access right (create, remove,
//!   rename, write, truncate) and allows them only below the writable roots, the private temp
//!   dir and a few device files. Reads and execution are not restricted, as with bubblewrap's
//!   read-only bind of `/`.
//! * **Network:** a seccomp filter that fails `socket()` with `EACCES` for every address family
//!   except `AF_UNIX` and `AF_NETLINK`, and fails `io_uring_setup` (io_uring can create sockets
//!   without the `socket` syscall).
//!
//! Both are applied in the child between `fork` and `exec` and are inherited by everything it
//! starts; `PR_SET_NO_NEW_PRIVS` makes that possible without privileges.
//!
//! Difference from the bubblewrap backend: there is no private `/tmp`. Only `$TMPDIR` (the
//! sandbox's own temp dir) is writable, so a program that writes to `/tmp` by name is refused.
//! The fallback needs Landlock ABI 3 (Linux 6.2): before that, `truncate(2)` is not covered
//! and could empty files outside the roots.

use std::ffi::CString;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

/// Oldest Landlock ABI the fallback accepts (the first one that covers truncation).
pub(crate) const MIN_ABI: i32 = 3;

const CREATE_RULESET_VERSION: libc::c_uint = 1;
const NO_FLAGS: libc::c_uint = 0;
const RULE_PATH_BENEATH: libc::c_int = 1;

const WRITE_FILE: u64 = 1 << 1;
const REMOVE_DIR: u64 = 1 << 4;
const REMOVE_FILE: u64 = 1 << 5;
const MAKE_CHAR: u64 = 1 << 6;
const MAKE_DIR: u64 = 1 << 7;
const MAKE_REG: u64 = 1 << 8;
const MAKE_SOCK: u64 = 1 << 9;
const MAKE_FIFO: u64 = 1 << 10;
const MAKE_BLOCK: u64 = 1 << 11;
const MAKE_SYM: u64 = 1 << 12;
/// ABI 2: rename or link across directories.
const REFER: u64 = 1 << 13;
/// ABI 3.
const TRUNCATE: u64 = 1 << 14;

/// Every right that changes the file system (all of them exist from ABI 3 on).
const WRITE_RIGHTS: u64 = WRITE_FILE
    | REMOVE_DIR
    | REMOVE_FILE
    | MAKE_CHAR
    | MAKE_DIR
    | MAKE_REG
    | MAKE_SOCK
    | MAKE_FIFO
    | MAKE_BLOCK
    | MAKE_SYM
    | REFER
    | TRUNCATE;
/// The rights that make sense for a rule on a single file.
const FILE_WRITE_RIGHTS: u64 = WRITE_FILE | TRUNCATE;

/// Device files every program expects to be able to write to.
const DEVICES: &[&str] = &["/dev/null", "/dev/zero", "/dev/full", "/dev/random", "/dev/urandom", "/dev/tty"];

#[repr(C)]
struct RulesetAttr {
    handled_access_fs: u64,
}

#[repr(C, packed)]
struct PathBeneathAttr {
    allowed_access: u64,
    parent_fd: i32,
}

/// The kernel's Landlock ABI version, or why Landlock cannot be used.
pub(crate) fn abi() -> Result<i32, String> {
    // SAFETY: a version query takes no pointer and no size.
    let v = unsafe {
        libc::syscall(
            libc::SYS_landlock_create_ruleset,
            std::ptr::null::<libc::c_void>(),
            0usize,
            CREATE_RULESET_VERSION,
        )
    };
    if v < 0 {
        let e = io::Error::last_os_error();
        return Err(match e.raw_os_error() {
            Some(libc::ENOSYS) => "this kernel has no Landlock (Linux 5.13 or newer is needed)".into(),
            Some(libc::EOPNOTSUPP) => "Landlock is switched off on this system (not in the `lsm=` boot list)".into(),
            _ => format!("Landlock is not usable: {e}"),
        });
    }
    Ok(v as i32)
}

/// Whether the network filter exists for this CPU architecture.
pub(crate) const NETWORK_FILTER: bool = seccomp::ARCH.is_some();

/// What the child applies to itself before `exec`.
pub(crate) struct Confinement {
    ruleset: OwnedFd,
    network_filter: Option<Vec<libc::sock_filter>>,
}

impl Confinement {
    /// Build the ruleset in the parent, so the child only has to make three system calls.
    /// `writable` are directories (ones that do not exist are skipped).
    pub(crate) fn new(writable: &[PathBuf], deny_network: bool) -> io::Result<Confinement> {
        let attr = RulesetAttr { handled_access_fs: WRITE_RIGHTS };
        // SAFETY: `attr` outlives the call and the size is its own.
        let fd = unsafe {
            libc::syscall(
                libc::SYS_landlock_create_ruleset,
                &attr as *const RulesetAttr,
                std::mem::size_of::<RulesetAttr>(),
                NO_FLAGS,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: a fresh descriptor that nothing else owns.
        let ruleset = unsafe { OwnedFd::from_raw_fd(fd as i32) };
        for dir in writable {
            allow(&ruleset, dir, WRITE_RIGHTS)?;
        }
        for dev in DEVICES {
            allow(&ruleset, Path::new(dev), FILE_WRITE_RIGHTS)?;
        }
        let network_filter = if deny_network { seccomp::deny_network() } else { None };
        Ok(Confinement { ruleset, network_filter })
    }

    /// Confine the calling process (the forked child). Only system calls: nothing here
    /// allocates or takes a lock, as required between `fork` and `exec`.
    pub(crate) fn apply(&self) -> io::Result<()> {
        // SAFETY: plain system calls on values owned by `self`.
        unsafe {
            let (on, unused): (libc::c_ulong, libc::c_ulong) = (1, 0);
            if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, on, unused, unused, unused) != 0 {
                return Err(io::Error::last_os_error());
            }
            if libc::syscall(libc::SYS_landlock_restrict_self, self.ruleset.as_raw_fd(), NO_FLAGS) != 0 {
                return Err(io::Error::last_os_error());
            }
            if let Some(filter) = &self.network_filter {
                let prog = libc::sock_fprog { len: filter.len() as libc::c_ushort, filter: filter.as_ptr() as *mut _ };
                if libc::prctl(libc::PR_SET_SECCOMP, libc::SECCOMP_MODE_FILTER as libc::c_ulong, &prog) != 0 {
                    return Err(io::Error::last_os_error());
                }
            }
        }
        Ok(())
    }
}

/// Allow `rights` below `path` (a missing path is not an error: there is nothing to allow).
fn allow(ruleset: &OwnedFd, path: &Path, rights: u64) -> io::Result<()> {
    let c = CString::new(path.as_os_str().as_bytes()).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    // SAFETY: `c` is a valid NUL-terminated path.
    let fd = unsafe { libc::open(c.as_ptr(), libc::O_PATH | libc::O_CLOEXEC) };
    if fd < 0 {
        let e = io::Error::last_os_error();
        return if e.kind() == io::ErrorKind::NotFound { Ok(()) } else { Err(e) };
    }
    // SAFETY: a fresh descriptor that nothing else owns.
    let target = unsafe { OwnedFd::from_raw_fd(fd) };
    let is_dir = std::fs::metadata(path).map(|m| m.is_dir()).unwrap_or(false);
    let attr = PathBeneathAttr {
        allowed_access: if is_dir { rights } else { rights & FILE_WRITE_RIGHTS },
        parent_fd: target.as_raw_fd(),
    };
    // SAFETY: `attr` outlives the call; both descriptors are open.
    let r = unsafe {
        libc::syscall(
            libc::SYS_landlock_add_rule,
            ruleset.as_raw_fd(),
            RULE_PATH_BENEATH,
            &attr as *const PathBeneathAttr,
            NO_FLAGS,
        )
    };
    if r != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

mod seccomp {
    //! A classic-BPF seccomp filter: no sockets except `AF_UNIX` / `AF_NETLINK`, no io_uring.

    /// `AUDIT_ARCH_*` of the architecture this binary is built for.
    pub(super) const ARCH: Option<u32> = if cfg!(target_arch = "x86_64") {
        Some(0xC000_003E)
    } else if cfg!(target_arch = "aarch64") {
        Some(0xC000_00B7)
    } else if cfg!(target_arch = "riscv64") {
        Some(0xC000_00F3)
    } else {
        None
    };

    // offsets into `struct seccomp_data`
    const NR: u32 = 0;
    const ARCH_OFFSET: u32 = 4;
    /// Low half of the first argument (all supported architectures are little-endian).
    const ARG0: u32 = 16;

    const ALLOW: u32 = libc::SECCOMP_RET_ALLOW;
    const DENY: u32 = libc::SECCOMP_RET_ERRNO | (libc::EACCES as u32 & 0xFFFF);

    fn stmt(code: u32, k: u32) -> libc::sock_filter {
        libc::sock_filter { code: code as u16, jt: 0, jf: 0, k }
    }

    fn jump(code: u32, k: u32, jt: u8, jf: u8) -> libc::sock_filter {
        libc::sock_filter { code: code as u16, jt, jf, k }
    }

    /// The filter, or `None` on an architecture it is not written for.
    pub(super) fn deny_network() -> Option<Vec<libc::sock_filter>> {
        let arch = ARCH?;
        let load = libc::BPF_LD | libc::BPF_W | libc::BPF_ABS;
        let jeq = libc::BPF_JMP | libc::BPF_JEQ | libc::BPF_K;
        let jge = libc::BPF_JMP | libc::BPF_JGE | libc::BPF_K;
        let ret = libc::BPF_RET | libc::BPF_K;
        // Jump targets are counted from the instruction after the jump.
        Some(vec![
            /* 0 */ stmt(load, ARCH_OFFSET),
            // a program of another architecture (32-bit on x86-64) has other syscall numbers:
            // it gets no syscalls at all rather than an unfiltered `socket`
            /* 1 */
            jump(jeq, arch, 0, 9),
            /* 2 */ stmt(load, NR),
            // x32 syscalls (x86-64 only; harmless elsewhere: no syscall number is that large)
            /* 3 */
            jump(jge, 0x4000_0000, 7, 0),
            /* 4 */ jump(jeq, libc::SYS_io_uring_setup as u32, 6, 0),
            /* 5 */ jump(jeq, libc::SYS_socket as u32, 0, 4),
            /* 6 */ stmt(load, ARG0),
            /* 7 */ jump(jeq, libc::AF_UNIX as u32, 2, 0),
            /* 8 */ jump(jeq, libc::AF_NETLINK as u32, 1, 0),
            /* 9 */ stmt(ret, DENY),
            /* 10 */ stmt(ret, ALLOW),
            /* 11 */ stmt(ret, DENY),
        ])
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// Run the filter the way the kernel would, for one syscall.
        fn verdict(filter: &[libc::sock_filter], arch: u32, nr: u32, arg0: u32) -> u32 {
            let (mut pc, mut acc) = (0usize, 0u32);
            loop {
                let i = filter[pc];
                let code = i.code as u32;
                pc += 1;
                if code == libc::BPF_LD | libc::BPF_W | libc::BPF_ABS {
                    acc = match i.k {
                        NR => nr,
                        ARCH_OFFSET => arch,
                        ARG0 => arg0,
                        other => panic!("load from offset {other}"),
                    };
                } else if code == libc::BPF_JMP | libc::BPF_JEQ | libc::BPF_K {
                    pc += if acc == i.k { i.jt } else { i.jf } as usize;
                } else if code == libc::BPF_JMP | libc::BPF_JGE | libc::BPF_K {
                    pc += if acc >= i.k { i.jt } else { i.jf } as usize;
                } else if code == libc::BPF_RET | libc::BPF_K {
                    return i.k;
                } else {
                    panic!("unexpected instruction {code:#x}");
                }
            }
        }

        #[test]
        fn only_local_sockets_get_through() {
            let Some(filter) = deny_network() else { return };
            let arch = ARCH.unwrap();
            let socket = libc::SYS_socket as u32;
            assert_eq!(verdict(&filter, arch, socket, libc::AF_INET as u32), DENY);
            assert_eq!(verdict(&filter, arch, socket, libc::AF_INET6 as u32), DENY);
            assert_eq!(verdict(&filter, arch, socket, libc::AF_PACKET as u32), DENY);
            assert_eq!(verdict(&filter, arch, socket, libc::AF_UNIX as u32), ALLOW);
            assert_eq!(verdict(&filter, arch, socket, libc::AF_NETLINK as u32), ALLOW);
            assert_eq!(verdict(&filter, arch, libc::SYS_io_uring_setup as u32, 0), DENY);
            // everything else is untouched
            for nr in [libc::SYS_read, libc::SYS_write, libc::SYS_openat, libc::SYS_execve, libc::SYS_connect] {
                assert_eq!(verdict(&filter, arch, nr as u32, libc::AF_INET as u32), ALLOW, "syscall {nr}");
            }
            // another architecture's syscall table, and x32 numbers, are refused wholesale
            assert_eq!(verdict(&filter, 0x4000_0003, 1, 0), DENY);
            assert_eq!(verdict(&filter, arch, 0x4000_0000 | socket, libc::AF_INET as u32), DENY);
        }
    }
}
