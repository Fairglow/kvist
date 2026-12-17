//! Sandbox request construction and execution.
//!
//! Every agent tool call becomes one closed version-one `SandboxRequest` in the
//! `Authoring` phase, reusing the shared `galla` protocol types so
//! the wire shape is identical to the runner's own contract. Execution spawns the
//! installed runner, supervises output, and fails closed whenever the sandbox is
//! unavailable rather than executing on the host.

use std::collections::BTreeMap;
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use galla::protocol::{
    Access, BackendIdentity, BackendKind, Grant, Identities, Network, NetworkMode, Phase, Purpose,
    Resources, SandboxRequest, Toolchain,
};
use galla::validation;
use sav::CancellationToken;
use sha2::{Digest, Sha256};

use crate::config::SandboxPaths;
use crate::error::{Error, Result, io_error};

/// The CLI argument that selects the version-one request mode on the runner.
const REQUEST_ARGUMENT: &str = "--kvist-sandbox-request-v1";
/// The accepted request protocol identifier.
const PROTOCOL_ID: &str = "kvist-sandbox-request-v1";
/// The single supported protocol version.
const PROTOCOL_VERSION: u32 = 1;
/// The maximum encoded request size before parsing.
const MAX_REQUEST_BYTES: usize = 1 << 20;
const MAX_PREFLIGHT_TIME: Duration = Duration::from_secs(120);

/// Reasonable, well-bounded execution limits for one tool call.
pub const fn default_resources() -> Resources {
    Resources {
        wall_time_ms: 120_000,
        max_output_bytes: 1 << 20,
        max_processes: 4096,
        max_files: 1 << 12,
        max_file_bytes: None,
        // RLIMIT_STACK: the `ulimit -s` knob. A generous explicit default so
        // the compiler thread-stack remedy (`RUST_MIN_STACK`) is effective;
        // bounded by the runner's safe maximum.
        max_stack_bytes: Some(1 << 25),
        max_scratch_bytes: 1 << 30,
        max_cache_bytes: None,
    }
}

/// Inputs needed to build one sandbox request.
#[derive(Debug, Clone)]
pub struct BuildRequest<'a> {
    /// The argv to execute inside the sandbox; `argv[0]` must be absolute.
    pub argv: &'a [String],
    /// The host working directory, granted read-write at the write root.
    pub working_directory: &'a Path,
    /// Regular non-link host context files to expose read-only at `/context/N`.
    /// Directories, missing paths, overlaps and unsupported entries fail closed.
    pub read_roots: &'a [PathBuf],
    /// Environment variables to forward, filtered for portable, safe names.
    pub environment: BTreeMap<String, String>,
    /// The tool authority policy, bound as the policy identity.
    pub policy: &'a crate::config::ToolPolicy,
    /// Execution resource limits.
    pub resources: Resources,
    /// The host home whose user-installed tool directories (`.cargo/bin`,
    /// `go/bin`, `.local/bin`) may mount read-only for the agent. `None`
    /// mounts none; production passes the resolved host home. User
    /// extensions are optional and never a roadblock.
    pub user_home: Option<&'a Path>,
}

impl Default for BuildRequest<'_> {
    fn default() -> Self {
        BuildRequest {
            argv: &[],
            working_directory: Path::new("/"),
            read_roots: &[],
            environment: BTreeMap::new(),
            policy: default_policy(),
            resources: default_resources(),
            user_home: None,
        }
    }
}

/// A process-wide default policy, giving [`BuildRequest::default`] a stable
/// reference instead of a dangling temporary.
static DEFAULT_POLICY: OnceLock<crate::config::ToolPolicy> = OnceLock::new();

fn default_policy() -> &'static crate::config::ToolPolicy {
    DEFAULT_POLICY.get_or_init(crate::config::ToolPolicy::default)
}

/// Generic outcome shared with the native runtime.
pub use sav::runtime::ToolOutcome;

/// The minimal grant representation required to build a request.
#[derive(Debug, Clone)]
struct GrantWire {
    source: String,
    destination: String,
    access: Access,
    purpose: Purpose,
    identity: String,
}

