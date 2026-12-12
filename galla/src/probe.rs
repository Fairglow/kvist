#![forbid(unsafe_code)]
//! Verified capability probe for the version-one protocol with Bubblewrap backend.

use std::fs::File;
use std::io::Read;
use std::os::fd::AsRawFd;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

use crate::protocol::{
    BackendKind, BackendReference, Capabilities, ExecutableReference, Namespaces, PROBE_PROTOCOL,
    PROTOCOL_VERSION, SandboxProbe,
};

/// The outcome of a capability probe attempt.
pub enum ProbeOutcome {
    /// The backend was located and every capability confirmed.
    Confirmed(SandboxProbe),
    /// The probe could not confirm production capabilities.
    Unavailable {
        /// A specific, non-secret explanation.
        reason: String,
    },
}

/// Helper to compute the SHA256 digest of a file.
pub fn file_sha256(path: &Path) -> Result<String, std::io::Error> {
    let file = File::open(path)?;
    let length = file.metadata()?.len();
    let mut file = file.take(length);
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 8192];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(format!("sha256:{}", hex::encode(hasher.finalize())))
}

fn qualify_backend(backend: &Path) -> Result<(), String> {
    let directory = crate::enforcement::source::pin(Path::new("/usr"))?;
    let shell = Path::new("/bin/sh").canonicalize().map_err(|error| {
        format!("cannot locate the system shell for namespace qualification: {error}")
    })?;
    let executable = crate::enforcement::source::pin(&shell)?;
    let helper = File::open("/proc/self/exe")
        .map_err(|error| format!("cannot prepare network qualification: {error}"))?;
    let writable_bind = nix::unistd::dup(&directory)
        .map_err(|error| format!("cannot prepare descriptor-bind qualification: {error}"))?;
    for descriptor in [&directory, &executable] {
        nix::fcntl::fcntl(
            descriptor,
            nix::fcntl::FcntlArg::F_SETFD(nix::fcntl::FdFlag::empty()),
        )
        .map_err(|error| format!("cannot pass qualification source descriptors: {error}"))?;
    }
    let mut args = [
        "--clearenv",
        "--unshare-all",
        "--unshare-user",
        "--disable-userns",
        "--new-session",
        "--die-with-parent",
        "--proc",
        "/proc",
        "--dev",
        "/dev",
    ]
    .map(str::to_owned)
    .to_vec();
    crate::enforcement::system_layout::add_host_system_layout(&mut args)?;
    use crate::private_network::{ARGUMENT, HELPER};
    for directory in crate::private_network::SOCKET_DIRECTORIES {
        args.extend(["--tmpfs".into(), directory.into()]);
    }
    args.extend([
        "--ro-bind-fd".into(), directory.as_raw_fd().to_string(), "/usr".into(),
        "--ro-bind-fd".into(), executable.as_raw_fd().to_string(), "/probe-command".into(),
        "--bind-fd".into(), writable_bind.as_raw_fd().to_string(), "/probe-source".into(),
        "--remount-ro".into(), "/probe-source".into(),
        "--dir".into(), crate::context::SANDBOX_MARKER.into(),
        "--ro-bind-fd".into(), helper.as_raw_fd().to_string(), HELPER.into(),
        "--cap-drop".into(), "ALL".into(), "--".into(), HELPER.into(), ARGUMENT.into(), "/probe-command".into(), "-c".into(),
        format!("test ! -e /proc/self/fd/{} && test ! -e /proc/self/fd/{} && test ! -e /proc/self/fd/{}", directory.as_raw_fd(), executable.as_raw_fd(), writable_bind.as_raw_fd()),
    ]);
    let mut command = Command::new(backend);
    crate::private_network::retain_descriptors(
        &mut command,
        vec![
            directory.as_raw_fd(),
            executable.as_raw_fd(),
            writable_bind.as_raw_fd(),
            helper.as_raw_fd(),
        ],
    );
    let mut child = command
        .env_clear()
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .process_group(0)
        .spawn()
        .map_err(|error| {
            format!("cannot start namespace/descriptor-bind qualification: {error}")
        })?;
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() < Duration::from_secs(3) => {
                std::thread::sleep(Duration::from_millis(5));
            }
            result => {
                let pid = nix::unistd::Pid::from_raw(-(child.id() as i32));
                let killed = nix::sys::signal::kill(pid, nix::sys::signal::Signal::SIGKILL);
                let waited = child.wait();
                return Err(format!(
                    "namespace/descriptor-bind qualification did not complete within its supervised budget ({result:?}; cleanup: {killed:?}, {waited:?}); repair the installed backend or namespace permissions and retry"
                ));
            }
        }
    };
    if status.success() {
        return Ok(());
    }
    let mut diagnostic = Vec::new();
    if let Some(stderr) = child.stderr.take() {
        nix::fcntl::fcntl(
            &stderr,
            nix::fcntl::FcntlArg::F_SETFL(nix::fcntl::OFlag::O_NONBLOCK),
        )
        .map_err(|error| format!("cannot bound backend qualification diagnostic reads: {error}"))?;
        match stderr.take(4096).read_to_end(&mut diagnostic) {
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(error) => {
                return Err(format!(
                    "cannot read backend qualification diagnostic: {error}"
                ));
            }
        }
    }
    Err(format!(
        "native namespace/descriptor-bind qualification failed ({status}): {}; install Bubblewrap supporting --bind-fd/--ro-bind-fd and ensure namespaces are permitted; no unconfined fallback is used",
        String::from_utf8_lossy(&diagnostic)
    ))
}

