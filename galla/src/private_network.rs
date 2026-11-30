//! Linux pathname Unix socket scoping, in addition to the network namespace.
#![allow(unsafe_code)]

use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::CommandExt;
use std::process::Command;

use nix::libc;

pub const HELPER: &str = "/run/galla-isolated-payload";
pub const ARGUMENT: &str = "--internal-isolated-payload";
pub(crate) const SOCKET_DIRECTORIES: [&str; 2] = ["/tmp", "/run"];

const MAKE_SOCK: u64 = 1 << 9;
const REFER: u64 = 1 << 13;
const RESOLVE_UNIX: u64 = 1 << 16;

fn ruleset() -> io::Result<OwnedFd> {
    let access = RESOLVE_UNIX | REFER | MAKE_SOCK;
    // SAFETY: the kernel copies the one initialized u64 ruleset prefix. On
    // success it returns a fresh, close-on-exec ruleset descriptor.
    let fd = unsafe {
        libc::syscall(
            libc::SYS_landlock_create_ruleset,
            &raw const access,
            std::mem::size_of_val(&access),
            0_u32,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: this is the unique owner of the newly returned descriptor.
    Ok(unsafe { OwnedFd::from_raw_fd(fd as i32) })
}

/// Scope pathname socket connections after Bubblewrap sets up its mounts.
pub fn restrict_pathname_sockets() -> io::Result<()> {
    let rules = ruleset()?;
    // Landlock implicitly denies cross-directory rename/link unless REFER
    // is granted. Mount policy, not this socket domain, controls file access.
    add_path_rule(&rules, "/", REFER)?;
    // Busy host processes can connect to pathname sockets in shared mounts;
    // allow local sockets only on private tmpfs mounts with no host overlays.
    for path in SOCKET_DIRECTORIES {
        add_path_rule(&rules, path, MAKE_SOCK)?;
    }
    nix::sys::prctl::set_no_new_privs()?;
    // SAFETY: the descriptor names a live Landlock ruleset and flags are zero.
    if unsafe { libc::syscall(libc::SYS_landlock_restrict_self, rules.as_raw_fd(), 0_u32) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn add_path_rule(rules: &OwnedFd, path: &str, access: u64) -> io::Result<()> {
    let directory = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_PATH | libc::O_DIRECTORY)
        .open(path)?;
    #[repr(C, packed)]
    struct PathBeneath {
        access: u64,
        parent_fd: i32,
    }
    let attr = PathBeneath {
        access,
        parent_fd: directory.as_raw_fd(),
    };
    // SAFETY: the initialized packed attributes have the kernel's layout and
    // both FDs remain live while the kernel copies their values.
    if unsafe {
        libc::syscall(
            libc::SYS_landlock_add_rule,
            rules.as_raw_fd(),
            1_u32,
            &raw const attr,
            0_u32,
        )
    } < 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub(crate) fn retain_descriptors(command: &mut Command, descriptors: Vec<i32>) {
    // SAFETY: the child performs only async-signal-safe kernel calls and
    // reads errno on failure. The caller holds the allowlisted FDs until exec.
    unsafe {
        command.pre_exec(move || {
            if libc::syscall(
                libc::SYS_close_range,
                3_u32,
                u32::MAX,
                libc::CLOSE_RANGE_CLOEXEC,
            ) != 0
            {
                return Err(io::Error::last_os_error());
            }
            // Only explicitly selected descriptors may cross the exec. The
            // diagnostic pipe remains usable on error, then closes on exec.
            for fd in &descriptors {
                if libc::fcntl(*fd, libc::F_SETFD, 0) != 0 {
                    return Err(io::Error::last_os_error());
                }
            }
            Ok(())
        });
    }
}