/// Builds a closed version-one `Authoring` phase request.
/// The user's tool directories the authoring sandbox mounts read-only when
/// each is a real canonical directory strictly outside the writable workspace:
/// the user's Cargo plug-ins and helpers, the user's Go-installed tools, and
/// the user's pip/local installs. Every tool the user installed stays
/// available to the agent on PATH; administrative trees are blocked and never
/// selected. Absent or ineligible directories are skipped silently, so user
/// extensions are never a roadblock.
fn user_tool_mounts(home: &Path, workdir: &Path) -> Vec<GrantWire> {
    let mut wires = Vec::new();
    for (relative, destination) in [
        (".cargo/bin", "/rust/user-cargo-bin"),
        ("go/bin", "/go/user-bin"),
        (".local/bin", "/local/user-bin"),
    ] {
        let source = home.join(relative);
        match std::fs::symlink_metadata(&source) {
            Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {}
            _ => continue,
        }
        let Ok(canonical) = source.canonicalize() else {
            continue;
        };
        if roots_overlap(&canonical, workdir) {
            continue;
        }
        wires.push(GrantWire {
            source: canonical.to_string_lossy().into_owned(),
            destination: destination.to_owned(),
            access: Access::ReadOnly,
            purpose: Purpose::Toolchain,
            identity: digest(&digest_input(
                b"user-tool-bin",
                canonical.to_string_lossy().as_bytes(),
            )),
        });
    }
    wires
}

pub fn build_request(sandbox: &SandboxPaths, request: &BuildRequest) -> Result<SandboxRequest> {
    build_request_cancellable(sandbox, request, &CancellationToken::new())
}

pub(crate) fn build_request_cancellable(
    sandbox: &SandboxPaths,
    request: &BuildRequest,
    cancellation: &CancellationToken,
) -> Result<SandboxRequest> {
    build_request_with_rust(sandbox, request, None, cancellation)
}