/// Attempts to confirm the runner's production enforcement capabilities.
///
/// The probe is advisory: a confirmed outcome attests only that this
/// invocation confirmed the capabilities by actually executing the backend
/// under namespace isolation. It never enforces anything itself, and the
/// enforcement path re-locates and re-validates the backend independently.
/// When the `GALLA_TEST_BACKEND` override is set, the override is honored
/// here only (never by enforcement) so tests can prove the probe executes
/// the backend rather than inferring capabilities from `/proc/self/ns`.
pub fn probe() -> ProbeOutcome {
    if let Err(reason) = crate::context::require_host() {
        return ProbeOutcome::Unavailable { reason };
    }

    // A test-only backend override lets the probe exercise a non-trusted
    // executable (for example a failing stub) to prove the probe actually
    // executes the backend rather than inferring capabilities from
    // /proc/self/ns. It is honored only here, in the advisory capability
    // probe; the enforcement path re-locates and re-validates the backend
    // independently and never consults this variable.
    let bwrap_path = match std::env::var_os("GALLA_TEST_BACKEND") {
        Some(override_path) => PathBuf::from(override_path),
        None => match locate_backend() {
            Some(path) => path,
            None => {
                return ProbeOutcome::Unavailable {
                    reason: "no verified Bubblewrap backend is installed; the capability probe cannot be confirmed"
                        .to_owned(),
                };
            }
        },
    };
    if let Err(reason) = qualify_backend(&bwrap_path) {
        return ProbeOutcome::Unavailable { reason };
    }
    // Calculate the SHA256 of the bwrap executable
    let bwrap_digest = match file_sha256(&bwrap_path) {
        Ok(digest) => digest,
        Err(error) => {
            return ProbeOutcome::Unavailable {
                reason: format!("failed to read Bubblewrap binary to compute digest: {error}"),
            };
        }
    };

    // Locate and hash the current runner executable itself
    let runner_path = match std::env::current_exe() {
        Ok(path) => path,
        Err(error) => {
            return ProbeOutcome::Unavailable {
                reason: format!("failed to resolve current runner executable path: {error}"),
            };
        }
    };

    let runner_digest = match file_sha256(&runner_path) {
        Ok(digest) => digest,
        Err(error) => {
            return ProbeOutcome::Unavailable {
                reason: format!("failed to read current runner binary to compute digest: {error}"),
            };
        }
    };

    // qualify_backend already executed bwrap with --unshare-all and verified
    // that all namespace types can be created. If we reach this point, every
    // namespace capability is confirmed by actual execution, not by inspecting
    // /proc/self/ns which would only show the current process's namespace state.
    let namespaces = Namespaces {
        mount: true,
        network: true,
        pid: true,
        ipc: true,
        uts: true,
        user: true,
    };

    let capabilities = Capabilities {
        namespaces,
        new_session: true,
        parent_death_signal: true,
    };

    let response = SandboxProbe {
        protocol: PROBE_PROTOCOL.to_owned(),
        protocol_version: PROTOCOL_VERSION,
        runner: ExecutableReference {
            path: runner_path.to_string_lossy().into_owned(),
            digest: runner_digest,
        },
        backend: BackendReference {
            kind: BackendKind::Bubblewrap,
            path: bwrap_path.to_string_lossy().into_owned(),
            digest: bwrap_digest,
        },
        capabilities,
    };

    ProbeOutcome::Confirmed(response)
}

/// Locates a candidate Bubblewrap executable without executing it.
///
/// Validates that the discovered path resolves to a real file within a
/// trusted system directory, preventing symlink substitution attacks.
pub fn locate_backend() -> Option<PathBuf> {
    let direct = ["/usr/bin/bwrap", "/bin/bwrap", "/usr/local/bin/bwrap"];
    for candidate in direct {
        let path = Path::new(candidate);
        if let Some(valid) = validate_backend_path(path) {
            return Some(valid);
        }
    }
    let raw = std::env::var_os("PATH")?;
    for directory in std::env::split_paths(&raw) {
        let candidate = directory.join("bwrap");
        if let Some(valid) = validate_backend_path(&candidate) {
            return Some(valid);
        }
    }
    None
}

/// Validates a backend path, resolving symlinks and checking it's within a trusted
/// system directory. Returns the canonical path if valid, None otherwise.
fn validate_backend_path(path: &Path) -> Option<PathBuf> {
    // Resolve symlinks to get the real path
    let canonical = path.canonicalize().ok()?;

    // Ensure the resolved path is a regular file
    let metadata = canonical.metadata().ok()?;
    if !metadata.is_file() {
        return None;
    }

    // Validate the resolved path is within a trusted system directory
    // to prevent symlink substitution attacks
    let trusted_prefixes = ["/usr/", "/bin/", "/usr/local/"];
    let path_str = canonical.to_string_lossy();
    if !trusted_prefixes
        .iter()
        .any(|prefix| path_str.starts_with(prefix))
    {
        return None;
    }

    Some(canonical)
}