pub(crate) fn build_request_with_rust(
    sandbox: &SandboxPaths,
    request: &BuildRequest,
    rust: Option<&crate::toolchain::rust_environment::RustEnvironment>,
    cancellation: &CancellationToken,
) -> Result<SandboxRequest> {
    let preflight =
        Preflight::new(cancellation, request.resources.wall_time_ms).stage("runner_identity");
    preflight.check()?;
    let runner_identity = read_file_identity("sandbox runner", &sandbox.runner, &preflight)?;
    let preflight = preflight.stage("backend_identity");
    let backend_identity = backend_identity("sandbox backend", &sandbox.backend, &preflight)?;

    let workdir = request.working_directory.canonicalize().map_err(|source| {
        io_error(
            "canonicalize working directory for the sandbox",
            Some(&request.working_directory.to_string_lossy()),
            source,
        )
    })?;
    let runner = sandbox
        .runner
        .canonicalize()
        .map_err(|source| io_error("resolve installed sandbox runner", None, source))?;
    if runner.starts_with(&workdir) {
        return Err(Error::SandboxBuild {
            reason:
                "the independently installed sandbox runner must be outside the writable workspace"
                    .to_owned(),
        });
    }

    // The writable authoring grant maps the working directory to the write root.
    let write_root = request.policy.write_root.clone();
    if write_root.is_empty() || !write_root.starts_with('/') {
        return Err(Error::SandboxBuild {
            reason: "the write root must be a non-empty absolute path".to_owned(),
        });
    }
    let preflight = preflight.stage("workspace_scope");
    preflight.check()?;
    let authoring = grant(
        &workdir,
        &write_root,
        Access::ReadWrite,
        Purpose::Authoring,
        &digest_input(b"authoring", workdir.to_string_lossy().as_bytes()),
        &preflight,
    )?;

    // Read-only context grants for any declared read roots. A read root that
    // overlaps the write root would mount the same host path both read-write (as
    // the authoring scope) and read-only (as a context grant), so such an overlap
    // is rejected up front per the sandbox request contract. Destinations stay
    // disjoint, so the runner's overlap check also passes.
    let mut wires = vec![authoring];
    let preflight = preflight.stage("rust_resources");
    if let Some(rust) = rust {
        preflight.check()?;
        rust.validate(&workdir, cancellation)?;
        preflight.check()?;
        for resource in rust.grants() {
            let source = Path::new(&resource.source);
            if roots_overlap(source, &workdir) {
                return Err(Error::SandboxBuild {
                    reason: "Rust resources must be outside the writable workspace".into(),
                });
            }
            wires.push(GrantWire {
                source: resource.source,
                destination: resource.destination,
                access: resource.access,
                purpose: resource.purpose,
                identity: resource.identity,
            });
        }
    }
    let preflight = preflight.stage("context_identities");
    for (index, root) in request.read_roots.iter().enumerate() {
        preflight.check()?;
        let metadata = std::fs::symlink_metadata(root).map_err(|e| {
            io_error(
                "inspect declared read-only context file",
                Some(&root.to_string_lossy()),
                e,
            )
        })?;
        if !metadata.is_file() || metadata.file_type().is_symlink() {
            return Err(Error::SandboxBuild {
                reason: "read_roots supports regular non-link context files only, not directories"
                    .to_owned(),
            });
        }
        let canonical_root = root.canonicalize().map_err(|e| {
            io_error(
                "resolve declared read-only context file",
                Some(&root.to_string_lossy()),
                e,
            )
        })?;
        if roots_overlap(&canonical_root, &workdir) {
            return Err(Error::SandboxBuild {
                reason: "read-only context file overlaps the writable workspace".to_owned(),
            });
        }
        wires.push(build_context_grant(&canonical_root, index, &preflight)?);
    }
    // The user's installed tool directories mount read-only so every tool the
    // user installed (Cargo plug-ins, Go tools, pip/local installs) stays
    // available to the agent on PATH. They are optional: absent or ineligible
    // directories are skipped silently and never a roadblock.
    let user_tools = match request.user_home {
        Some(home) => user_tool_mounts(home, &workdir),
        None => Vec::new(),
    };
    for wire in &user_tools {
        if roots_overlap(std::path::Path::new(&wire.source), &workdir) {
            return Err(Error::SandboxBuild {
                reason: "user tool mounts must be outside the writable workspace".into(),
            });
        }
    }
    // The Rust lane may already mount the user Cargo bin at its own
    // destination; a duplicate declaration is rejected, so skip a user tool
    // whose destination any wired grant already declares.
    for wire in user_tools.iter().cloned() {
        if wires
            .iter()
            .any(|existing| existing.destination == wire.destination)
        {
            continue;
        }
        wires.push(wire);
    }
    if wires.is_empty() {
        return Err(Error::SandboxBuild {
            reason: "at least the authoring grant is required".to_owned(),
        });
    }
    let grants: Vec<Grant> = wires
        .iter()
        .map(|wire| Grant {
            source: wire.source.clone(),
            destination: wire.destination.clone(),
            access: wire.access,
            purpose: wire.purpose,
            identity: wire.identity.clone(),
        })
        .collect();

    let command_identity = digest(&digest_input(b"command", &join_argv(request.argv)));
    let toolchain_identity = rust
        .map(|rust| rust.identity().to_owned())
        .unwrap_or_else(|| digest(&digest_input(b"toolchain", b"/usr")));
    let mount_plan_identity = digest(&grant_plan_identity(&wires));

    let mut environment = filter_environment(&request.environment);
    if let Some(rust) = rust {
        environment.extend(rust.environment());
    }
    // Every user-installed tool destination stays on PATH so tools the user
    // installed resolve by name inside the sandbox. The Rust lane already
    // selects its own user Cargo bin; the generic destinations append here for
    // the other languages and for calls without a resolved Rust environment.
    {
        let path_value = environment
            .get("PATH")
            .map(String::as_str)
            .unwrap_or(crate::toolchain::SANDBOX_SYSTEM_PATH);
        let mut path: Vec<String> = path_value.split(':').map(str::to_owned).collect();
        for wire in &user_tools {
            let destination = wire.destination.as_str();
            if !path.iter().any(|entry| entry == destination) {
                path.push(destination.to_owned());
            }
        }
        environment.insert("PATH".to_owned(), path.join(":"));
    }

    let request = SandboxRequest {
        protocol: PROTOCOL_ID.to_owned(),
        protocol_version: PROTOCOL_VERSION,
        phase: Phase::Authoring,
        argv: request.argv.to_vec(),
        working_directory: write_root.clone(),
        environment,
        network: Network {
            mode: NetworkMode::Deny,
            allowed_sources: Vec::new(),
        },
        resources: request.resources,
        identities: Identities {
            runner: runner_identity,
            backend: backend_identity,
            policy: request.policy.identity(),
            toolchain: toolchain_identity.clone(),
            command: command_identity,
            mount_plan: mount_plan_identity,
        },
        toolchain: Toolchain::System {
            identity: toolchain_identity,
            root: "/usr".to_owned(),
        },
        grants: grants.clone(),
        cache: None,
        scratch: None,
        home: None,
    };

    // Validate locally before spawning so a malformed request fails fast and is
    // testable without the installed runner. The runner repeats these checks.
    let preflight = preflight.stage("request_validation");
    preflight.check()?;
    validation::validate(&request).map_err(|error| Error::SandboxBuild {
        reason: error.to_string(),
    })?;

    preflight.check()?;
    tracing::debug!(
        phase = ?request.phase,
        runner_identity = %request.identities.runner,
        backend_identity = %request.identities.backend.digest,
        toolchain_identity = %request.identities.toolchain,
        mount_plan_identity = %request.identities.mount_plan,
        grants = request.grants.len(),
        wall_time_ms = request.resources.wall_time_ms,
        max_output_bytes = request.resources.max_output_bytes,
        network = ?request.network.mode,
        elapsed_ms = preflight.started.elapsed().as_millis() as u64,
        "sandbox request validated"
    );
    for grant in &request.grants {
        tracing::trace!(
            source = %grant.source,
            destination = %grant.destination,
            access = ?grant.access,
            purpose = ?grant.purpose,
            identity = %grant.identity,
            "sandbox grant"
        );
    }
    for name in request.environment.keys() {
        tracing::trace!(name, "sandbox environment entry");
    }
    Ok(request)
}

struct Preflight<'a> {
    cancellation: &'a CancellationToken,
    started: Instant,
    limit: Duration,
    stage: &'static str,
    stage_started: Instant,
}

impl<'a> Preflight<'a> {
    fn new(cancellation: &'a CancellationToken, wall_time_ms: u64) -> Self {
        let started = Instant::now();
        Self {
            cancellation,
            started,
            limit: Duration::from_millis(wall_time_ms).min(MAX_PREFLIGHT_TIME),
            stage: "request",
            stage_started: started,
        }
    }

    fn stage(mut self, stage: &'static str) -> Self {
        self.stage = stage;
        self.stage_started = Instant::now();
        tracing::debug!(
            stage = %stage,
            elapsed_ms = self.stage_started.duration_since(self.started).as_millis() as u64,
            limit_ms = self.limit.as_millis() as u64,
            "sandbox preflight stage started"
        );
        self
    }

    fn check(&self) -> Result<()> {
        self.check_at(Instant::now())
    }

    fn check_at(&self, now: Instant) -> Result<()> {
        crate::executor::check_cancelled(self.cancellation)?;
        let elapsed = now.duration_since(self.started);
        if elapsed >= self.limit {
            return Err(Error::SandboxBuild {
                reason: format!(
                    "sandbox preflight exceeded its time budget; limit_ms={}, stage={}, elapsed_ms={}, stage_elapsed_ms={}; narrow the working directory or reduce context files",
                    self.limit.as_millis(),
                    self.stage,
                    elapsed.as_millis(),
                    now.duration_since(self.stage_started).as_millis(),
                ),
            });
        }
        Ok(())
    }
}

fn backend_identity(
    label: &str,
    path: &Path,
    preflight: &Preflight<'_>,
) -> Result<BackendIdentity> {
    let identity = read_file_identity(label, path, preflight)?;
    let canonical = path.canonicalize().map_err(|source| {
        io_error(
            &format!("canonicalize {label}"),
            Some(&path.to_string_lossy()),
            source,
        )
    })?;
    Ok(BackendIdentity {
        kind: BackendKind::Bubblewrap,
        path: canonical.to_string_lossy().into_owned(),
        digest: identity,
    })
}

fn read_file_identity(label: &str, path: &Path, preflight: &Preflight<'_>) -> Result<String> {
    preflight.check()?;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
        .open(path)
        .map_err(|source| {
            io_error(
                &format!("open {label}"),
                Some(&path.to_string_lossy()),
                source,
            )
        })?;
    let metadata = file.metadata().map_err(|source| {
        io_error(
            &format!("inspect {label}"),
            Some(&path.to_string_lossy()),
            source,
        )
    })?;
    if !metadata.file_type().is_file() {
        return Err(Error::SandboxUnavailable {
            runner: Some(path.to_string_lossy().into_owned()),
            reason: format!("{label} must be a regular non-link file"),
        });
    }
    let mut file = file.take(metadata.len());
    let mut hash = Sha256::new();
    let mut bytes = [0_u8; 65536];
    loop {
        preflight.check()?;
        let count = file.read(&mut bytes).map_err(|source| {
            io_error(
                &format!("read {label}"),
                Some(&path.to_string_lossy()),
                source,
            )
        })?;
        if count == 0 {
            break;
        }
        hash.update(&bytes[..count]);
    }
    preflight.check()?;
    Ok(format!("sha256:{}", hex::encode(hash.finalize())))
}

fn build_context_grant(root: &Path, index: usize, preflight: &Preflight<'_>) -> Result<GrantWire> {
    let destination = format!("/context/{index}");
    let identity = read_file_identity("read-only context file", root, preflight)?;
    Ok(GrantWire {
        source: root.to_string_lossy().into_owned(),
        destination,
        access: Access::ReadOnly,
        purpose: Purpose::Context,
        identity,
    })
}

fn filter_environment(provided: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    let mut environment = BTreeMap::new();
    environment.insert(
        "PATH".to_owned(),
        crate::toolchain::SANDBOX_SYSTEM_PATH.to_owned(),
    );
    // The runner mounts a private `/tmp` tmpfs in every sandbox, so it is the
    // only scratch area that is guaranteed to exist; tool homes and caches land
    // there and vanish with the short-lived sandbox.
    environment.insert("HOME".to_owned(), "/tmp".to_owned());
    for (name, value) in provided {
        if is_portable_name(name) && !is_dangerous_name(name) {
            environment.insert(name.clone(), value.clone());
        }
    }
    environment
}

fn is_portable_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    matches!(bytes.next(), Some(byte) if byte == b'_' || byte.is_ascii_alphabetic())
        && bytes.all(|byte| byte == b'_' || byte.is_ascii_alphanumeric())
}

fn is_dangerous_name(name: &str) -> bool {
    name.starts_with("LD_")
        || name.ends_with("_PROXY")
        || name == "NO_PROXY"
        || name.starts_with("GIT_")
        || name.starts_with("CARGO_SOURCE_")
        || name.starts_with("CARGO_REGISTRIES_")
        || name.starts_with("CARGO_HTTP_")
        || name == "CARGO_REGISTRY_TOKEN"
}

/// Spawns the installed runner with the request and supervises execution.
pub fn execute(
    sandbox: &SandboxPaths,
    request: &SandboxRequest,
    cancellation: &CancellationToken,
) -> Result<ToolOutcome> {
    crate::executor::check_cancelled(cancellation)?;
    let json = serde_json::to_vec(request).map_err(|source| Error::SandboxBuild {
        reason: format!("cannot serialize the sandbox request: {source}"),
    })?;
    if json.len() > MAX_REQUEST_BYTES {
        return Err(Error::SandboxBuild {
            reason: format!("the sandbox request exceeds the {MAX_REQUEST_BYTES}-byte limit"),
        });
    }

    let output_limit =
        usize::try_from(request.resources.max_output_bytes).map_err(|_| Error::SandboxBuild {
            reason: "the output limit is not representable on this platform".to_owned(),
        })?;
    let mut command = Command::new(&sandbox.runner);
    command.arg(REQUEST_ARGUMENT);
    let started = Instant::now();
    tracing::debug!(
        runner = %sandbox.runner.display(),
        backend = %sandbox.backend.display(),
        request_bytes = json.len(),
        wall_time_ms = request.resources.wall_time_ms,
        max_output_bytes = output_limit,
        "dispatching sandbox runner"
    );
    let outcome = crate::process::run(
        &mut command,
        Some(&json),
        Duration::from_millis(request.resources.wall_time_ms),
        output_limit,
        cancellation,
        |source| Error::SandboxUnavailable {
            runner: Some(sandbox.runner.to_string_lossy().into_owned()),
            reason: format!("spawn sandbox runner: {source}"),
        },
    )
    .inspect_err(|_| {
        tracing::error!(
            elapsed_ms = started.elapsed().as_millis() as u64,
            "sandbox runner supervision failed"
        );
    })?;
    tracing::debug!(
        elapsed_ms = started.elapsed().as_millis() as u64,
        exited = outcome.exited,
        status = ?outcome.status,
        stdout_bytes = outcome.stdout.len(),
        stderr_bytes = outcome.stderr.len(),
        timed_out = outcome.timed_out,
        output_limit_exceeded = outcome.output_limit_exceeded,
        cancelled = outcome.cancelled,
        failed = outcome.failed(),
        "sandbox runner completed"
    );
    Ok(outcome)
}

/// Resolves a bare program name to an absolute executable path by searching
/// `PATH`, then standard system directories.
pub fn resolve_executable(program: &str) -> Result<PathBuf> {
    let path = Path::new(program);
    if path.is_absolute() {
        if path.is_file() {
            return Ok(path.to_path_buf());
        }
        return Err(Error::SandboxUnavailable {
            runner: None,
            reason: format!("executable `{program}` does not exist"),
        });
    }
    if let Some(env_path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&env_path) {
            let candidate = dir.join(program);
            if candidate.is_file() {
                return Ok(candidate);
            }
        }
    }
    for directory in ["/usr/bin", "/bin", "/usr/local/bin"] {
        let candidate = Path::new(directory).join(program);
        if candidate.is_file() {
            return Ok(candidate);
        }
    }
    Err(Error::SandboxUnavailable {
        runner: None,
        reason: format!("could not resolve `{program}` on PATH"),
    })
}

// -- Request identity construction -------------------------------------------

fn grant(
    source: &Path,
    destination: &str,
    access: Access,
    purpose: Purpose,
    seed: &[u8],
    preflight: &Preflight<'_>,
) -> Result<GrantWire> {
    let metadata = std::fs::symlink_metadata(source)
        .map_err(|source| io_error("inspect grant source", Some(&source.to_string()), source))?;
    if metadata.file_type().is_symlink() {
        return Err(Error::SandboxBuild {
            reason: format!("grant source `{}` is a symbolic link", source.display()),
        });
    }

    let identity = if metadata.file_type().is_file() {
        read_file_identity("grant source", source, preflight)?
    } else {
        digest(&digest_input(b"dir", seed))
    };
    Ok(GrantWire {
        source: source.to_string_lossy().into_owned(),
        destination: destination.to_owned(),
        access,
        purpose,
        identity,
    })
}

fn grant_plan_identity(grants: &[GrantWire]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for grant in grants {
        bytes.extend_from_slice(grant.destination.as_bytes());
        bytes.push(b'\0');
        bytes.push(match grant.access {
            Access::ReadOnly => b'0',
            Access::ReadWrite => b'1',
        });
        bytes.push(match grant.purpose {
            Purpose::Context => b'0',
            Purpose::Authoring => b'1',
            Purpose::Scratch => b'2',
            Purpose::Toolchain => b'3',
            Purpose::Verification => b'4',
            Purpose::DependencyCache => b'5',
            Purpose::Lockfile => b'6',
            Purpose::Registry => b'7',
            Purpose::CargoConfig => b'8',
            Purpose::Runtime => b'9',
        });
        bytes.push(b'\0');
    }
    bytes
}

/// True when two paths are equal, or one contains the other, so a bind of the
/// same host directory under two different accesses would be contradictory.
fn roots_overlap(left: &Path, right: &Path) -> bool {
    left == right || left.strip_prefix(right).is_ok() || right.strip_prefix(left).is_ok()
}

fn digest_input(domain: &[u8], data: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(domain.len() + 1 + data.len());
    bytes.extend_from_slice(domain);
    bytes.push(b'\0');
    bytes.extend_from_slice(data);
    bytes
}

fn join_argv(argv: &[String]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for (index, entry) in argv.iter().enumerate() {
        if index > 0 {
            bytes.push(b'\0');
        }
        bytes.extend_from_slice(entry.as_bytes());
    }
    bytes
}

fn digest(data: &[u8]) -> String {
    format!("sha256:{}", hex::encode(Sha256::digest(data)))
}

#[cfg(test)]
mod preflight_tests {
    use super::*;
    use crate::tools::ToolPolicy;
    use std::sync::{Arc, Barrier};
    use std::thread;

    fn fixture(root: &Path, size: u64) -> (SandboxPaths, PathBuf) {
        let runner = root.join("runner");
        std::fs::File::create(&runner)
            .unwrap()
            .set_len(size)
            .unwrap();
        let backend = root.join("backend");
        std::fs::write(&backend, "backend").unwrap();
        let work = root.join("work");
        std::fs::create_dir(&work).unwrap();
        (
            SandboxPaths {
                runner,
                backend,
                limits: crate::config::SandboxLimits::default(),
            },
            work,
        )
    }

    #[test]
    fn identity_read_streams_more_than_256_mib_without_a_file_quota() {
        let root = tempfile::tempdir().unwrap();
        let (sandbox, work) = fixture(root.path(), (256 << 20) + 1);
        let policy = ToolPolicy::minimum();
        let argv = vec!["/bin/bash".into(), "-c".into(), "true".into()];
        let request = BuildRequest {
            argv: &argv,
            working_directory: &work,
            read_roots: &[],
            environment: BTreeMap::new(),
            policy: &policy,
            resources: default_resources(),
            user_home: None,
        };
        build_request(&sandbox, &request).unwrap();
    }

    #[test]
    fn cancellation_during_identity_read_prevents_request_dispatch() {
        let root = tempfile::tempdir().unwrap();
        let (sandbox, work) = fixture(root.path(), 128 << 20);
        let cancellation = CancellationToken::new();
        let trigger = cancellation.clone();
        let ready = Arc::new(Barrier::new(2));
        let worker_ready = ready.clone();
        let canceller = thread::spawn(move || {
            worker_ready.wait();
            thread::sleep(Duration::from_millis(1));
            trigger.cancel();
        });
        let policy = ToolPolicy::minimum();
        let argv = vec!["/bin/bash".into(), "-c".into(), "true".into()];
        let request = BuildRequest {
            argv: &argv,
            working_directory: &work,
            read_roots: &[],
            environment: BTreeMap::new(),
            policy: &policy,
            resources: default_resources(),
            user_home: None,
        };
        ready.wait();
        let result = build_request_cancellable(&sandbox, &request, &cancellation);
        canceller.join().unwrap();
        assert!(result.is_err(), "cancelled preflight returned a request");
    }

    #[test]
    fn workspace_topology_does_not_require_a_recursive_frozen_scope() {
        let root = tempfile::tempdir().unwrap();
        let (sandbox, work) = fixture(root.path(), 6);
        let mut path = work.clone();
        for _ in 0..129 {
            path.push("d");
            std::fs::create_dir(&path).unwrap();
        }
        std::os::unix::fs::symlink(root.path(), path.join("external")).unwrap();
        let policy = ToolPolicy::minimum();
        let argv = vec!["/bin/bash".into(), "-c".into(), "true".into()];
        build_request(
            &sandbox,
            &BuildRequest {
                argv: &argv,
                working_directory: &work,
                policy: &policy,
                ..BuildRequest::default()
            },
        )
        .unwrap();
    }

    #[test]
    fn request_preflight_honors_a_smaller_tool_wall_time() {
        let root = tempfile::tempdir().unwrap();
        let (sandbox, work) = fixture(root.path(), 128 << 20);
        let policy = ToolPolicy::minimum();
        let argv = vec!["/bin/bash".into(), "-c".into(), "true".into()];
        let request = BuildRequest {
            argv: &argv,
            working_directory: &work,
            policy: &policy,
            resources: Resources {
                wall_time_ms: 1,
                ..default_resources()
            },
            ..BuildRequest::default()
        };
        let error = build_request(&sandbox, &request).unwrap_err();
        assert!(error.to_string().contains("limit_ms=1"), "{error}");
        assert!(
            error.to_string().contains("stage=runner_identity"),
            "{error}"
        );
    }
}
