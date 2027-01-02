//! Versioned, shell-free protocol for a project-selected sandbox runner.
//!
//! Execution policy:
//!   - On Linux: uses `execve` for direct binary execution with no shell,
//!     environment pollution, and no path traversal. The runner binary is
//!     copied to a secure, user-owned state directory before execution.
//!   - On non-Linux: uses `Command::spawn` with `env_clear()` as a fallback
//!     that still avoids shell interpretation. The same environment allowlist
//!     is enforced in both cases.

use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{self, Read, Write},
    os::fd::AsFd,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use nix::{
    errno::Errno,
    fcntl::{FcntlArg, OFlag, fcntl},
    sys::signal::{Signal, killpg},
    unistd::Pid,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{
    KvistError, Result,
    config::{
        MAX_SANDBOX_ENVIRONMENT_ENTRIES, MAX_SANDBOX_ENVIRONMENT_NAME_BYTES, SandboxConfig,
        VcsSelection,
    },
    vcs,
};

#[path = "sandbox/cargo_context.rs"]
mod cargo_context;
pub(crate) use cargo_context::stage_native_admission_workspace;
#[path = "sandbox/native_cargo.rs"]
mod native_cargo;
#[path = "sandbox/quality.rs"]
pub(crate) mod quality;
#[path = "sandbox/rust_environment.rs"]
mod rust_environment;

pub const PROTOCOL_VERSION: u32 = 1;
const REQUEST_PROTOCOL: &str = "kvist-sandbox-request-v1";
const PROBE_PROTOCOL: &str = "kvist-sandbox-probe-v1";
const PROBE_ARGUMENT: &str = "--kvist-sandbox-probe-v1";
const EXECUTE_ARGUMENT: &str = "--kvist-sandbox-request-v1";
const MAX_PROBE_BYTES: usize = 128 * 1024;
/// These producer bounds mirror `galla::protocol`: both sides accept
/// at most 2048 argv entries and 8192 bytes per argv/environment value.
const MAX_ARGV_ENTRIES: usize = 2048;
const MAX_REQUEST_VALUE_BYTES: usize = 8192;
const SUPERVISION_POLL_INTERVAL: Duration = Duration::from_millis(10);
const STREAM_DRAIN_BUDGET: usize = 128 * 1024;

/// Default resource bounds for a request field the caller does not specify.
const DEFAULT_MAX_PROCESSES: u64 = galla::protocol::MAX_PROCESSES;
const DEFAULT_MAX_FILES: u64 = 8192;
const DEFAULT_MAX_FILE_BYTES: u64 = 512 * 1024 * 1024;
/// Default payload stack size (32 MiB, `RLIMIT_STACK`). Mirrors the runner's
/// exec default: generous enough for compiler thread stacks (`RUST_MIN_STACK`)
/// yet bounded, so the mismatch is fixed rather than silently inherited.
const DEFAULT_MAX_STACK_BYTES: u64 = 32 * 1024 * 1024;
const DEFAULT_MAX_SCRATCH_BYTES: u64 = 1024 * 1024 * 1024;
const DEFAULT_WALL_TIME_MS: u64 = 15 * 60 * 1000;
const DEFAULT_MAX_OUTPUT_BYTES: u64 = 2 * 1024 * 1024;

/// Explicit safe maxima for each bounded resource limit. These MUST match the
/// runner's authoritative `protocol::MAX_*` constants: the runner rejects any
/// request whose limits exceed them, so the maerg never emits a request that
/// would exceed them and never saturates a converted value to `u64::MAX`.
const MAX_WALL_TIME_MS: u64 = 24 * 60 * 60 * 1000;
const MAX_OUTPUT_BYTES: u64 = 512 * 1024 * 1024;
const MAX_FILES: u64 = 1 << 21;
const MAX_FILE_BYTES: u64 = 16 * 1024 * 1024 * 1024;
const MAX_STACK_BYTES: u64 = galla::protocol::MAX_STACK_BYTES;
const MAX_SCRATCH_BYTES: u64 = 128 * 1024 * 1024 * 1024;

/// A fixed, short deadline applied to the capability probe so a hostile or
/// hung runner cannot block task startup indefinitely.
const PROBE_DEADLINE: Duration = Duration::from_secs(30);

const _: () = {
    assert!(DEFAULT_WALL_TIME_MS <= MAX_WALL_TIME_MS);
    assert!(DEFAULT_MAX_OUTPUT_BYTES <= MAX_OUTPUT_BYTES);
    assert!(DEFAULT_MAX_FILES <= MAX_FILES);
    assert!(DEFAULT_MAX_FILE_BYTES <= MAX_FILE_BYTES);
    assert!(DEFAULT_MAX_STACK_BYTES <= MAX_STACK_BYTES);
    assert!(DEFAULT_MAX_SCRATCH_BYTES <= MAX_SCRATCH_BYTES);
};

/// Component intent and record documents that must never be exposed inside a
/// writable ancestor. In an authoring phase each existing document is mounted
/// read-only at its own disjoint destination instead.
const COMPONENT_INTENT_DOCUMENTS: [&str; 5] = [
    "REQUIREMENTS.md",
    "CONTRACT.md",
    "DESIGN.md",
    "TODOS.yaml",
    "IMPL.md",
];

/// Conservative implementation and test roots an authoring agent may write.
/// Only these directories are granted read-write, and only when they exist as
/// real directories, so no writable ancestor exposes protected component state,
/// `.kvist`, `.git`, or child/peer implementation.
const AUTHORING_WRITABLE_ROOTS: [&str; 2] = ["src", "tests"];

/// The disjoint filesystem and network authority a request is issued under.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecutionPhase {
    /// An authoring agent that may write only its explicit implementation roots.
    Authoring,
    /// A build/test verification run with network denied and read-only inputs.
    Verification,
    /// A Cargo dependency acquisition with allowlisted package-source network.
    DependencyAcquisition,
}

impl ExecutionPhase {
    fn wire(self) -> &'static str {
        match self {
            ExecutionPhase::Authoring => "authoring",
            ExecutionPhase::Verification => "verification",
            ExecutionPhase::DependencyAcquisition => "dependency-acquisition",
        }
    }
}

/// Which runner stream a [`LiveStdoutSink`] chunk came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiveStream {
    /// Standard output.
    Stdout,
    /// Standard error. Cargo writes most of its progress and diagnostics here.
    Stderr,
}

/// A relay invoked with each runner stdout/stderr chunk as it is drained.
/// The stream is named so a live follower can present tool output as-is
/// without guessing which stream a chunk belongs to.
pub type LiveStdoutSink = Box<dyn FnMut(LiveStream, &[u8])>;

/// Host-side resource controls for the sandbox runner process.
#[derive(Default)]
pub struct ExecutionOptions {
    pub timeout: Option<Duration>,
    pub output_limit: Option<usize>,
    /// Optional relay invoked with each runner stdout/stderr chunk as it is
    /// drained; the bounded capture continues unchanged, so evidence and live
    /// output cannot diverge. Live output is a presentation-only echo: the
    /// returned [`ExecutionResult`] still holds the full captured output.
    pub live_stdout: Option<LiveStdoutSink>,
}

/// Bounded result returned by a sandbox runner request.
#[derive(Clone)]
pub struct ExecutionResult {
    pub output: std::process::Output,
    pub timed_out: bool,
    pub output_limit_exceeded: bool,
    /// True when the run was cancelled by SIGINT/SIGTERM.
    pub cancelled: bool,
}

impl ExecutionResult {
    pub(crate) fn process_limit_exceeded(&self) -> bool {
        !self.cancelled
            && !self.timed_out
            && !self.output_limit_exceeded
            && self.output.status.code() == Some(i32::from(galla::protocol::PROCESS_LIMIT_EXIT))
            && self
                .output
                .stderr
                .trim_ascii_end()
                .rsplit(|byte| *byte == b'\n')
                .next()
                == Some(galla::protocol::PROCESS_LIMIT_DIAGNOSTIC.as_bytes())
    }
}

#[cfg(test)]
#[test]
fn process_recovery_requires_the_runner_status_and_terminal_diagnostic() {
    use std::os::unix::process::ExitStatusExt;

    let diagnostic = galla::protocol::PROCESS_LIMIT_DIAGNOSTIC;
    let mut result = ExecutionResult {
        output: std::process::Output {
            status: std::process::ExitStatus::from_raw(3 << 8),
            stdout: Vec::new(),
            stderr: format!("compiler output\n{diagnostic}\n").into_bytes(),
        },
        timed_out: false,
        output_limit_exceeded: false,
        cancelled: false,
    };
    assert!(result.process_limit_exceeded());
    result.cancelled = true;
    assert!(!result.process_limit_exceeded());
    result.cancelled = false;
    result.output.status = std::process::ExitStatus::from_raw(101 << 8);
    assert!(!result.process_limit_exceeded());
    result.output.status = std::process::ExitStatus::from_raw(3 << 8);
    result.output.stderr.extend_from_slice(b"another failure\n");
    assert!(!result.process_limit_exceeded());
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum CargoParallelism {
    #[default]
    Normal,
    Serial,
}

/// Canonical, content-addressed identity of the trusted runner.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RunnerIdentity {
    pub canonical_path: String,
    pub digest: String,
}

/// Validates and identifies a runner without starting its capability probe.
pub fn runner_identity(
    config: &SandboxConfig,
    project_root: &Path,
    vcs_selection: VcsSelection,
) -> Result<RunnerIdentity> {
    identify_runner(config, project_root, vcs_selection).map(|(identity, _)| identity)
}

fn identify_runner(
    config: &SandboxConfig,
    project_root: &Path,
    vcs_selection: VcsSelection,
) -> Result<(RunnerIdentity, [PathBuf; 2])> {
    let (canonical_path, checkout_roots) = validate_runner(config, project_root, vcs_selection)?;
    // The runner can be a directory (containing probe/execute handlers) or a file.
    // If it is a directory, we compute the digest over the concatenation of its
    // handler scripts in a deterministic order. If it is a file, we read that file.
    let bytes = if canonical_path.is_dir() {
        // Directory runner: collect handler scripts in sorted order.
        let mut bytes = Vec::new();
        let entries = fs::read_dir(&canonical_path).map_err(|source| {
            sandbox_error(config, "read trusted sandbox runner directory", source)
        })?;
        let mut sorted_entries: Vec<_> = entries
            .filter_map(|entry| {
                entry.ok().and_then(|e| {
                    let path = e.path();
                    if path.is_file() { Some(path) } else { None }
                })
            })
            .collect();
        sorted_entries.sort_by(|a, b| a.file_name().cmp(&b.file_name()));
        for path in sorted_entries {
            if let Ok(contents) = fs::read(&path) {
                bytes.extend_from_slice(&contents);
            }
        }
        bytes
    } else {
        fs::read(&canonical_path)
            .map_err(|source| sandbox_error(config, "read trusted sandbox runner", source))?
    };
    Ok((
        RunnerIdentity {
            canonical_path: canonical_path.to_string_lossy().into_owned(),
            digest: format!("sha256:{}", hex::encode(Sha256::digest(bytes))),
        },
        checkout_roots,
    ))
}

/// Validates and identifies the configured enforcement backend executable.
///
/// The backend (Bubblewrap) is an approval-bound identity: this reads its bytes
/// from a regular, non-symlink file installed outside both the project root and
/// the selected VCS worktree, and returns its canonical path and content
/// digest. It never trusts a syntax-only digest claim; the identity is derived
/// from the on-disk bytes so approval binds the exact executable.
pub fn backend_identity(
    config: &SandboxConfig,
    project_root: &Path,
    vcs_selection: VcsSelection,
) -> Result<BackendIdentity> {
    let backend = Path::new(&config.backend);
    if !backend.is_absolute() {
        return Err(KvistError::SandboxUnavailable {
            runner: config.runner.clone(),
            reason: "the enforcement backend path must be absolute".to_owned(),
        });
    }
    let metadata = fs::symlink_metadata(backend)
        .map_err(|source| sandbox_error(config, "inspect approved enforcement backend", source))?;
    if metadata.file_type().is_symlink() || !metadata.file_type().is_file() {
        return Err(KvistError::SandboxUnavailable {
            runner: config.runner.clone(),
            reason: "the enforcement backend must be a regular non-symlink file".to_owned(),
        });
    }
    let canonical_project = project_root
        .canonicalize()
        .map_err(|source| sandbox_error(config, "canonicalize project root", source))?;
    let inspection = vcs::inspect(project_root, vcs_selection, Vec::new());
    let worktree_root =
        inspection
            .repository_root
            .ok_or_else(|| KvistError::SandboxUnavailable {
                runner: config.runner.clone(),
                reason: format!(
                    "cannot resolve the selected VCS worktree root: {}",
                    inspection.diagnostic.unwrap_or(inspection.summary)
                ),
            })?;
    let canonical_worktree = worktree_root.canonicalize().map_err(|source| {
        sandbox_error(config, "canonicalize selected VCS worktree root", source)
    })?;
    let canonical_backend = backend
        .canonicalize()
        .map_err(|source| sandbox_error(config, "canonicalize enforcement backend", source))?;
    if canonical_backend.starts_with(&canonical_project) {
        return Err(KvistError::SandboxUnavailable {
            runner: config.runner.clone(),
            reason: "the enforcement backend must be installed outside the project root".to_owned(),
        });
    }
    if canonical_backend.starts_with(&canonical_worktree) {
        return Err(KvistError::SandboxUnavailable {
            runner: config.runner.clone(),
            reason: "the enforcement backend must be installed outside the selected VCS worktree"
                .to_owned(),
        });
    }
    let bytes = fs::read(&canonical_backend)
        .map_err(|source| sandbox_error(config, "read approved enforcement backend", source))?;
    Ok(BackendIdentity {
        kind: "bubblewrap".to_owned(),
        path: canonical_backend.to_string_lossy().into_owned(),
        digest: digest_label(&bytes),
    })
}

/// Filesystem inputs only; this does not select policy, a runner, or runtime state.
#[derive(Clone, Copy)]
pub(crate) struct TaskSource<'a> {
    pub(crate) project_dir: &'a Path,
    pub(crate) component_dir: &'a Path,
}

#[derive(Clone, Copy)]
pub(crate) struct AuthoringWorkspace<'a> {
    pub(crate) source: TaskSource<'a>,
    pub(crate) suite: Option<&'a Path>,
}

impl<'a> AuthoringWorkspace<'a> {
    pub(crate) fn root(self) -> &'a Path {
        self.suite.unwrap_or(self.source.component_dir)
    }
}

/// Values that describe one program invocation inside the component sandbox.
pub struct ExecutionRequest<'a> {
    pub project_root: &'a Path,
    pub vcs_selection: VcsSelection,
    pub component_dir: &'a Path,
    /// The disjoint authority this invocation is issued under.
    pub phase: ExecutionPhase,
    pub program: &'a str,
    pub arguments: &'a [String],
    pub environment: BTreeMap<String, String>,
    pub read_only_mounts: &'a [ReadOnlyMount],
    /// A host directory exposed as the writable scratch at
    /// `CARGO_SCRATCH_DEST`. `None` keeps the established no-scratch shape.
    pub scratch_host_dir: Option<&'a Path>,
    /// The enforcement backend identity confirmed by the availability probe.
    pub backend: &'a BackendIdentity,
    /// The authenticated execution-approval digest bound as the request policy
    /// identity. This is the approved policy identity, not a locally computed
    /// unapproved hash.
    pub policy_identity: &'a str,
}

/// One host path (file or directory) exposed to the sandbox at a fixed
/// read-only path.
///
/// The identity is the content address bound to the approved mount plan. For a
/// single file it is derived from the file bytes; for a directory it is an
/// explicit identity supplied by the caller (for example the lock-file digest
/// of a vendored registry), so large directory trees are never hashed file by
/// file. `None` means the caller wants the identity derived from the source
/// bytes, as for a single file.
#[derive(Clone)]
pub struct ReadOnlyMount {
    pub source: PathBuf,
    pub destination: String,
    /// Explicit mount identity. `None` derives the identity from the source.
    pub identity: Option<String>,
}

impl ReadOnlyMount {
    /// One read-only mount whose identity is derived from the source bytes.
    pub fn file(source: impl Into<PathBuf>, destination: impl Into<String>) -> Self {
        Self {
            source: source.into(),
            destination: destination.into(),
            identity: None,
        }
    }

    /// One read-only mount carrying an explicit identity (used for directory
    /// sources, whose content is catalogued by an external identity rather than
    /// hashed file by file).
    pub fn directory(
        source: impl Into<PathBuf>,
        destination: impl Into<String>,
        identity: impl Into<String>,
    ) -> Self {
        Self {
            source: source.into(),
            destination: destination.into(),
            identity: Some(identity.into()),
        }
    }
}

/// The identity of the enforcement backend confirmed by the version-one probe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackendIdentity {
    pub kind: String,
    pub path: String,
    pub digest: String,
}

/// The parsed, capability-confirmed version-one probe response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SandboxProbe {
    pub runner_path: String,
    pub runner_digest: String,
    pub backend: BackendIdentity,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ProbeWire {
    protocol: String,
    protocol_version: u32,
    runner: ProbeExecutable,
    backend: ProbeBackend,
    capabilities: ProbeCapabilities,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ProbeExecutable {
    path: String,
    digest: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ProbeBackend {
    kind: String,
    path: String,
    digest: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ProbeCapabilities {
    namespaces: ProbeNamespaces,
    new_session: bool,
    parent_death_signal: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ProbeNamespaces {
    mount: bool,
    network: bool,
    pid: bool,
    ipc: bool,
    uts: bool,
    user: bool,
}

/// The closed, deterministically serialized version-one execution request.
#[derive(Debug, Serialize)]
struct SandboxRequest<'a> {
    protocol: &'static str,
    protocol_version: u32,
    phase: &'static str,
    argv: &'a [String],
    working_directory: &'a str,
    environment: &'a BTreeMap<String, String>,
    network: SandboxNetwork,
    resources: SandboxResources,
    identities: SandboxIdentities,
    grants: &'a [SandboxGrant],
    toolchain: SandboxToolchain,
    cache: Option<SandboxCache>,
    scratch: Option<SandboxScratch>,
}

#[derive(Debug, Serialize)]
struct SandboxNetwork {
    mode: &'static str,
    /// The deny-only sandbox contacts no source. Retained for wire-schema
    /// compatibility (the runner requires the field); always empty.
    allowed_sources: Vec<()>,
}

#[derive(Debug, Serialize)]
struct SandboxResources {
    wall_time_ms: u64,
    max_output_bytes: u64,
    max_processes: u64,
    max_files: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_file_bytes: Option<u64>,
    /// Payload stack size (`RLIMIT_STACK`, the `ulimit -s` knob) that the
    /// runner sets before the supervisor forks. Absent means no explicit
    /// stack cap; the value never exceeds the runner's safe maximum.
    #[serde(skip_serializing_if = "Option::is_none")]
    max_stack_bytes: Option<u64>,
    max_scratch_bytes: u64,
    /// Bound for a staged approved Cargo home, not read-only native data.
    #[serde(skip_serializing_if = "Option::is_none")]
    max_cache_bytes: Option<u64>,
}

#[derive(Debug, Serialize)]
struct SandboxIdentities {
    runner: String,
    backend: SandboxBackend,
    policy: String,
    toolchain: String,
    command: String,
    mount_plan: String,
}

#[derive(Debug, Serialize)]
struct SandboxBackend {
    kind: String,
    path: String,
    digest: String,
}

#[derive(Debug, Clone, Serialize)]
struct SandboxGrant {
    source: String,
    destination: String,
    access: &'static str,
    purpose: &'static str,
    identity: String,
}

/// Map a wire grant to the runner's typed `galla::protocol::Grant` so the
/// mount-plan identity can be computed with the runner's own canonical
/// encoding. The `access` and `purpose` strings are the exact kebab-case wire
/// names the runner's parser accepts, so the mapping is total.
fn wire_grant(grant: &SandboxGrant) -> Result<galla::protocol::Grant> {
    use galla::protocol::{Access, Purpose};
    let access = match grant.access {
        "read-only" => Access::ReadOnly,
        "read-write" => Access::ReadWrite,
        other => {
            return Err(KvistError::SandboxUnavailable {
                runner: "galla".to_owned(),
                reason: format!(
                    "unrecognized mount access {other:?} for grant on {}",
                    grant.destination
                ),
            });
        }
    };
    let purpose = match grant.purpose {
        "context" => Purpose::Context,
        "authoring" => Purpose::Authoring,
        "verification" => Purpose::Verification,
        "toolchain" => Purpose::Toolchain,
        "scratch" => Purpose::Scratch,
        "dependency-cache" => Purpose::DependencyCache,
        "lockfile" => Purpose::Lockfile,
        "registry" => Purpose::Registry,
        "cargo-config" => Purpose::CargoConfig,
        "runtime" => Purpose::Runtime,
        other => {
            return Err(KvistError::SandboxUnavailable {
                runner: "galla".to_owned(),
                reason: format!(
                    "unrecognized mount purpose {other:?} for grant on {}",
                    grant.destination
                ),
            });
        }
    };
    Ok(galla::protocol::Grant {
        source: grant.source.clone(),
        destination: grant.destination.clone(),
        access,
        purpose,
        identity: grant.identity.clone(),
    })
}

/// The approved toolchain for an execution, serialized to match
/// `galla::protocol::Toolchain` (`system` or `cargo`).
#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
enum SandboxToolchain {
    /// A generic system toolchain rooted at an approval-bound immutable root.
    System { identity: String, root: String },
    /// A usable Cargo toolchain: the immutable root (cargo, rustc, rustlib,
    /// linker) plus the exact cargo executable path that must live beneath it.
    Cargo {
        identity: String,
        root: String,
        cargo: String,
    },
}

/// A read-only approved Cargo-home endpoint used by offline Cargo verification.
#[derive(Debug, Serialize)]
#[serde(deny_unknown_fields)]
struct SandboxCacheEndpoint {
    destination: String,
    identity: String,
}

/// The Cargo home cache block for a Cargo-phase request. Shape mirrors
/// `galla::protocol::Cache`.
#[derive(Debug, Serialize)]
struct SandboxCache {
    cargo_home: String,
    registry: String,
    git: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    native: Option<SandboxNativeCache>,
    /// Writable Cargo-home endpoint (dependency acquisition).
    #[serde(skip_serializing_if = "Option::is_none")]
    writable: Option<SandboxCacheEndpoint>,
    /// Read-only approved Cargo-home endpoint (offline verification).
    #[serde(skip_serializing_if = "Option::is_none")]
    approved: Option<SandboxCacheEndpoint>,
    /// Isolated writable lockfile workspace (dependency acquisition).
    #[serde(skip_serializing_if = "Option::is_none")]
    lockfile: Option<SandboxLockfileWorkspace>,
    /// Cache-promotion intent (dependency acquisition).
    #[serde(skip_serializing_if = "Option::is_none")]
    promotion: Option<SandboxCachePromotion>,
}

#[derive(Debug, Serialize)]
struct SandboxNativeCache {
    #[serde(skip_serializing_if = "Option::is_none")]
    registry: Option<SandboxCacheEndpoint>,
    #[serde(skip_serializing_if = "Option::is_none")]
    git: Option<SandboxCacheEndpoint>,
    #[serde(skip_serializing_if = "Option::is_none")]
    registries: Option<Vec<SandboxNativeRegistryAlias>>,
}

#[derive(Debug, Serialize)]
struct SandboxNativeRegistryAlias {
    name: String,
    index_origin: String,
    protocol: SandboxNativeRegistryProtocol,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "lowercase")]
enum SandboxNativeRegistryProtocol {
    Git,
    Sparse,
}

/// The isolated writable lockfile workspace for a dependency-acquisition run.
#[derive(Debug, Serialize)]
struct SandboxLockfileWorkspace {
    destination: String,
    before_identity: String,
}

/// Pre-execution cache-promotion intent for a dependency-acquisition run.
#[derive(Debug, Serialize)]
struct SandboxCachePromotion {
    enabled: bool,
    source: String,
}

#[derive(Debug, Serialize)]
struct SandboxScratch {
    destination: &'static str,
    identity: String,
}

fn digest_label(bytes: &[u8]) -> String {
    format!("sha256:{}", hex::encode(Sha256::digest(bytes)))
}

/// The canonical identity of a resolved argv[0] executable.
struct ResolvedProgram {
    /// The canonical absolute normalized UTF-8 path of the executable.
    canonical_path: String,
}

/// Resolves argv[0] to an exact executable before the request is serialized.
///
/// A bare program name (no `/`) is resolved only against a `PATH` that is
/// explicitly present in the request environment; there is no ambient host
/// `PATH` fallback. An absolute program path is used directly. In both cases
/// the resolved target must be a regular, non-symlink, executable file, is
/// canonicalized to an absolute normalized UTF-8 path, and its exact bytes are
/// hashed. A relative program that contains a `/` is rejected as ambiguous.
///
/// The returned canonical path replaces argv[0] and its digest is the exact
/// content identity used for the conservative toolchain grant, so the runner's
/// parser (which requires a canonical absolute argv[0]) and the maerg producer
/// agree on the exact executable that will run.
fn resolve_program(
    config: &SandboxConfig,
    program: &str,
    environment: &BTreeMap<String, String>,
) -> Result<ResolvedProgram> {
    let unavailable = |reason: String| KvistError::SandboxUnavailable {
        runner: config.runner.clone(),
        reason,
    };

    let candidate = if program.contains('/') {
        let path = Path::new(program);
        if !path.is_absolute() {
            return Err(unavailable(format!(
                "argv[0] `{program}` must be an absolute path or a bare program name resolved via the request PATH"
            )));
        }
        path.to_path_buf()
    } else {
        if program.is_empty() {
            return Err(unavailable("argv[0] must not be empty".to_owned()));
        }
        let path_value = environment.get("PATH").ok_or_else(|| {
            unavailable(format!(
                "argv[0] `{program}` is a bare program name but the request environment declares no PATH to resolve it"
            ))
        })?;
        resolve_in_path(config, program, path_value)?
    };

    // Require a regular, non-symlink executable file at the exact submitted
    // location before resolving parent-directory links.
    let metadata = fs::symlink_metadata(&candidate).map_err(|source| {
        unavailable(format!(
            "cannot inspect argv[0] executable `{}`: {source}",
            candidate.display()
        ))
    })?;
    if metadata.file_type().is_symlink() || !metadata.file_type().is_file() {
        return Err(unavailable(format!(
            "argv[0] executable `{}` must be a regular non-symlink file",
            candidate.display()
        )));
    }
    if !is_executable(&metadata) {
        return Err(unavailable(format!(
            "argv[0] executable `{}` is not executable",
            candidate.display()
        )));
    }
    let canonical = candidate.canonicalize().map_err(|source| {
        unavailable(format!(
            "cannot canonicalize argv[0] executable `{}`: {source}",
            candidate.display()
        ))
    })?;
    // The canonicalized target must still be a regular non-symlink executable.
    let canonical_metadata = fs::symlink_metadata(&canonical).map_err(|source| {
        unavailable(format!(
            "cannot inspect canonical argv[0] executable `{}`: {source}",
            canonical.display()
        ))
    })?;
    if canonical_metadata.file_type().is_symlink() || !canonical_metadata.file_type().is_file() {
        return Err(unavailable(format!(
            "canonical argv[0] executable `{}` must be a regular non-symlink file",
            canonical.display()
        )));
    }
    if !is_executable(&canonical_metadata) {
        return Err(unavailable(format!(
            "canonical argv[0] executable `{}` is not executable",
            canonical.display()
        )));
    }
    let canonical_path = canonical
        .to_str()
        .ok_or_else(|| {
            unavailable(format!(
                "argv[0] executable `{}` is not valid UTF-8 for the sandbox manifest",
                canonical.display()
            ))
        })?
        .to_owned();
    Ok(ResolvedProgram { canonical_path })
}

/// Determines the toolchain root directory from an executable path.
///
/// For executables in a `bin/` subdirectory (e.g., `/home/user/.cargo/bin/cargo`),
/// the toolchain root is the parent of `bin/`. This ensures the full toolchain
/// including supporting binaries, standard libraries, and linkers is mounted.
///
/// If the executable is not in a `bin/` subdirectory, the parent directory is
/// used as the toolchain root (e.g., `/usr` for `/usr/bin/cargo` or `/opt/toolchain`
/// for `/opt/toolchain/rustc`).
fn toolchain_root_for_executable(config: &SandboxConfig, executable_path: &str) -> Result<String> {
    let path = Path::new(executable_path);
    let parent = path
        .parent()
        .ok_or_else(|| KvistError::SandboxUnavailable {
            runner: config.runner.clone(),
            reason: format!(
                "cannot determine parent of executable `{}` for toolchain root",
                executable_path
            ),
        })?;

    // If the executable is in a 'bin/' subdirectory, the toolchain root is the
    // parent of that 'bin/' directory. This covers user installations like
    // ~/.cargo/bin/cargo (toolchain root: ~/.cargo) and rustup installations.
    let root_path = if parent.file_name().and_then(|n| n.to_str()) == Some("bin") {
        parent
            .parent()
            .ok_or_else(|| KvistError::SandboxUnavailable {
                runner: config.runner.clone(),
                reason: format!(
                    "cannot determine toolchain root for executable in `{}`/bin",
                    parent.display()
                ),
            })?
    } else {
        parent
    };

    // Canonicalize the toolchain root so the runner accepts it.
    let canonical = root_path
        .canonicalize()
        .map_err(|e| sandbox_error(config, "canonicalize toolchain root", e))?;
    Ok(canonical
        .to_str()
        .ok_or_else(|| KvistError::SandboxUnavailable {
            runner: config.runner.clone(),
            reason: "canonicalized toolchain root is not valid UTF-8".to_owned(),
        })?
        .to_owned())
}

/// Toolchain roots the runner accepts as a *recognized* read-only system
/// grant (its `is_system_grant` rule): the destination must be exactly one of
/// these, bound at the same source. The runner already binds the whole system
/// layout read-only, so it skips re-binding a recognized system grant.
const SYSTEM_TOOLCHAIN_ROOTS: [&str; 2] = ["/usr", "/usr/local"];
/// The host system prefixes the runner binds read-only for every request
/// (`galla`'s `add_host_system_layout` / `reserved_launch_path`). A toolchain
/// root strictly inside one of these is already reachable in the sandbox, so
/// it must not be re-granted.
const RESERVED_SYSTEM_PREFIXES: [&str; 5] = ["/usr", "/lib", "/lib64", "/bin", "/sbin"];

/// Whether a derived toolchain root may be emitted as an explicit read-only
/// toolchain grant, mirroring the runner's reserved-layout and system-grant
/// rules. A root equal to a recognized system grant (`/usr`, `/usr/local`) is
/// emitted as before (the runner skips it, since that layout is already bound);
/// a root strictly inside the bound system layout is *not* emitted, because it
/// is already reachable and the runner would refuse it as an overlap of the
/// reserved layout; any other root (for example an `/opt` or `~/.rustup`
/// install) is emitted normally.
fn may_emit_toolchain_grant(destination: &str) -> bool {
    if SYSTEM_TOOLCHAIN_ROOTS.contains(&destination) {
        return true;
    }
    let inside_layout = RESERVED_SYSTEM_PREFIXES.iter().any(|prefix| {
        destination == *prefix
            || destination
                .strip_prefix(prefix)
                .is_some_and(|suffix| suffix.starts_with('/'))
    });
    !inside_layout
}

/// Resolves a bare program name against an explicit `PATH` value, returning the
/// first entry that is a regular, non-symlink, executable file.
fn resolve_in_path(config: &SandboxConfig, program: &str, path_value: &str) -> Result<PathBuf> {
    for directory in path_value.split(':') {
        if directory.is_empty() {
            continue;
        }
        let candidate = Path::new(directory).join(program);
        match fs::symlink_metadata(&candidate) {
            Ok(metadata)
                if metadata.file_type().is_file()
                    && !metadata.file_type().is_symlink()
                    && is_executable(&metadata) =>
            {
                return Ok(candidate);
            }
            _ => {}
        }
    }
    Err(KvistError::SandboxUnavailable {
        runner: config.runner.clone(),
        reason: format!(
            "argv[0] `{program}` could not be resolved to a regular executable via the request PATH"
        ),
    })
}

/// Returns true when a file's mode grants any execute permission.
fn is_executable(metadata: &fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    metadata.permissions().mode() & 0o111 != 0
}

/// Canonicalizes a grant source path to an absolute, normalized UTF-8 string so
/// the producer never emits a non-canonical (`.`/`..`/duplicate-separator)
/// source that the runner's parser would reject.
fn canonical_source_str(
    config: &SandboxConfig,
    source: &Path,
    description: &'static str,
) -> Result<String> {
    let canonical = source
        .canonicalize()
        .map_err(|source_error| sandbox_path_error(config, description, source, source_error))?;
    canonical
        .to_str()
        .map(str::to_owned)
        .ok_or_else(|| KvistError::SandboxUnavailable {
            runner: config.runner.clone(),
            reason: format!("{description}: path is not valid UTF-8 for the sandbox manifest"),
        })
}

/// Converts a wall-clock deadline to bounded milliseconds, failing closed on
/// overflow or on a value that exceeds the safe maximum rather than saturating.
fn bounded_millis(config: &SandboxConfig, limit: Duration) -> Result<u64> {
    let millis = u64::try_from(limit.as_millis()).map_err(|_| KvistError::SandboxUnavailable {
        runner: config.runner.clone(),
        reason: "requested wall-time limit overflows the protocol's u64 milliseconds field"
            .to_owned(),
    })?;
    if millis > MAX_WALL_TIME_MS {
        return Err(KvistError::SandboxUnavailable {
            runner: config.runner.clone(),
            reason: format!(
                "requested wall-time limit of {millis} ms exceeds the safe maximum of {MAX_WALL_TIME_MS} ms"
            ),
        });
    }
    Ok(millis)
}

/// Converts an output byte limit to a bounded u64, failing closed on overflow or
/// on a value that exceeds the safe maximum rather than saturating.
fn bounded_output_bytes(config: &SandboxConfig, limit: usize) -> Result<u64> {
    let bytes = u64::try_from(limit).map_err(|_| KvistError::SandboxUnavailable {
        runner: config.runner.clone(),
        reason: "requested output limit overflows the protocol's u64 bytes field".to_owned(),
    })?;
    if bytes > MAX_OUTPUT_BYTES {
        return Err(KvistError::SandboxUnavailable {
            runner: config.runner.clone(),
            reason: format!(
                "requested output limit of {bytes} bytes exceeds the safe maximum of {MAX_OUTPUT_BYTES} bytes"
            ),
        });
    }
    Ok(bytes)
}

/// Builds the conservative authoring grant set: every existing component intent
/// document is mounted read-only at its own disjoint destination, and only the
/// recognized implementation and test roots are granted read-write. The whole
/// component directory is never mounted read-write, so no writable ancestor
/// exposes `REQUIREMENTS.md`, `CONTRACT.md`, `DESIGN.md`, `TODOS.yaml`,
/// `IMPL.md`, `.kvist`, `.git`, or child/peer implementation. When no safe
/// writable root can be represented, this fails closed rather than granting the
/// component root.
fn append_authoring_grants(
    config: &SandboxConfig,
    intent_dir: &Path,
    source_dir: &Path,
    project_root: &Path,
    grants: &mut Vec<SandboxGrant>,
) -> Result<()> {
    for document in COMPONENT_INTENT_DOCUMENTS {
        let source = intent_dir.join(document);
        match fs::symlink_metadata(&source) {
            Ok(metadata) if metadata.file_type().is_file() => {
                let source_str = canonical_source_str(
                    config,
                    &source,
                    "canonicalize component intent document for sandbox context",
                )?;
                let identity = match fs::read(&source) {
                    Ok(bytes) => digest_label(&bytes),
                    Err(source_error) => {
                        return Err(sandbox_error(
                            config,
                            "read component intent document for sandbox context",
                            source_error,
                        ));
                    }
                };
                grants.push(SandboxGrant {
                    source: source_str,
                    destination: format!("/workspace/component/{document}"),
                    access: "read-only",
                    purpose: "context",
                    identity,
                });
            }
            Ok(_) => {
                return Err(KvistError::SandboxUnavailable {
                    runner: config.runner.clone(),
                    reason: format!(
                        "component intent document `{document}` must be a regular non-link file"
                    ),
                });
            }
            Err(source_error) => {
                return Err(sandbox_error(
                    config,
                    "inspect component intent document for sandbox context",
                    source_error,
                ));
            }
        }
    }

    let mut writable_roots = 0_usize;
    for root in AUTHORING_WRITABLE_ROOTS {
        let source = source_dir.join(root);
        match fs::symlink_metadata(&source) {
            Ok(metadata) if metadata.file_type().is_dir() => {
                let source_str = canonical_source_str(
                    config,
                    &source,
                    "canonicalize authoring root for sandbox context",
                )?;
                grants.push(SandboxGrant {
                    source: source_str.clone(),
                    destination: format!("/workspace/component/{root}"),
                    access: "read-write",
                    purpose: "authoring",
                    identity: digest_label(format!("kvist-authoring-root:{source_str}").as_bytes()),
                });
                writable_roots += 1;
            }
            Ok(_) => {
                return Err(KvistError::SandboxUnavailable {
                    runner: config.runner.clone(),
                    reason: format!(
                        "authoring root `{root}` must be a real directory when present"
                    ),
                });
            }
            Err(source_error) if source_error.kind() == io::ErrorKind::NotFound => {}
            Err(source_error) => {
                return Err(sandbox_error(
                    config,
                    "inspect authoring root for sandbox context",
                    source_error,
                ));
            }
        }
    }

    if writable_roots == 0 {
        return Err(KvistError::SandboxUnavailable {
            runner: config.runner.clone(),
            reason: "no safe authoring root (an implementation or test directory) exists; refusing to grant the component root read-write".to_owned(),
        });
    }
    // Top-level benchmarks for this component are read-only context:
    // developers, reviewers, and repair workers can consult them, but
    // benchmark authoring stays with the component's own `benches/`
    // until a project-level writable grant exists. Only a real
    // directory named after the component is granted; anything else
    // (missing, a file, a link) is simply absent.
    if let Some(name) = source_dir.file_name().and_then(|name| name.to_str()) {
        let benchmarks = project_root.join("benchmarks").join(name);
        if let Ok(metadata) = fs::symlink_metadata(&benchmarks)
            && metadata.file_type().is_dir()
        {
            let source_str = canonical_source_str(
                config,
                &benchmarks,
                "canonicalize benchmarks area for sandbox context",
            )?;
            grants.push(SandboxGrant {
                source: source_str.clone(),
                destination: "/workspace/benchmarks".to_owned(),
                access: "read-only",
                purpose: "context",
                identity: digest_label(format!("kvist-benchmarks:{source_str}").as_bytes()),
            });
        }
    }
    Ok(())
}

/// Validates that the configured runner is reachable and confirms its
/// version-one deny-network Bubblewrap-backed isolation probe before task
/// state is changed. Returns the parsed backend identity for request binding.
pub fn ensure_available(
    config: &SandboxConfig,
    project_root: &Path,
    vcs_selection: VcsSelection,
    expected_runner: &RunnerIdentity,
    expected_backend: &BackendIdentity,
) -> Result<SandboxProbe> {
    tracing::debug!(runner = %config.runner, "probing sandbox runner availability");
    let launch = checked_runner_launch(config, project_root, vcs_selection, expected_runner)?;
    let result = run_launched_bounded(
        &launch,
        config,
        PROBE_ARGUMENT,
        None,
        Some(PROBE_DEADLINE),
        Some(MAX_PROBE_BYTES),
        None,
    )?;
    let ExecutionResult {
        output,
        timed_out,
        output_limit_exceeded,
        cancelled,
    } = result;
    if cancelled {
        return Err(KvistError::SandboxUnavailable {
            runner: config.runner.clone(),
            reason: "the sandbox availability probe was interrupted before it could attest"
                .to_owned(),
        });
    }
    if timed_out {
        return Err(KvistError::SandboxUnavailable {
            runner: config.runner.clone(),
            reason: "the sandbox availability probe exceeded its deadline".to_owned(),
        });
    }
    if output_limit_exceeded {
        return Err(KvistError::SandboxUnavailable {
            runner: config.runner.clone(),
            reason: "the runner probe response exceeded the accepted size bound".to_owned(),
        });
    }
    if !output.status.success() {
        return Err(KvistError::SandboxUnavailable {
            runner: config.runner.clone(),
            reason: "the runner did not confirm the version-one isolation probe".to_owned(),
        });
    }
    if !output.stderr.is_empty() {
        return Err(KvistError::SandboxUnavailable {
            runner: config.runner.clone(),
            reason:
                "the runner probe emitted diagnostics on standard error despite reporting success"
                    .to_owned(),
        });
    }
    if output.stdout.len() > MAX_PROBE_BYTES {
        return Err(KvistError::SandboxUnavailable {
            runner: config.runner.clone(),
            reason: "the runner probe response exceeded the accepted size bound".to_owned(),
        });
    }
    let probe: ProbeWire =
        serde_json::from_slice(&output.stdout).map_err(|error| KvistError::SandboxUnavailable {
            runner: config.runner.clone(),
            reason: format!("the runner probe response is not a valid version-one object: {error}"),
        })?;
    if probe.protocol != PROBE_PROTOCOL || probe.protocol_version != PROTOCOL_VERSION {
        return Err(KvistError::SandboxUnavailable {
            runner: config.runner.clone(),
            reason: "the runner probe declared an unsupported protocol or version".to_owned(),
        });
    }
    if probe.backend.kind != "bubblewrap" {
        return Err(KvistError::SandboxUnavailable {
            runner: config.runner.clone(),
            reason: "the runner probe did not confirm a Bubblewrap enforcement backend".to_owned(),
        });
    }
    let namespaces = &probe.capabilities.namespaces;
    let confirmed = namespaces.mount
        && namespaces.network
        && namespaces.pid
        && namespaces.ipc
        && namespaces.uts
        && namespaces.user
        && probe.capabilities.new_session
        && probe.capabilities.parent_death_signal;
    if !confirmed {
        return Err(KvistError::SandboxUnavailable {
            runner: config.runner.clone(),
            reason:
                "the runner probe did not confirm the required namespace and session capabilities"
                    .to_owned(),
        });
    }
    validate_probe_digest(config, &probe.runner.digest, "runner")?;
    validate_probe_digest(config, &probe.backend.digest, "backend")?;
    // The runner's canonical path and digest are already bound by
    // `checked_runner_launch`; here the probe additionally confirms the running
    // process reports the approved runner digest and the approval-bound backend
    // kind, path, and digest. The runner path reported by the probe is the
    // descriptor-bound launch path, so only its content digest is compared.
    if probe.runner.digest != expected_runner.digest {
        return Err(KvistError::SandboxUnavailable {
            runner: config.runner.clone(),
            reason: "the runner probe reported a runner digest that does not match the approved runner identity".to_owned(),
        });
    }
    if probe.backend.kind != expected_backend.kind
        || probe.backend.path != expected_backend.path
        || probe.backend.digest != expected_backend.digest
    {
        return Err(KvistError::SandboxUnavailable {
            runner: config.runner.clone(),
            reason: "the runner probe reported an enforcement backend kind, path, or digest that does not match the approved backend identity".to_owned(),
        });
    }
    let sandbox_probe = SandboxProbe {
        runner_path: probe.runner.path,
        runner_digest: probe.runner.digest,
        backend: BackendIdentity {
            kind: probe.backend.kind,
            path: probe.backend.path,
            digest: probe.backend.digest,
        },
    };
    tracing::debug!(
        runner = %config.runner,
        backend = %sandbox_probe.backend.path,
        digest = %sandbox_probe.backend.digest,
        "sandbox probe confirmed availability"
    );
    Ok(sandbox_probe)
}

fn validate_probe_digest(config: &SandboxConfig, value: &str, label: &str) -> Result<()> {
    let valid = value.strip_prefix("sha256:").is_some_and(|hex| {
        hex.len() == 64
            && hex
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    });
    if !valid {
        return Err(KvistError::SandboxUnavailable {
            runner: config.runner.clone(),
            reason: format!("the runner probe {label} digest is not a canonical sha256 digest"),
        });
    }
    Ok(())
}

/// Executes a program through the configured runner without host fallback.
pub fn execute(
    config: &SandboxConfig,
    request: ExecutionRequest<'_>,
    expected_runner: &RunnerIdentity,
) -> Result<std::process::Output> {
    execute_with_timeout(
        config,
        request,
        ExecutionOptions::default(),
        expected_runner,
    )
    .map(|result| result.output)
}

/// Executes a request with an optional runner deadline. A timeout terminates
/// the runner rather than retrying or invoking the requested program on host.
pub fn execute_with_timeout(
    config: &SandboxConfig,
    request: ExecutionRequest<'_>,
    options: ExecutionOptions,
    expected_runner: &RunnerIdentity,
) -> Result<ExecutionResult> {
    execute_with_timeout_inner(config, request, options, expected_runner, None, None)
}

/// Executes an approved effect with an explicit run-owner cancellation token.
/// Cancellation terminates its process group without implying rollback.
pub fn execute_with_cancellation(
    config: &SandboxConfig,
    request: ExecutionRequest<'_>,
    options: ExecutionOptions,
    expected_runner: &RunnerIdentity,
    cancellation: &sav::CancellationToken,
) -> Result<ExecutionResult> {
    execute_with_timeout_inner(
        config,
        request,
        options,
        expected_runner,
        Some(cancellation),
        None,
    )
}

pub(crate) fn execute_task_effect(
    config: &SandboxConfig,
    request: ExecutionRequest<'_>,
    options: ExecutionOptions,
    expected_runner: &RunnerIdentity,
    cancellation: &sav::CancellationToken,
    workspace: AuthoringWorkspace<'_>,
) -> Result<ExecutionResult> {
    execute_with_timeout_inner(
        config,
        request,
        options,
        expected_runner,
        Some(cancellation),
        Some(workspace),
    )
}

fn authoring_cargo_context(
    config: &SandboxConfig,
    project: &Path,
    component: &Path,
    started: Instant,
) -> Result<Option<cargo_context::CargoContext>> {
    let result = match fs::symlink_metadata(component.join("Cargo.toml")) {
        Ok(metadata) if metadata.is_file() => {
            cargo_context::prepare(config, project, component, started).map(Some)
        }
        Ok(_) => Err(invalid_request_input(
            config,
            "component Cargo.toml must be a regular non-link file",
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(sandbox_error(
            config,
            "inspect component Rust manifest",
            error,
        )),
    };
    result.map_err(|source| KvistError::AuthoringCargoContextUnavailable {
        component: component.to_owned(),
        workspace: project.to_owned(),
        source: Box::new(source),
    })
}

pub(crate) fn preflight_authoring_request(
    config: &SandboxConfig,
    request: ExecutionRequest<'_>,
    options: &ExecutionOptions,
    expected_runner: &RunnerIdentity,
    workspace: Option<AuthoringWorkspace<'_>>,
) -> Result<()> {
    prepare_execution_request(config, &request, options, expected_runner, workspace)?
        .validate_authoring(request.component_dir)
}

fn execute_with_timeout_inner(
    config: &SandboxConfig,
    request: ExecutionRequest<'_>,
    options: ExecutionOptions,
    expected_runner: &RunnerIdentity,
    cancellation: Option<&sav::CancellationToken>,
    workspace: Option<AuthoringWorkspace<'_>>,
) -> Result<ExecutionResult> {
    if cancellation.is_some_and(sav::CancellationToken::is_cancelled) {
        return Err(KvistError::Sav(sav::Error::Cancelled));
    }
    let prepared =
        prepare_execution_request(config, &request, &options, expected_runner, workspace)?;
    if prepared.rust.is_some()
        || workspace.is_some_and(|workspace| {
            workspace.suite.is_some() || workspace.source.component_dir != request.component_dir
        })
    {
        prepared.validate_authoring(request.component_dir)?;
    }

    // Revalidate the approval-bound backend and bind the approved runner
    // immediately before launch, independently of request preflight.
    let current_backend = backend_identity(config, request.project_root, request.vcs_selection)?;
    if &current_backend != request.backend {
        return Err(KvistError::SandboxUnavailable {
            runner: config.runner.clone(),
            reason: "the enforcement backend identity changed after the availability probe"
                .to_owned(),
        });
    }
    let launch = checked_runner_launch(
        config,
        request.project_root,
        request.vcs_selection,
        expected_runner,
    )?;

    tracing::info!(
        program = %request.program,
        phase = ?request.phase,
        component = %request.component_dir.display(),
        "executing command in sandbox"
    );
    tracing::debug!(
        program = %request.program,
        grants_count = prepared.grants_count,
        timeout = ?options.timeout,
        "dispatched sandbox execution request"
    );

    run_launched_bounded_controlled(
        &launch,
        config,
        EXECUTE_ARGUMENT,
        Some(&prepared.encoded),
        options.timeout,
        options.output_limit,
        options.live_stdout,
        cancellation,
    )
}

struct PreparedExecution {
    encoded: Vec<u8>,
    grants_count: usize,
    // Keeps the temporary Rust resources mounted by the request alive.
    rust: Option<rust_environment::RustEnvironment>,
}

impl PreparedExecution {
    fn validate_authoring(&self, component: &Path) -> Result<()> {
        galla::validation::parse_and_validate(&self.encoded)
            .map(drop)
            .map_err(|source| KvistError::AuthoringSandboxRequestRejected {
                component: component.to_owned(),
                source,
            })
    }
}

fn prepare_execution_request(
    config: &SandboxConfig,
    request: &ExecutionRequest<'_>,
    options: &ExecutionOptions,
    expected_runner: &RunnerIdentity,
    workspace: Option<AuthoringWorkspace<'_>>,
) -> Result<PreparedExecution> {
    let workspace = workspace.unwrap_or(AuthoringWorkspace {
        source: TaskSource {
            project_dir: request.project_root,
            component_dir: request.component_dir,
        },
        suite: None,
    });
    let Some(suite) = workspace.suite else {
        return build_execution_request(config, request, options, expected_runner, workspace);
    };
    let prepare = || {
        if request.phase != ExecutionPhase::Authoring
            || crate::contract_tests::required(
                workspace.source.project_dir,
                workspace.source.component_dir,
            )? != suite
        {
            return Err(invalid_request_input(
                config,
                "invalid public-contract authoring scope",
            ));
        }
        build_execution_request(config, request, options, expected_runner, workspace)
    };
    prepare().map_err(|source| KvistError::AuthoringContractRequestUnavailable {
        component: request.component_dir.to_owned(),
        source: Box::new(source),
    })
}

fn build_execution_request(
    config: &SandboxConfig,
    request: &ExecutionRequest<'_>,
    options: &ExecutionOptions,
    expected_runner: &RunnerIdentity,
    workspace: AuthoringWorkspace<'_>,
) -> Result<PreparedExecution> {
    let project_root = request.project_root;
    let AuthoringWorkspace { source, suite } = workspace;

    validate_request_inputs(
        config,
        request.program,
        request.arguments,
        &request.environment,
    )?;
    let rust = if request.phase == ExecutionPhase::Authoring && suite.is_none() {
        let started = Instant::now();
        authoring_cargo_context(config, source.project_dir, source.component_dir, started)?
            .map(|context| {
                rust_environment::RustEnvironment::prepare(
                    config,
                    project_root,
                    request.component_dir,
                    source.component_dir,
                    context,
                    started,
                )
            })
            .transpose()?
    } else {
        None
    };
    let rust_tool = rust.as_ref().and_then(|_| {
        sav::offline_rust::TOOLS
            .iter()
            .find(|tool| tool.name() == request.program)
    });
    let resolved_program = resolve_program(
        config,
        if rust_tool.is_some() {
            "/usr/bin/bash"
        } else {
            request.program
        },
        &request.environment,
    )?;
    let argv_capacity = request
        .arguments
        .len()
        .checked_add(1)
        .ok_or_else(|| invalid_request_input(config, "argv entry count overflows"))?;
    let mut argv = Vec::with_capacity(argv_capacity);
    argv.push(resolved_program.canonical_path.clone());
    if let Some(tool) = rust_tool {
        argv.extend([
            "-c".into(),
            format!("exec /rust/runtime/bin/{} \"$@\"", tool.name()),
            "maerg-tool".into(),
        ]);
    }
    argv.extend_from_slice(request.arguments);
    // Canonicalization can lengthen argv[0].
    validate_request_inputs(config, &argv[0], &argv[1..], &request.environment)?;

    let mut grants = Vec::with_capacity(request.read_only_mounts.len() + 8);
    match request.phase {
        ExecutionPhase::Authoring => {
            if let Some(suite) = suite {
                let source = canonical_source_str(
                    config,
                    suite,
                    "resolve external public-contract test directory",
                )?;
                grants.push(SandboxGrant {
                    identity: digest_label(format!("kvist-authoring-root:{source}").as_bytes()),
                    source,
                    destination: "/workspace/component/tests".into(),
                    access: "read-write",
                    purpose: "authoring",
                });
            } else {
                append_authoring_grants(
                    config,
                    request.component_dir,
                    source.component_dir,
                    request.project_root,
                    &mut grants,
                )?;
            }
        }
        ExecutionPhase::Verification => {
            let component_source = canonical_source_str(
                config,
                request.component_dir,
                "canonicalize component directory for sandbox context",
            )?;
            grants.push(SandboxGrant {
                source: component_source.clone(),
                destination: "/workspace/component".to_owned(),
                access: "read-only",
                purpose: "verification",
                identity: digest_label(component_source.as_bytes()),
            });
            // The component's top-level benchmarks area is read-only
            // context for verification as well (same rule as authoring:
            // a real directory named after the component only).
            if let Some(name) = request
                .component_dir
                .file_name()
                .and_then(|name| name.to_str())
            {
                let benchmarks = request.project_root.join("benchmarks").join(name);
                if let Ok(metadata) = fs::symlink_metadata(&benchmarks)
                    && metadata.file_type().is_dir()
                {
                    let source_str = canonical_source_str(
                        config,
                        &benchmarks,
                        "canonicalize benchmarks area for sandbox context",
                    )?;
                    grants.push(SandboxGrant {
                        source: source_str.clone(),
                        destination: "/workspace/benchmarks".to_owned(),
                        access: "read-only",
                        purpose: "verification",
                        identity: digest_label(format!("kvist-benchmarks:{source_str}").as_bytes()),
                    });
                }
            }
        }
        // Dependency acquisition is provisioned on the host; the sandbox denies
        // all cross-boundary networking, so the generic path must fail closed if
        // it is ever asked for that phase.
        ExecutionPhase::DependencyAcquisition => {
            return Err(KvistError::SandboxUnavailable {
                runner: config.runner.clone(),
                reason: "dependency acquisition is provisioned on the host; the \
                         sandbox forbids cross-boundary networking"
                    .to_owned(),
            });
        }
    }
    for mount in request.read_only_mounts {
        let source = canonical_source_str(
            config,
            &mount.source,
            "canonicalize read-only context mount for sandbox manifest",
        )?;
        // Directory sources carry an explicit identity (for example the
        // lock-file digest of a vendored registry); single files derive theirs
        // from their own bytes. Large directory trees are never hashed file by
        // file.
        let identity = match &mount.identity {
            Some(identity) => identity.clone(),
            None => {
                let bytes = fs::read(&mount.source).map_err(|source_error| {
                    sandbox_error(
                        config,
                        "read approved context mount for sandbox identity",
                        source_error,
                    )
                })?;
                digest_label(&bytes)
            }
        };
        grants.push(SandboxGrant {
            source,
            destination: mount.destination.clone(),
            access: "read-only",
            purpose: "context",
            identity,
        });
    }
    // An optional writable scratch for builds that need a cache, build output,
    // or scratch HOME (the per-language offline verification topologies). The
    // endpoint identity binds the endpoint to the single read-write scratch
    // grant, exactly as the closed Cargo topology does.
    let scratch = match request.scratch_host_dir {
        Some(host_dir) => {
            let source = canonical_source_str(
                config,
                host_dir,
                "canonicalize writable scratch for sandbox manifest",
            )?;
            let identity = digest_label(
                serde_json::to_string(&source)
                    .map_err(|error| KvistError::SandboxUnavailable {
                        runner: config.runner.clone(),
                        reason: format!("cannot canonicalize scratch identity: {error}"),
                    })?
                    .as_bytes(),
            );
            grants.push(SandboxGrant {
                source,
                destination: CARGO_SCRATCH_DEST.to_owned(),
                access: "read-write",
                purpose: "scratch",
                identity: identity.clone(),
            });
            Some(SandboxScratch {
                destination: CARGO_SCRATCH_DEST,
                identity,
            })
        }
        None => None,
    };
    // Mount the full toolchain root so that supporting binaries and libraries
    // (e.g., rustc invoked by cargo, the standard library, the linker) are
    // accessible. Derive the toolchain root from the resolved executable path.
    let toolchain_root = toolchain_root_for_executable(config, &resolved_program.canonical_path)?;
    let toolchain_identity = digest_label(
        serde_json::to_string(&toolchain_root)
            .map_err(|error| KvistError::SandboxUnavailable {
                runner: config.runner.clone(),
                reason: format!("cannot canonicalize toolchain identity: {error}"),
            })?
            .as_bytes(),
    );
    if may_emit_toolchain_grant(&toolchain_root) {
        grants.push(SandboxGrant {
            source: toolchain_root.clone(),
            destination: toolchain_root.clone(),
            access: "read-only",
            purpose: "toolchain",
            identity: toolchain_identity.clone(),
        });
    }

    let mut environment = request.environment.clone();
    if let Some(rust) = &rust {
        // The Rust wrapper invokes Bash from Galla's built-in read-only /usr mount.
        rust.apply(config, &mut grants, &mut environment, &mut argv)?;
    }

    let resources = SandboxResources {
        wall_time_ms: match options.timeout {
            Some(limit) => bounded_millis(config, limit)?,
            None => DEFAULT_WALL_TIME_MS,
        },
        max_output_bytes: match options.output_limit {
            Some(limit) => bounded_output_bytes(config, limit)?,
            None => DEFAULT_MAX_OUTPUT_BYTES,
        },
        max_processes: DEFAULT_MAX_PROCESSES,
        max_files: DEFAULT_MAX_FILES,
        max_file_bytes: Some(DEFAULT_MAX_FILE_BYTES),
        max_stack_bytes: config.max_stack_bytes.or(Some(DEFAULT_MAX_STACK_BYTES)),
        max_scratch_bytes: DEFAULT_MAX_SCRATCH_BYTES,
        // The generic system-toolchain path never mounts a Cargo home, so no
        // cache bound is declared; this preserves the established wire shape.
        max_cache_bytes: None,
    };

    let network = SandboxNetwork {
        mode: "deny",
        allowed_sources: Vec::new(),
    };

    // The command and mount-plan identities must match the runner's canonical
    // recomputation exactly, so derive them with the shared helpers rather
    // than a locally invented encoding.
    let command_identity = galla::protocol::command_identity(&argv);
    let wire_grants = grants.iter().map(wire_grant).collect::<Result<Vec<_>>>()?;
    let mount_plan_identity = galla::protocol::mount_plan_identity(&wire_grants);

    let sandbox_request = SandboxRequest {
        protocol: REQUEST_PROTOCOL,
        protocol_version: PROTOCOL_VERSION,
        phase: request.phase.wire(),
        argv: &argv,
        working_directory: "/workspace/component",
        environment: &environment,
        network,
        resources,
        identities: SandboxIdentities {
            runner: expected_runner.digest.clone(),
            backend: SandboxBackend {
                kind: request.backend.kind.clone(),
                path: request.backend.path.clone(),
                digest: request.backend.digest.clone(),
            },
            // The policy identity is the authenticated execution-approval
            // digest, not a locally computed unapproved hash.
            policy: request.policy_identity.to_owned(),
            toolchain: toolchain_identity.clone(),
            command: command_identity,
            mount_plan: mount_plan_identity,
        },
        grants: &grants,
        toolchain: SandboxToolchain::System {
            identity: toolchain_identity,
            root: argv[0].clone(),
        },
        cache: None,
        scratch,
    };
    let encoded =
        serde_json::to_vec(&sandbox_request).map_err(|error| KvistError::SandboxUnavailable {
            runner: config.runner.clone(),
            reason: format!("cannot encode sandbox request: {error}"),
        })?;
    Ok(PreparedExecution {
        encoded,
        grants_count: grants.len(),
        rust,
    })
}

/// Sandbox destination of the writable scratch for an offline Cargo
/// verification. Kept distinct from the verification workspace so the shared
/// runner never observes overlapping read-only and writable destinations.
pub const CARGO_SCRATCH_DEST: &str = "/workspace/scratch";
/// Sandbox working directory mounted read-only as the offline verification
/// workspace. Distinct from `CARGO_SCRATCH_DEST` and the component mount.
const CARGO_WORKING_DIRECTORY: &str = "/workspace/component";
pub(crate) const NATIVE_CARGO_HOME: &str = native_cargo::HOME;
/// The exact argument list an offline Cargo verification runs, appended after
/// the resolved `cargo` path: `cargo test --offline --locked`.
const CARGO_VERIFY_ARGS: [&str; 3] = ["test", "--offline", "--locked"];
/// The read-only bound applied to a vendored, approved Cargo home during
/// offline verification. Well under the shared runner's 128 GiB maximum.
const DEFAULT_MAX_CARGO_CACHE_BYTES: u64 = 64 * 1024 * 1024 * 1024;
/// Sandbox destination of the immutable Rust toolchain, mounted read-only.
const CARGO_TOOLCHAIN_DEST: &str = "/workspace/toolchain";
/// Sandbox destination of the approved, read-only Cargo-home cache. The shared
/// runner's closed Cargo verification topology requires an approved Cargo home;
/// the vendored registry (mounted at `VENDOR_SANDBOX_MOUNT`) is what `cargo`
/// actually resolves dependencies from, so the approved home need only be a
/// real, immutable directory the runner's topology can reference.
const CARGO_CARGO_HOME_DEST: &str = "/workspace/cargo-home";
/// Sandbox destination of the read-only Cargo runtime `PATH`.
const CARGO_RUNTIME_BIN_DEST: &str = "/workspace/bin";
const REQUIRED_TEST_UTILITIES: &[&str] = &["git", "head", "tr"];
const FIXTURE_UTILITIES: &[&str] = &[
    "awk",
    "basename",
    "bash",
    "cat",
    "cmp",
    "cp",
    "cut",
    "date",
    "dirname",
    "env",
    "find",
    "grep",
    "gzip",
    "id",
    "ln",
    "mkdir",
    "mktemp",
    "mv",
    "readlink",
    "realpath",
    "rm",
    "sed",
    "sh",
    "sha256sum",
    "sleep",
    "sort",
    "tail",
    "touch",
    "uname",
    "wc",
    "xargs",
];

/// Inputs for an offline, network-denied `cargo test --offline --locked`
/// verification against native cache data or an explicit directory export.
///
/// Every host path must be a real, non-symlink directory: `toolchain_root`
/// contains cargo/rustc/rustlib/linker, `cargo_path` is the exact cargo
/// executable beneath it, `sources` selects only the dependency data and
/// optional export configuration, and `scratch_host_dir` is writable private
/// administrative/build state inside the sandbox.
#[derive(Clone)]
pub struct OfflineCargoVerification<'a> {
    pub project_root: &'a Path,
    pub vcs_selection: VcsSelection,
    pub toolchain_root: &'a Path,
    pub cargo_path: &'a Path,
    /// Explicit native data view or deliberate portable directory export.
    pub sources: CargoSources<'a>,
    /// Read-only toolchain, linker and portable test utilities, mounted at
    /// `CARGO_RUNTIME_BIN_DEST` and pointed at by `PATH`.
    pub runtime_bin: &'a Path,
    pub scratch_host_dir: &'a Path,
    pub component_dir: &'a Path,
    /// Lock-file digest identifying every read-only vendored mount. This is the
    /// authoritative catalogue of the locked content, so it is both the manifest
    /// identity and the identity of every vendored-directory mount.
    pub lockfile_digest: String,
    pub policy_identity: &'a str,
    pub backend: &'a BackendIdentity,
    pub config: &'a SandboxConfig,
    pub expected_runner: &'a RunnerIdentity,
}

/// Source data authority, separate from writable Cargo administrative state.
#[derive(Debug, Clone, Copy)]
pub enum CargoSources<'a> {
    /// Live native registry/Git data, mounted read-only without a user Cargo home.
    Native {
        registry: Option<&'a Path>,
        git: Option<&'a Path>,
    },
    /// A deliberately selected directory export and its sanitized resolver.
    Directory {
        cargo_home: &'a Path,
        registry: &'a Path,
        config: &'a Path,
    },
}

/// Build the closed version-one offline-Cargo verification request bytes.
///
/// Emits exactly the four-grant Cargo topology the shared runner enforces: a
/// read-only toolchain root, a read-only approved vendored Cargo home, a writable
/// scratch, and a read-only verification workspace, with network denied and the
/// exact Cargo environment allowlist. The `identities_*` arguments are the
/// approval-bound digests; the command and mount-plan identities are derived
/// deterministically so identical inputs serialize identically. This is a pure
/// function over on-disk paths so it can be validated against the shared runner's
/// validator without a live execution.
#[allow(clippy::too_many_arguments)]
fn build_offline_cargo_verification_request(
    config: &SandboxConfig,
    runner_identity: &str,
    backend: &BackendIdentity,
    policy_identity: &str,
    toolchain_identity: &str,
    lockfile_digest: &str,
    toolchain_root: &Path,
    cargo_path: &Path,
    cargo_home: &Path,
    vendored_registry: &Path,
    cargo_config: &Path,
    runtime_bin: &Path,
    scratch_host_dir: &Path,
    component_dir: &Path,
) -> Result<Vec<u8>> {
    // The closed Cargo topology is seven mutually non-overlapping grants. Their
    // sources are canonicalized once; destinations are the fixed sandbox paths.
    let toolchain_root = canonical_source_str(
        config,
        toolchain_root,
        "canonicalize cargo toolchain root for offline verification",
    )?;
    let runtime_bin = canonical_source_str(
        config,
        runtime_bin,
        "canonicalize runtime bin for offline verification",
    )?;
    let cargo_home = canonical_source_str(
        config,
        cargo_home,
        "canonicalize approved cargo home for offline verification",
    )?;
    let vendored_registry = canonical_source_str(
        config,
        vendored_registry,
        "canonicalize vendored registry for offline verification",
    )?;
    let cargo_config = canonical_source_str(
        config,
        cargo_config,
        "canonicalize cargo config for offline verification",
    )?;
    let scratch_host_dir = canonical_source_str(
        config,
        scratch_host_dir,
        "canonicalize scratch directory for offline verification",
    )?;
    let component_dir = canonical_source_str(
        config,
        component_dir,
        "canonicalize verification workspace for offline verification",
    )?;
    let cargo_path = canonical_source_str(
        config,
        cargo_path,
        "canonicalize cargo executable for offline verification",
    )?;

    // The cargo executable lives beneath the toolchain root; its sandbox path is
    // the toolchain destination plus cargo's path relative to that root, so the
    // single toolchain grant covers the whole immutable toolchain.
    // `str::strip_prefix` is a lexical prefix match that keeps a leading slash
    // when cargo sits directly under the root, so use the component-aware `Path`
    // variant to obtain a clean relative remainder.
    let rel = Path::new(&cargo_path)
        .strip_prefix(&toolchain_root)
        .map(|relative| relative.to_string_lossy().into_owned())
        .map_err(|source| KvistError::SandboxUnavailable {
            runner: config.runner.clone(),
            reason: format!("cargo executable is not beneath the toolchain root: {source}"),
        })?;
    let cargo_sandbox_path = format!("{CARGO_TOOLCHAIN_DEST}/{rel}");

    // The approved Cargo-home endpoint identity binds the dependency-cache
    // grant; the toolchain and scratch/workspace identities bind their grants.
    // Each is a build-time, path-derived content claim over immutable,
    // approval-bound material (a directory is not hashed byte by byte).
    let cache_identity = digest_label(format!("kvist-cargo-home:{cargo_home}").as_bytes());
    let scratch_identity = digest_label(
        serde_json::to_string(&scratch_host_dir)
            .map_err(|error| KvistError::SandboxUnavailable {
                runner: config.runner.clone(),
                reason: format!("cannot canonicalize scratch identity: {error}"),
            })?
            .as_bytes(),
    );
    let verification_identity = digest_label(
        serde_json::to_string(&component_dir)
            .map_err(|error| KvistError::SandboxUnavailable {
                runner: config.runner.clone(),
                reason: format!("cannot canonicalize workspace identity: {error}"),
            })?
            .as_bytes(),
    );

    // `PATH` is the provisioned runtime bin directory, a single canonical
    // absolute directory the runner validates. It exposes the toolchain
    // binaries the build invokes by name (`rustc`, `rustdoc`) plus the system
    // linker and archiver (`cc`, `ar`, `as`), so a locked build can compile and
    // link without any host search path.
    let mut environment: BTreeMap<String, String> = BTreeMap::new();
    environment.insert("HOME".to_owned(), format!("{CARGO_SCRATCH_DEST}/home"));
    environment.insert("PATH".to_owned(), CARGO_RUNTIME_BIN_DEST.to_owned());
    environment.insert("CARGO_HOME".to_owned(), CARGO_CARGO_HOME_DEST.to_owned());
    environment.insert(
        "CARGO_TARGET_DIR".to_owned(),
        format!("{CARGO_SCRATCH_DEST}/target"),
    );
    environment.insert("CARGO_NET_OFFLINE".to_owned(), "true".to_owned());

    let mut argv = vec![cargo_sandbox_path.clone()];
    argv.extend(CARGO_VERIFY_ARGS.map(str::to_owned));

    let grants: Vec<SandboxGrant> = vec![
        SandboxGrant {
            source: toolchain_root.clone(),
            destination: CARGO_TOOLCHAIN_DEST.to_owned(),
            access: "read-only",
            purpose: "toolchain",
            identity: toolchain_identity.to_owned(),
        },
        SandboxGrant {
            source: cargo_home.clone(),
            destination: CARGO_CARGO_HOME_DEST.to_owned(),
            access: "read-only",
            purpose: "dependency-cache",
            identity: cache_identity.clone(),
        },
        SandboxGrant {
            source: scratch_host_dir.clone(),
            destination: CARGO_SCRATCH_DEST.to_owned(),
            access: "read-write",
            purpose: "scratch",
            identity: scratch_identity.clone(),
        },
        SandboxGrant {
            source: component_dir.clone(),
            destination: CARGO_WORKING_DIRECTORY.to_owned(),
            access: "read-only",
            purpose: "verification",
            identity: verification_identity,
        },
        // The read-only vendored registry is what `cargo` actually resolves
        // dependencies from offline; the cargo config directs the resolver at it.
        // Each is pinned to its fixed destination and identified by the lock-file
        // digest, the authoritative catalogue of the locked content.
        SandboxGrant {
            source: vendored_registry.clone(),
            destination: crate::vendoring::VENDOR_SANDBOX_MOUNT.to_owned(),
            access: "read-only",
            purpose: "registry",
            identity: lockfile_digest.to_owned(),
        },
        SandboxGrant {
            source: cargo_config.clone(),
            destination: crate::vendoring::SANDBOX_CARGO_CONFIG_MOUNT.to_owned(),
            access: "read-only",
            purpose: "cargo-config",
            identity: lockfile_digest.to_owned(),
        },
        // The runtime bin is a read-only, Kvist-provisioned directory of
        // symlinks exposing the toolchain binaries and the system linker. Its
        // identity is a path-derived content claim over the immutable material.
        SandboxGrant {
            source: runtime_bin.clone(),
            destination: CARGO_RUNTIME_BIN_DEST.to_owned(),
            access: "read-only",
            purpose: "runtime",
            identity: digest_label(format!("kvist-runtime-bin:{runtime_bin}").as_bytes()),
        },
    ];

    let resources = SandboxResources {
        wall_time_ms: DEFAULT_WALL_TIME_MS,
        max_output_bytes: DEFAULT_MAX_OUTPUT_BYTES,
        max_processes: DEFAULT_MAX_PROCESSES,
        max_files: DEFAULT_MAX_FILES,
        max_file_bytes: Some(DEFAULT_MAX_FILE_BYTES),
        max_stack_bytes: config.max_stack_bytes.or(Some(DEFAULT_MAX_STACK_BYTES)),
        max_scratch_bytes: DEFAULT_MAX_SCRATCH_BYTES,
        max_cache_bytes: Some(DEFAULT_MAX_CARGO_CACHE_BYTES),
    };

    // The command and mount-plan identities must match the runner's canonical
    // recomputation exactly, so derive them with the shared helpers rather
    // than a locally invented encoding.
    let command_identity = galla::protocol::command_identity(&argv);
    let wire_grants = grants.iter().map(wire_grant).collect::<Result<Vec<_>>>()?;
    let mount_plan_identity = galla::protocol::mount_plan_identity(&wire_grants);

    let sandbox_request = SandboxRequest {
        protocol: REQUEST_PROTOCOL,
        protocol_version: PROTOCOL_VERSION,
        phase: ExecutionPhase::Verification.wire(),
        argv: &argv,
        working_directory: CARGO_WORKING_DIRECTORY,
        environment: &environment,
        network: SandboxNetwork {
            mode: "deny",
            allowed_sources: Vec::new(),
        },
        resources,
        identities: SandboxIdentities {
            runner: runner_identity.to_owned(),
            backend: SandboxBackend {
                kind: backend.kind.clone(),
                path: backend.path.clone(),
                digest: backend.digest.clone(),
            },
            policy: policy_identity.to_owned(),
            toolchain: toolchain_identity.to_owned(),
            command: command_identity,
            mount_plan: mount_plan_identity,
        },
        grants: &grants,
        toolchain: SandboxToolchain::Cargo {
            identity: toolchain_identity.to_owned(),
            // The toolchain root is the sandbox destination of the immutable
            // toolchain grant; `cargo` lives strictly beneath it in the same
            // sandbox namespace, so the runner binds the exact binary it runs.
            root: CARGO_TOOLCHAIN_DEST.to_owned(),
            // `cargo` is the sandbox destination of the executable, which must
            // equal `argv[0]` so the runner binds the exact binary it runs.
            cargo: cargo_sandbox_path.clone(),
        },
        cache: Some(SandboxCache {
            // The approved Cargo home is the read-only dependency-cache endpoint
            // mounted in the sandbox; the resolver's `CARGO_HOME` points at it.
            cargo_home: CARGO_CARGO_HOME_DEST.to_owned(),
            registry: format!("{CARGO_CARGO_HOME_DEST}/registry"),
            git: format!("{CARGO_CARGO_HOME_DEST}/git"),
            native: None,
            // Verification mounts an approved, immutable Cargo home; the
            // writable, lockfile, and promotion acquisition fields are omitted.
            writable: None,
            approved: Some(SandboxCacheEndpoint {
                destination: CARGO_CARGO_HOME_DEST.to_owned(),
                identity: cache_identity,
            }),
            lockfile: None,
            promotion: None,
        }),
        scratch: Some(SandboxScratch {
            destination: CARGO_SCRATCH_DEST,
            identity: scratch_identity.clone(),
        }),
    };

    serde_json::to_vec(&sandbox_request).map_err(|error| KvistError::SandboxUnavailable {
        runner: config.runner.clone(),
        reason: format!("cannot encode offline Cargo verification request: {error}"),
    })
}
pub(crate) fn native_cargo_data(
    config: &SandboxConfig,
    home: &Path,
) -> Result<(Option<PathBuf>, Option<PathBuf>)> {
    Ok((
        native_cargo::data(config, home, "registry")?,
        native_cargo::data(config, home, "git")?,
    ))
}
/// Run an offline, network-denied `cargo test --locked` verification against an
/// approved, vendored Cargo home through the closed four-grant Cargo topology.
///
/// Unlike the generic system-toolchain path, this resolves the immutable Cargo
/// toolchain, mounts the read-only approved Cargo home plus a writable scratch
/// and verification workspace, and pins the exact `cargo test --locked` command.
/// A sandbox infrastructure failure fails closed and never builds on the host.
pub fn execute_offline_cargo_verification(
    config: &SandboxConfig,
    request: &OfflineCargoVerification<'_>,
    options: ExecutionOptions,
) -> Result<ExecutionResult> {
    execute_offline_cargo_request(
        config,
        request,
        options,
        native_cargo::OfflineCommand::Test,
        None,
        CargoParallelism::Normal,
        None,
    )
}

/// Execute only the closed, native, read-only offline metadata admission command.
pub(crate) fn execute_native_cargo_metadata(
    config: &SandboxConfig,
    request: &OfflineCargoVerification<'_>,
    options: ExecutionOptions,
    cancellation: &sav::CancellationToken,
) -> Result<ExecutionResult> {
    if !matches!(request.sources, CargoSources::Native { .. }) {
        return Err(KvistError::SandboxUnavailable {
            runner: config.runner.clone(),
            reason: "native metadata admission requires native registry/Git data, not a directory export".into(),
        });
    }
    execute_offline_cargo_request(
        config,
        request,
        options,
        native_cargo::OfflineCommand::Metadata,
        None,
        CargoParallelism::Normal,
        Some(cancellation),
    )
}

fn execute_offline_cargo_request(
    config: &SandboxConfig,
    request: &OfflineCargoVerification<'_>,
    options: ExecutionOptions,
    command: native_cargo::OfflineCommand,
    projection: Option<&cargo_context::CargoContext>,
    parallelism: CargoParallelism,
    cancellation: Option<&sav::CancellationToken>,
) -> Result<ExecutionResult> {
    let environment: BTreeMap<String, String> = BTreeMap::new();
    let program = request.cargo_path.to_string_lossy().into_owned();
    let verify_args: Vec<String> = match request.sources {
        CargoSources::Native { .. } => command.clone().arguments(),
        CargoSources::Directory { .. } => CARGO_VERIFY_ARGS
            .iter()
            .map(|value| (*value).to_owned())
            .collect(),
    };
    validate_request_inputs(config, &program, &verify_args, &environment)?;

    // Rehash and revalidate the approval-bound enforcement backend immediately
    // before execution, as in the generic path.
    let current_backend = backend_identity(config, request.project_root, request.vcs_selection)?;
    if &current_backend != request.backend {
        return Err(KvistError::SandboxUnavailable {
            runner: config.runner.clone(),
            reason: "the enforcement backend identity changed after the availability probe"
                .to_owned(),
        });
    }
    let launch = checked_runner_launch(
        config,
        request.project_root,
        request.vcs_selection,
        request.expected_runner,
    )?;

    // Resolve the exact cargo executable so argv[0] and the toolchain block
    // agree, and derive the toolchain identity from its bytes like the system
    // path derives its identity from argv[0].
    let readiness_error = |error| {
        if projection.is_some() {
            crate::rust_readiness::blocked(error)
        } else {
            error
        }
    };
    let resolved = resolve_program(config, &program, &environment).map_err(readiness_error)?;
    let cargo_bytes = fs::read(&resolved.canonical_path)
        .map_err(|source| KvistError::Io {
            operation: "read cargo executable for offline verification toolchain identity",
            path: PathBuf::from(&resolved.canonical_path),
            source,
        })
        .map_err(readiness_error)?;
    let toolchain_identity = digest_label(&cargo_bytes);
    if projection.is_some() {
        crate::rust_readiness::require_lockfile(request.project_root)?;
        crate::toolchain::validate_stage_toolchain(
            request.project_root,
            request.toolchain_root,
            Path::new(&resolved.canonical_path),
            &toolchain_identity,
        )
        .map_err(crate::rust_readiness::blocked)?;
    }

    let mut vendor_read = None;
    let encoded = match request.sources {
        CargoSources::Native { registry, git } => native_cargo::Request {
            config,
            runner_identity: &request.expected_runner.digest,
            backend: request.backend,
            policy_identity: request.policy_identity,
            toolchain_identity: &toolchain_identity,
            toolchain_root: request.toolchain_root,
            cargo: Path::new(&resolved.canonical_path),
            runtime: request.runtime_bin,
            scratch: request.scratch_host_dir,
            workspace: if projection.is_some() {
                request.project_root
            } else {
                request.component_dir
            },
            registry,
            git,
            phase: native_cargo::Phase::Verification {
                command,
                lockfile_identity: &request.lockfile_digest,
                projection,
                parallelism,
            },
        }
        .encode(&options)?,
        CargoSources::Directory {
            cargo_home,
            registry,
            config: source_config,
        } => {
            vendor_read = Some(roetter::rust::read_lease(
                registry,
                &sav::CancellationToken::new(),
            )?);
            build_offline_cargo_verification_request(
                config,
                &request.expected_runner.digest,
                request.backend,
                request.policy_identity,
                &toolchain_identity,
                &request.lockfile_digest,
                request.toolchain_root,
                Path::new(&resolved.canonical_path),
                cargo_home,
                registry,
                source_config,
                request.runtime_bin,
                request.scratch_host_dir,
                request.component_dir,
            )?
        }
    };
    let _vendor_read = vendor_read;

    tracing::info!(
        component = %request.component_dir.display(),
        sources = ?request.sources,
        "executing offline Cargo verification"
    );

    run_launched_bounded_controlled(
        &launch,
        config,
        EXECUTE_ARGUMENT,
        Some(&encoded),
        options.timeout,
        options.output_limit,
        options.live_stdout,
        cancellation,
    )
}

/// The immutable Rust toolchain resolved for offline cargo verification.
#[derive(Debug)]
pub struct ResolvedCargoToolchain {
    /// The toolchain root containing cargo, rustc, rustlib, and the linker.
    pub root: PathBuf,
    /// The exact cargo executable beneath `root`.
    pub cargo: PathBuf,
}

/// Derive and validate an immutable toolchain layout from a resolved `cargo`
/// path, returning the toolchain root and the cargo executable beneath it.
///
/// The path is expected to be `<root>/bin/cargo`; `root` is that path's parent's
/// parent, and it must be a complete toolchain (it contains a `rustlib` runtime
/// directory). cargo is required to live strictly beneath `root`, so the single
/// read-only toolchain grant covers the whole immutable toolchain set. This is a
/// pure validation over a resolved path so it can be unit-tested without invoking
/// `rustup`.
pub(crate) fn cargo_toolchain_from_path(
    cargo_str: &str,
    runner: &str,
) -> Result<ResolvedCargoToolchain> {
    let cargo = PathBuf::from(cargo_str);
    let bin_dir = cargo
        .parent()
        .ok_or_else(|| KvistError::SandboxUnavailable {
            runner: runner.to_owned(),
            reason: format!("resolved cargo path `{cargo_str}` has no parent directory"),
        })?;
    let root = bin_dir
        .parent()
        .ok_or_else(|| KvistError::SandboxUnavailable {
            runner: runner.to_owned(),
            reason: format!("resolved cargo path `{cargo_str}` is not inside a toolchain root"),
        })?;
    let cargo = cargo
        .canonicalize()
        .map_err(|source| KvistError::SandboxUnavailable {
            runner: runner.to_owned(),
            reason: format!("cannot canonicalize resolved cargo path `{cargo_str}`: {source}"),
        })?;
    let root = root
        .canonicalize()
        .map_err(|source| KvistError::SandboxUnavailable {
            runner: runner.to_owned(),
            reason: format!(
                "cannot canonicalize Rust toolchain root `{}`: {source}",
                root.display()
            ),
        })?;
    // Modern rustup places the toolchain runtime at `<root>/lib/rustlib`;
    // older toolchains keep it at `<root>/rustlib`. Accept either layout so the
    // completeness check matches what is on disk without over-fitting to one
    // rustup version.
    let has_rustlib = root.join("rustlib").is_dir() || root.join("lib").join("rustlib").is_dir();
    if !has_rustlib {
        return Err(KvistError::SandboxUnavailable {
            runner: runner.to_owned(),
            reason: format!(
                "Rust toolchain root `{}` is not a complete toolchain (no rustlib runtime under `{}` or `{}`)",
                root.display(),
                root.join("lib").join("rustlib").display(),
                root.join("rustlib").display(),
            ),
        });
    }
    if !cargo.starts_with(&root) {
        return Err(KvistError::SandboxUnavailable {
            runner: runner.to_owned(),
            reason: format!(
                "resolved cargo `{}` is not beneath the toolchain root `{}`",
                cargo.display(),
                root.display()
            ),
        });
    }
    Ok(ResolvedCargoToolchain { root, cargo })
}

/// Locate the immutable Rust toolchain (cargo, rustc, rustlib, linker) so an
/// offline `cargo` build can mount the whole toolchain read-only.
///
/// `rustup` is the canonical source of a complete toolchain set; resolution fails
/// closed with a non-secret, actionable message when `rustup` or the toolchain is
/// absent. This never falls back to building on the host.
pub fn resolve_cargo_toolchain(runner: &str) -> Result<ResolvedCargoToolchain> {
    let mut command = std::process::Command::new("rustup");
    command.args(["which", "cargo"]);
    command.env("RUSTUP_AUTO_INSTALL", "0");
    command.env("RUSTUP_OFFLINE", "true");
    let output = command
        .output()
        .map_err(|source| KvistError::SandboxUnavailable {
            runner: runner.to_owned(),
            reason: format!("cannot invoke rustup to locate the Rust toolchain: {source}"),
        })?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(KvistError::SandboxUnavailable {
            runner: runner.to_owned(),
            reason: format!("`rustup which cargo` failed: {}", stderr.trim()),
        });
    }
    let cargo_str = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if cargo_str.is_empty() {
        return Err(KvistError::SandboxUnavailable {
            runner: runner.to_owned(),
            reason: "`rustup which cargo` returned no toolchain path".to_owned(),
        });
    }
    cargo_toolchain_from_path(&cargo_str, runner)
}

/// Provision the read-only runtime bin directory for offline cargo verification.
///
/// A locked build invokes `rustc` and `rustdoc` by name (resolved via `PATH`),
/// and `rustc` in turn invokes the system linker `cc` (plus `ar`/`as` for
/// archives and assembly). Because the closed topology pins `PATH` to a single
/// directory, this stages links to the fixed toolchain destination plus selected
/// binutils and portable test utilities from the runner's read-only system view.
/// The complete tool set (compiler, doc tool, toolchain manager, linker, and
/// utilities) is on the provisioned `PATH`; nothing is ever resolved by search.
/// The returned owner keeps these links outside the project and removes them
/// after execution.
pub(crate) fn provision_toolchain_bin(
    project_root: &Path,
    runner: &str,
) -> Result<tempfile::TempDir> {
    let parent = project_root
        .parent()
        .ok_or_else(|| KvistError::SandboxUnavailable {
            runner: runner.to_owned(),
            reason: "runtime bin staging needs a project parent outside the writable scope"
                .to_owned(),
        })?;
    let bin_dir = tempfile::Builder::new()
        .prefix(".kvist-runtime-bin-")
        .tempdir_in(parent)
        .map_err(|source| KvistError::Io {
            operation: "stage private runtime bin outside the project",
            path: parent.to_owned(),
            source,
        })?;

    // Toolchain binaries resolve at their fixed sandbox toolchain destination.
    for name in ["rustc", "rustdoc"] {
        let target = format!("{CARGO_TOOLCHAIN_DEST}/bin/{name}");
        link_runtime_entry(bin_dir.path(), name, &target, runner)?;
    }

    // These paths are already visible through the runner's read-only system view.
    // The `rustup` toolchain manager is included so every verification
    // environment has the complete tool set on its `PATH`: the compiler and doc
    // tools, the toolchain manager, the linker, and the utilities the tests
    // invoke by name. The agent never has to search for tools; they are all on
    // `PATH`.
    for name in ["rustup", "cc", "ar", "as"]
        .into_iter()
        .chain(REQUIRED_TEST_UTILITIES.iter().copied())
    {
        let host_path = locate_system_binary(name, runner)?;
        link_runtime_entry(bin_dir.path(), name, &host_path.to_string_lossy(), runner)?;
    }
    for name in FIXTURE_UTILITIES {
        if let Some(host_path) = system_binary(name) {
            link_runtime_entry(bin_dir.path(), name, &host_path.to_string_lossy(), runner)?;
        }
    }

    Ok(bin_dir)
}

/// Create a symlink `bin_dir/name` -> `target`, failing closed with a bounded,
/// actionable error.
fn link_runtime_entry(bin_dir: &Path, name: &str, target: &str, runner: &str) -> Result<()> {
    let link_path = bin_dir.join(name);
    symlink(target, &link_path).map_err(|source| KvistError::SandboxUnavailable {
        runner: runner.to_owned(),
        reason: format!("cannot link runtime bin entry `{name}` to `{target}`: {source}"),
    })?;
    Ok(())
}

fn system_binary(name: &str) -> Option<PathBuf> {
    ["/usr/bin", "/bin", "/usr/local/bin"]
        .into_iter()
        .map(|directory| Path::new(directory).join(name))
        .find(|path| {
            fs::metadata(path).is_ok_and(|metadata| {
                use std::os::unix::fs::PermissionsExt;
                metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
            })
        })
}

pub(crate) fn local_cargo_source_paths(
    config: &SandboxConfig,
    source: TaskSource<'_>,
) -> Result<std::collections::BTreeSet<PathBuf>> {
    if !source
        .component_dir
        .join("Cargo.toml")
        .try_exists()
        .map_err(|error| {
            sandbox_path_error(
                config,
                "inspect component Cargo.toml",
                source.component_dir,
                error,
            )
        })?
    {
        return Ok(Default::default());
    }
    Ok(cargo_context::prepare(
        config,
        source.project_dir,
        source.component_dir,
        Instant::now(),
    )?
    .local_sources)
}

pub(crate) fn public_rustdoc(
    config: &SandboxConfig,
    project: &Path,
    scope: crate::vendor_command::ProtectedCargoAdmission<'_>,
    source: TaskSource<'_>,
    timeout: Duration,
    output_limit: usize,
    retain: impl FnOnce(&ExecutionResult) -> String,
) -> Result<Option<tempfile::TempDir>> {
    let cancellation = sav::CancellationToken::new();
    with_offline_cargo_workspace(
        config,
        project,
        scope,
        source,
        Some(&cancellation),
        false,
        |request, projection| {
            let projection = projection.ok_or_else(|| {
                sandbox_error(
                    config,
                    "generate public API documentation",
                    io::Error::other("missing admitted Cargo projection"),
                )
            })?;
            let inputs = BaselineInputs::capture(request, projection);
            let result = execute_offline_cargo_request(
                config,
                request,
                ExecutionOptions {
                    timeout: Some(timeout),
                    output_limit: Some(output_limit),
                    live_stdout: None,
                },
                native_cargo::OfflineCommand::PublicDoc,
                Some(projection),
                CargoParallelism::Normal,
                Some(&cancellation),
            )?;
            if result.cancelled || sav::take_interrupted() {
                return Err(KvistError::Sav(sav::Error::Cancelled));
            }
            let no_library = cargo_doc_has_no_library(&result);
            if let Some(reason) = cargo_storage_exhaustion(&result) {
                return Err(storage_blocker(
                    config,
                    request.scratch_host_dir,
                    &format!("{reason}{}", retain(&result)),
                ));
            }
            if !no_library
                && (!result.output.status.success()
                    || result.timed_out
                    || result.output_limit_exceeded
                    || result.process_limit_exceeded())
            {
                return Err(sandbox_error(
                    config,
                    "generate public API documentation",
                    io::Error::other(format!(
                        "offline locked Cargo Doc did not finish successfully (status: {}, timeout: {}, output limit: {}, process limit: {}){}; inspect the approved Cargo Doc build before retrying",
                        result.output.status,
                        result.timed_out,
                        result.output_limit_exceeded,
                        result.process_limit_exceeded(),
                        retain(&result),
                    )),
                ));
            }
            if !inputs.is_current() {
                return Err(sandbox_error(
                    config,
                    "generate public API documentation",
                    io::Error::other(
                        "admitted source changed during Rustdoc generation; retry from a stable snapshot",
                    ),
                ));
            }
            if no_library {
                tracing::info!("workspace has no Rust library API; no public Rustdoc view created");
                return Ok(None);
            }
            let rendered = request.scratch_host_dir.join("target/doc");
            if !rust_environment::inspect(config, &rendered)?.is_dir() {
                return Err(sandbox_error(
                    config,
                    "generate public API documentation",
                    io::Error::other(
                        "expected an ordinary Rustdoc HTML directory for the selected workspace",
                    ),
                ));
            }
            let sources = rendered.join("src");
            match fs::remove_dir_all(&sources) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => {
                    return Err(sandbox_path_error(
                        config,
                        "remove generated Rustdoc source pages",
                        &sources,
                        error,
                    ));
                }
            }
            let retained = cargo_scratch(config, Some(project))?;
            fs::rename(&rendered, retained.path().join("html")).map_err(|error| {
                sandbox_path_error(
                    config,
                    "retain attempt-local Rustdoc HTML",
                    &rendered,
                    error,
                )
            })?;
            Ok(Some(retained))
        },
    )
}

fn cargo_doc_has_no_library(result: &ExecutionResult) -> bool {
    if result.output.status.code() != Some(101)
        || result.timed_out
        || result.output_limit_exceeded
        || result.process_limit_exceeded()
    {
        return false;
    }
    let stderr = String::from_utf8_lossy(&result.output.stderr);
    let Some(line) = stderr.trim_end().lines().next_back() else {
        return false;
    };
    let valid_name = |name: &str| {
        !name.is_empty() && !name.contains(|ch: char| ch.is_whitespace() || ch == '`' || ch == ',')
    };
    line.strip_prefix("error: no library targets found in package `")
        .and_then(|name| name.strip_suffix('`'))
        .is_some_and(valid_name)
        || line
            .strip_prefix("error: no library targets found in packages: ")
            .is_some_and(|names| names.split(", ").all(valid_name))
}

fn locate_system_binary(name: &str, runner: &str) -> Result<PathBuf> {
    system_binary(name).ok_or_else(|| {
        crate::rust_readiness::blocked(KvistError::SandboxUnavailable {
            runner: runner.to_owned(),
            reason: format!(
                "required verification tool `{name}` is not executable in /usr/bin, /bin, \
                 or /usr/local/bin; install it on the outer host and retry"
            ),
        })
    })
}

/// The guaranteed toolchain preflight: verify the tools this project needs,
/// matched to its detected language and configured needs, are real
/// executables before any task runs.
///
/// The guaranteed set is language-aware: a project that needs no Rust is not
/// forced to install or provide it. Every project guarantees the always-needed
/// utilities (`git`, `head`, `tr`); a Rust project (`Cargo.lock` present)
/// additionally guarantees the Rust tool set (`rustup`, the compiler and doc
/// tools, the formatter and lint tools, the linker); a Go project (`go.sum`)
/// guarantees `go` and `gofmt`; a Python project guarantees `python3`; a
/// JavaScript/TypeScript project guarantees `node`; a C/C++ project
/// (`conanfile`/`vcpkg.json`) guarantees a C compiler (`gcc` or `clang`, at
/// least one). Commonly used utilities like `sed`, `tail`, `awk`, `grep` are
/// optional conveniences, never guarantees.
///
/// The verification topology pins the sandbox `PATH` to the provisioned
/// runtime bin directory (`/workspace/bin`), which stages links to the system
/// binaries checked here, plus the fixed toolchain destination
/// (`/workspace/toolchain`). Verifying these host-side executables is what
/// guarantees the complete tool set is on `PATH` inside the sandbox: the agent
/// always finds tools where it invokes them, and no inference token is spent
/// unless this pass succeeds. Fails closed naming every missing tool and its
/// expected location.
pub(crate) fn toolchain_preflight(project_dir: &Path, runner: &str) -> Result<Vec<String>> {
    let mut verified = Vec::new();
    for name in REQUIRED_TEST_UTILITIES {
        let path = locate_system_binary(name, runner)?;
        verified.push(format!("{name} at {}", path.display()));
    }
    // The language-required set is exactly what the project's detected
    // language needs; a project that needs no Rust is never forced to
    // provide the Rust set.
    let language = detect_preflight_language(project_dir);
    if let Some(tools) = language_required_tools(language) {
        for name in tools.iter().copied() {
            let path = locate_system_binary(name, runner)?;
            verified.push(format!("{language}:{name} at {}", path.display()));
        }
    }
    Ok(verified)
}

/// Detect the project's language for the preflight, falling back to the
/// always-needed utilities when no language is detected (an uninitialized
/// project needs no language tools yet).
fn detect_preflight_language(project_dir: &Path) -> &'static str {
    crate::language_vendoring::detect_language_strategy(project_dir)
        .map(|strategy| strategy.id())
        .unwrap_or("none")
}

/// The language-required tools the preflight guarantees, in priority order.
/// A non-Rust project does not need the Rust set, so it is never checked or
/// forced; the set is exactly what the project's language needs.
/// The language-required tools for a detected language, in priority order.
/// Returns `None` when no required set is known for the language, so an
/// unknown language guarantees only the always-needed utilities.
pub(crate) fn language_required_tools(language: &str) -> Option<&'static [&'static str]> {
    LANGUAGE_REQUIRED_TOOLS
        .iter()
        .find(|(id, _)| *id == language)
        .map(|(_, tools)| *tools)
}

/// The language-required tool sets, keyed by the stable language identifier
/// from [`crate::language_vendoring::detect_language_strategy`].
const LANGUAGE_REQUIRED_TOOLS: &[(&str, &[&str])] = &[
    (
        "rust",
        &[
            "rustup",
            "cc",
            "ar",
            "as",
            "cargo",
            "rustc",
            "rustdoc",
            "rustfmt",
            "cargo-clippy",
            "clippy-driver",
        ],
    ),
    ("go", &["go", "gofmt"]),
    ("python", &["python3"]),
    ("javascript", &["node"]),
    // C/C++: a C compiler is the guarantee; either gcc or clang satisfies it.
    ("c", &["gcc", "clang"]),
    ("c-vcpkg", &["gcc", "clang"]),
];

/// Run offline, network-denied `cargo test --locked` verification for a vendored
/// Rust project through the closed Cargo topology.
///
/// Enforces vendoring readiness (failing closed when the project is not vendored,
/// the lockfile drifted, or material is missing), resolves the immutable
/// toolchain, provisions a fresh read-only approved Cargo home and a writable,
/// disjoint target/HOME scratch, and delegates to
/// [`execute_offline_cargo_verification`]. A sandbox infrastructure failure fails
/// closed and never builds on the host.
pub fn run_offline_cargo_verification(
    config: &SandboxConfig,
    project_root: &Path,
    vcs_selection: VcsSelection,
    probe: &SandboxProbe,
    policy_identity: &str,
    component_dir: &Path,
    options: ExecutionOptions,
) -> Result<ExecutionResult> {
    let runner = runner_identity(config, project_root, vcs_selection)?;
    if runner.digest != probe.runner_digest {
        return Err(KvistError::SandboxUnavailable {
            runner: config.runner.clone(),
            reason: "the verification runner changed after the approved capability probe".into(),
        });
    }
    with_offline_cargo_workspace(
        config,
        project_root,
        crate::vendor_command::ProtectedCargoAdmission {
            vcs: vcs_selection,
            runner: &runner,
            backend: &probe.backend,
            policy_identity,
        },
        TaskSource {
            project_dir: project_root,
            component_dir,
        },
        None,
        false,
        |request, _| execute_offline_cargo_verification(config, request, options),
    )
}

#[derive(Default)]
pub(crate) struct RustBaselineCache {
    /// Last observed build/lint baseline, keyed by the exact command
    /// string. The verification baseline runs both a build and a
    /// lint stage; a single slot would let the second stage mistake
    /// the first stage's cached result for its own.
    observed: std::collections::BTreeMap<String, (BaselineInputs, ExecutionResult)>,
    test: Option<(BaselineInputs, Option<String>)>,
    /// Durable, per-component verification records shared across runs.
    /// A record is only trusted when every tracked input still matches
    /// its recorded fingerprint, so any change invalidates it. This is
    /// always present (never `Option`): a fresh cache must consult the
    /// on-disk records from the first lookup, not only after a store
    /// has created the field, or `verify` (and every other baseline
    /// caller) would re-run its first stage on every invocation.
    durable: DurableVerificationCache,
}

/// A durable record of a component's last *successful* verification.
/// Only successes are persisted: a failure must always be re-observed,
/// never remembered, so a flaky failure is retried rather than cached.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct DurableVerificationRecord {
    schema_version: u32,
    /// Project-relative component directory the record belongs to.
    component: String,
    /// Identity of the approval policy, lockfile, toolchain and
    /// projection directory the verification ran under.
    lock: String,
    policy: String,
    directory: String,
    toolchain: String,
    /// Fingerprint of every tracked input at verification time.
    paths: Vec<(String, (u64, u64, u64, i64, i64, i64, i64))>,
    /// Command whose success this record attests (e.g. `cargo test`).
    command: String,
    /// RFC 3339 timestamp of the successful verification.
    verified_at: String,
}

impl DurableVerificationRecord {
    fn from_inputs(
        component: &Path,
        inputs: &BaselineInputs,
        command: &str,
        verified_at: String,
    ) -> Option<Self> {
        let component = component.to_str()?.to_owned();
        Some(Self {
            schema_version: 1,
            component,
            lock: inputs.lock.clone(),
            policy: inputs.policy.clone(),
            directory: inputs.directory.clone(),
            toolchain: inputs.toolchain.to_string_lossy().into_owned(),
            paths: inputs
                .paths
                .iter()
                .map(|(path, fingerprint)| {
                    (
                        path.to_string_lossy().into_owned(),
                        (
                            fingerprint.0,
                            fingerprint.1,
                            fingerprint.2,
                            fingerprint.3,
                            fingerprint.4,
                            fingerprint.5,
                            fingerprint.6,
                        ),
                    )
                })
                .collect(),
            command: command.to_owned(),
            verified_at,
        })
    }

    fn matches(&self, component: &Path, inputs: &BaselineInputs) -> bool {
        if self.component != component.to_string_lossy()
            || self.lock != inputs.lock
            || self.policy != inputs.policy
            || self.directory != inputs.directory
            || self.toolchain != inputs.toolchain.to_string_lossy()
            || self.paths.len() != inputs.paths.len()
        {
            return false;
        }
        self.paths.iter().zip(inputs.paths.iter()).all(
            |((recorded_path, recorded), (path, fingerprint))| {
                recorded_path == &path.to_string_lossy()
                    && *recorded
                        == (
                            fingerprint.0,
                            fingerprint.1,
                            fingerprint.2,
                            fingerprint.3,
                            fingerprint.4,
                            fingerprint.5,
                            fingerprint.6,
                        )
            },
        )
    }
}

fn durable_verification_cache_path(project_root: &Path, component: &Path) -> PathBuf {
    let relative = component
        .strip_prefix(project_root)
        .map(|relative| relative.to_string_lossy().into_owned())
        .unwrap_or_else(|_| component.to_string_lossy().into_owned());
    let key = digest_label(relative.as_bytes());
    roetter::state_root(Some(project_root))
        .map(|scope| scope.cache.join("verification").join(format!("{key}.json")))
        .unwrap_or_else(|_| project_root.join(".kvist").join(format!("{key}.json")))
}

fn read_durable_verification(
    project_root: &Path,
    component: &Path,
    command: &str,
) -> Option<DurableVerificationRecord> {
    let path = durable_verification_cache_path(project_root, component);
    let contents = fs::read_to_string(&path).ok()?;
    let record: DurableVerificationRecord = serde_json::from_str(&contents).ok()?;
    (record.schema_version == 1 && record.command == command).then_some(record)
}

fn write_durable_verification(
    project_root: &Path,
    component: &Path,
    record: &DurableVerificationRecord,
) -> Result<()> {
    let path = durable_verification_cache_path(project_root, component);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|source| KvistError::Io {
            operation: "create durable verification cache directory",
            path: parent.to_path_buf(),
            source,
        })?;
    }
    let contents = serde_json::to_string(record).map_err(|error| KvistError::Io {
        operation: "serialize durable verification record",
        path: path.clone(),
        source: io::Error::other(error.to_string()),
    })?;
    crate::file_io::replace_file_atomically(&path, &contents)
}

fn durable_now() -> String {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or_else(
            |_| String::new(),
            |duration| format!("{}s", duration.as_secs()),
        )
}

#[derive(Default)]
struct DurableVerificationCache {
    loaded: bool,
}

impl DurableVerificationCache {
    fn load(&mut self) {
        self.loaded = true;
    }

    fn lookup(
        &mut self,
        project_root: &Path,
        component: &Path,
        inputs: &BaselineInputs,
        command: &str,
    ) -> Option<DurableVerificationRecord> {
        self.load();
        let record = read_durable_verification(project_root, component, command)?;
        record.matches(component, inputs).then_some(record)
    }

    fn store(
        &mut self,
        project_root: &Path,
        component: &Path,
        inputs: &BaselineInputs,
        command: &str,
    ) {
        self.load();
        let Some(record) =
            DurableVerificationRecord::from_inputs(component, inputs, command, durable_now())
        else {
            return;
        };
        let _ = write_durable_verification(project_root, component, &record);
    }
}

#[derive(Clone, PartialEq, Eq)]
struct BaselineInputs {
    paths: Vec<(PathBuf, rust_environment::Fingerprint)>,
    lock: String,
    policy: String,
    directory: String,
    toolchain: PathBuf,
}

impl BaselineInputs {
    fn capture(
        request: &OfflineCargoVerification<'_>,
        projection: &cargo_context::CargoContext,
    ) -> Self {
        Self {
            paths: projection.tracked.clone(),
            lock: request.lockfile_digest.clone(),
            policy: request.policy_identity.to_owned(),
            directory: projection.directory.clone(),
            toolchain: request.toolchain_root.to_owned(),
        }
    }

    fn is_current(&self) -> bool {
        self.paths.iter().all(|(path, before)| {
            fs::symlink_metadata(path)
                .is_ok_and(|after| rust_environment::fingerprint(&after) == *before)
        })
    }
}

/// The exact unit-test command a component baseline runs for
/// `component_dir`: package-scoped when the component declares a
/// package, workspace-wide otherwise. Callers use this for retained
/// diagnostics and recorded evidence so the label matches the
/// command that actually ran.
pub(crate) fn unit_test_command_label(config: &SandboxConfig, component_dir: &Path) -> String {
    match cargo_context::package_name(config, component_dir) {
        Ok(Some(package)) => {
            format!("cargo test --offline --locked --lib --bins --package {package}")
        }
        _ => "cargo test --offline --locked --lib --bins --workspace".to_owned(),
    }
}

pub(crate) fn check_rust_test_baseline(
    config: &SandboxConfig,
    project_root: &Path,
    scope: crate::vendor_command::ProtectedCargoAdmission<'_>,
    source: TaskSource<'_>,
    timeout: Duration,
    output_limit: usize,
    cache: &mut RustBaselineCache,
    retain: impl FnOnce(&ExecutionResult) -> String,
    attribute: impl FnMut(&ExecutionResult) -> Result<()>,
) -> Result<()> {
    check_rust_test_baseline_inner(
        config,
        project_root,
        scope,
        source,
        timeout,
        output_limit,
        cache,
        retain,
        attribute,
        false,
    )
}

#[allow(clippy::too_many_arguments)]
fn check_rust_test_baseline_inner(
    config: &SandboxConfig,
    project_root: &Path,
    scope: crate::vendor_command::ProtectedCargoAdmission<'_>,
    source: TaskSource<'_>,
    timeout: Duration,
    output_limit: usize,
    cache: &mut RustBaselineCache,
    retain: impl FnOnce(&ExecutionResult) -> String,
    mut attribute: impl FnMut(&ExecutionResult) -> Result<()>,
    workspace: bool,
) -> Result<()> {
    let cancellation = sav::CancellationToken::new();
    // A component baseline is that component's own unit gate, so it
    // pins the test stage to the owning package whenever the
    // component declares one; only a whole-workspace baseline (or a
    // component without a package manifest) runs the workspace-wide
    // unit stage. A sibling member's red unit test must defer that
    // member's tasks, never this component's.
    let component_package = (!workspace)
        .then(|| cargo_context::package_name(config, source.component_dir))
        .transpose()?
        .flatten();
    with_offline_cargo_workspace(
        config,
        project_root,
        scope,
        source,
        Some(&cancellation),
        workspace,
        |request, projection| {
            let unit_stage = component_package.as_ref().map_or(
                native_cargo::OfflineCommand::TestUnit,
                |package| native_cargo::OfflineCommand::TestUnitPackage {
                    package: package.clone(),
                },
            );
            let unit_command = format!("cargo {}", unit_stage.clone().arguments().join(" "));
            let inputs = projection.map(|projection| BaselineInputs::capture(request, projection));
            let unavailable = |cause: &str| KvistError::SandboxUnavailable {
                runner: config.runner.clone(),
                reason: format!(
                    "shared Rust verification baseline (`cargo test --offline --locked`): \
                     {cause}. Repair the approved verification lane before retrying this component."
                ),
            };
            if let Some((previous, failure)) = &cache.test
                && inputs.as_ref() == Some(previous)
            {
                return failure
                    .as_deref()
                    .map_or(Ok(()), |reason| Err(unavailable(reason)));
            }
            // Reuse a durable success for this exact component and
            // tracked inputs; failures are never persisted, so a red
            // baseline is always re-observed rather than remembered.
            if let Some(inputs) = &inputs
                && cache
                    .durable
                    .lookup(project_root, source.component_dir, inputs, &unit_command)
                    .is_some()
            {
                tracing::debug!(
                    component = %source.component_dir.display(),
                    "reusing durable component test verification"
                );
                return Ok(());
            }
            let started = Instant::now();
            // The preflight baseline is the component's unit gate only:
            // integration targets belong to the deferred whole-workspace
            // integration pass, so a red integration suite must not defer
            // this component's tasks before inference runs.
            let run = |request: &OfflineCargoVerification<'_>, timeout, parallelism| {
                execute_offline_cargo_request(
                    config,
                    request,
                    ExecutionOptions {
                        timeout: Some(timeout),
                        output_limit: Some(output_limit),
                        live_stdout: None,
                    },
                    unit_stage.clone(),
                    projection,
                    parallelism,
                    Some(&cancellation),
                )
            };
            let mut parallelism = CargoParallelism::Normal;
            let mut result = run(request, timeout, parallelism)?;
            if result.cancelled || sav::take_interrupted() {
                return Err(KvistError::Sav(sav::Error::Cancelled));
            }
            let remaining = timeout.saturating_sub(started.elapsed());
            if result.process_limit_exceeded() && !remaining.is_zero() {
                reset_cargo_home_mountpoint(request.scratch_host_dir)?;
                parallelism = CargoParallelism::Serial;
                result = run(request, remaining, parallelism)?;
            }
            if result.cancelled || sav::take_interrupted() {
                return Err(KvistError::Sav(sav::Error::Cancelled));
            }
            let mut retry_scratch = None;
            if let Some(cause) = compiler_crash_cause(&result)
                && started.elapsed() < timeout
            {
                let scratch = cargo_scratch(config, Some(project_root))?;
                let remaining = timeout.saturating_sub(started.elapsed());
                if !remaining.is_zero() {
                    tracing::warn!(
                        "Rust verification baseline hit a compiler crash ({cause}); retrying once from a clean scratch"
                    );
                    result = run(
                        &OfflineCargoVerification {
                            scratch_host_dir: scratch.path(),
                            ..request.clone()
                        },
                        remaining,
                        parallelism,
                    )?;
                    retry_scratch = Some(scratch);
                }
            }
            if result.cancelled || sav::take_interrupted() {
                return Err(KvistError::Sav(sav::Error::Cancelled));
            }
            if let Some(reason) = cargo_storage_exhaustion(&result) {
                let evidence = retain(&result);
                return Err(storage_blocker(
                    config,
                    retry_scratch
                        .as_ref()
                        .map_or(request.scratch_host_dir, tempfile::TempDir::path),
                    &format!("{reason}{evidence}"),
                ));
            }
            let failure = rust_test_baseline_failure(&result).map(|cause| {
                let evidence = retain(&result);
                format!("{cause}{evidence}")
            });
            // A red baseline whose failures are all outside this task's
            // write scope must not consume inference or repair rounds;
            // the caller defers it before authoring starts.
            if result.output.status.code() == Some(101) {
                attribute(&result)?;
            }
            if let Some(inputs) = inputs {
                if !inputs.is_current() {
                    return Err(unavailable("inputs changed while running the baseline"));
                }
                // Only a green run may be persisted: `failure` is also
                // `None` for ordinary test failures (exit 101), which must
                // never be remembered as a success.
                if result.output.status.success() {
                    cache
                        .durable
                        .store(project_root, source.component_dir, &inputs, &unit_command);
                }
                cache.test = Some((inputs, failure.clone()));
            }
            failure
                .as_deref()
                .map_or(Ok(()), |reason| Err(unavailable(reason)))
        },
    )
}

fn rust_test_baseline_failure(result: &ExecutionResult) -> Option<String> {
    let exit = result.output.status.code();
    if result.timed_out {
        Some("the test command timed out".into())
    } else if result.output_limit_exceeded {
        Some("the test command exceeded the sandbox output limit".into())
    } else if result.process_limit_exceeded() {
        Some("the test command exceeded the sandbox process/thread limit".into())
    } else if let Some(cause) = compiler_crash_cause(result) {
        Some(cause.into())
    } else if let Some(signal) = rust_test_baseline_signal(&result.output) {
        Some(if signal == nix::libc::SIGXFSZ {
            "a test process was killed by the file-size limit (SIGXFSZ)".into()
        } else {
            format!("a verification process was terminated by a signal (signal: {signal})")
        })
    } else if !matches!(exit, Some(0 | 101)) {
        Some(format!(
            "Cargo did not return a test verdict (exit {exit:?})"
        ))
    } else {
        None
    }
}

fn cargo_storage_exhaustion(result: &ExecutionResult) -> Option<&'static str> {
    if result.output.status.success() {
        return None;
    }
    let stderr = String::from_utf8_lossy(&result.output.stderr);
    stderr.lines().find_map(|line| {
        let line = line.trim();
        let compiler_error = line.starts_with("error:")
            || line.starts_with("rustc-LLVM ERROR:")
            || line.starts_with("LLVM ERROR:")
            || line.starts_with("Disk quota exceeded (os error ")
            || line.starts_with("No space left on device (os error ");
        if !compiler_error {
            return None;
        }
        if line.contains("Disk quota exceeded") {
            Some("disk quota exceeded (EDQUOT)")
        } else if line.contains("No space left on device") {
            Some("no space left on device (ENOSPC)")
        } else {
            None
        }
    })
}

fn storage_blocker(config: &SandboxConfig, scratch: &Path, cause: &str) -> KvistError {
    let volume = scratch.parent().unwrap_or(scratch);
    crate::rust_readiness::blocked(sandbox_error(
        config,
        "use private Cargo build storage",
        io::Error::other(format!(
            "verification storage backed by `{}`: {cause}; free capacity or set \
             KVIST_CARGO_SCRATCH_DIR to an existing directory on a larger filesystem, then reverify",
            volume.display(),
        )),
    ))
}

fn cargo_scratch(config: &SandboxConfig, project: Option<&Path>) -> Result<tempfile::TempDir> {
    let configured = std::env::var_os("KVIST_CARGO_SCRATCH_DIR").map(PathBuf::from);
    let root = match &configured {
        Some(path) => path.clone(),
        None => roetter::state_root(project)?.cache,
    };
    let prepare = || -> io::Result<tempfile::TempDir> {
        if !root.is_absolute() {
            return Err(io::Error::other("KVIST_CARGO_SCRATCH_DIR must be absolute"));
        }
        if configured.is_none() {
            match fs::create_dir_all(&root) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
        }
        if !fs::symlink_metadata(&root)?.is_dir() {
            return Err(io::Error::other(
                "Cargo scratch base must be an ordinary directory",
            ));
        }
        let scratch = tempfile::Builder::new()
            .prefix(".cargo-scratch-")
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in(&root)?;
        let capacity = rustix::fs::statvfs(scratch.path())?;
        tracing::info!(
            location = %root.display(),
            available_bytes = capacity.f_bavail.saturating_mul(capacity.f_frsize),
            available_inodes = capacity.f_favail,
            "measured Cargo scratch filesystem capacity (may not reflect per-user quota)"
        );
        Ok(scratch)
    };
    prepare().map_err(|error| {
        crate::rust_readiness::blocked(sandbox_path_error(
            config,
            "prepare private Cargo scratch (override with KVIST_CARGO_SCRATCH_DIR)",
            &root,
            error,
        ))
    })
}

/// A rustc/LLVM crash (killed by SIGSEGV/SIGABRT) in the baseline is a
/// transient environment failure, not a project verdict, so it earns one
/// clean-scratch retry before the component is fenced.
fn compiler_crash_cause(result: &ExecutionResult) -> Option<&'static str> {
    if result.timed_out || result.output_limit_exceeded || result.process_limit_exceeded() {
        return None;
    }
    let stderr = String::from_utf8_lossy(&result.output.stderr);
    rust_test_baseline_child_signals(&result.output, &stderr).find_map(|(command, signal)| {
        if command.split_ascii_whitespace().next() != Some("/rust/runtime/bin/rustc") {
            return None;
        }
        // A compiler crash is a transient environment failure, not a project
        // verdict. SIGSEGV is the classic rustc/LLVM stack exhaustion, whose
        // known remedy is a larger compiler thread stack via RUST_MIN_STACK;
        // naming it makes the diagnostic actionable rather than merely a signal
        // report. SIGABRT (for example an OOM abort) is reported as a crash
        // without that specific remedy.
        match signal {
            nix::libc::SIGSEGV => Some(
                "rustc terminated by SIGSEGV (compiler crash); this usually indicates                  compiler stack exhaustion - retry once from a clean scratch, and if it                  recurs raise the compiler thread stack with RUST_MIN_STACK (the sandbox already defaults it to 33554432; set a larger value to override)",
            ),
            nix::libc::SIGABRT => Some("rustc terminated by SIGABRT (compiler crash)"),
            _ => None,
        }
    })
}

fn rust_test_baseline_signal(output: &std::process::Output) -> Option<i32> {
    use std::os::unix::process::ExitStatusExt;

    output.status.signal().or_else(|| {
        let stderr = String::from_utf8_lossy(&output.stderr);
        rust_test_baseline_child_signals(output, &stderr)
            .next()
            .map(|(_, signal)| signal)
    })
}

fn rust_test_baseline_child_signals<'a>(
    output: &std::process::Output,
    stderr: &'a str,
) -> impl Iterator<Item = (&'a str, i32)> {
    // Cargo uses the same exit code for a killed child and a failed assertion.
    stderr
        .lines()
        .filter(move |_| output.status.code() == Some(101))
        .filter_map(|line| {
            let line = line.trim_start();
            let process = line
                .strip_prefix("process didn't exit successfully: `")
                .or_else(|| line.strip_prefix("process did not exit successfully: `"))?;
            let (command, signal) = process.rsplit_once("` (signal: ")?;
            let number = signal
                .strip_suffix(')')?
                .split([',', ' '])
                .next()?
                .parse()
                .ok()?;
            (number > 0).then_some((command, number))
        })
}

/// Outcome of one raw workspace stage, distinguished from the baseline
/// helpers above: a stage that ran and returned a verdict (exit 101 is a
/// verdict, not an infrastructure error) reports `Ran`; a stage proven
/// green by a durable record for the same tracked inputs reports
/// `Cached`.
pub(crate) enum WorkspaceStageOutcome {
    Ran(ExecutionResult),
    Cached,
}

/// Which tests the `test` stage of `kvist verify` runs: unit tests
/// only, integration tests only, or both (the default). The variants
/// map to distinct Cargo argv shapes, so the durable cache key (the
/// exact command string) never lets a green unit-only run stand in
/// for an unrun integration suite, or vice versa.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum WorkspaceTestSelection {
    UnitOnly,
    IntegrationOnly,
    Both,
}

#[derive(Clone, Default)]
pub(crate) struct WorkspaceRepairScope {
    pub(crate) manifests: std::collections::BTreeSet<PathBuf>,
    pub(crate) roots: std::collections::BTreeSet<PathBuf>,
}

pub(crate) fn workspace_repair_scope(
    config: &SandboxConfig,
    project: &Path,
) -> Result<WorkspaceRepairScope> {
    Ok(
        cargo_context::prepare_workspace_verification(config, project, Instant::now())?
            .repair_scope,
    )
}

/// Run one workspace stage (format, lint, build, or test) and return its raw
/// verdict. Unlike the task baselines, exit 101 is reported, not
/// swallowed. A successful stage is recorded in the durable cache so a
/// later invocation with unchanged tracked inputs skips it; failures
/// are never recorded, so they are always re-observed.
#[allow(clippy::too_many_arguments)]
pub(crate) fn check_rust_workspace_stage(
    config: &SandboxConfig,
    project_root: &Path,
    scope: crate::vendor_command::ProtectedCargoAdmission<'_>,
    source_project: &Path,
    stage_name: &str,
    test_selection: WorkspaceTestSelection,
    timeout: Duration,
    output_limit: usize,
    cache: &mut RustBaselineCache,
    cancellation: &sav::CancellationToken,
    edits: &[quality::FixEdit],
) -> Result<WorkspaceStageOutcome> {
    // The caller passes the report label for the test stage
    // ("test (unit only)" and friends, from
    // `task_commands::verify::TestSelection`), not the bare "test":
    // recognize all three labels here and let the explicit
    // `test_selection` argument pick the Cargo command. The
    // integration-only command names every integration target, which
    // only the projection knows, so it is built inside the closure
    // below; the other commands are fixed argv shapes.
    let stage = match stage_name {
        "format" => Some(native_cargo::OfflineCommand::WorkspaceFormatCheck),
        "lint" => Some(native_cargo::OfflineCommand::WorkspaceLint),
        "build" => Some(native_cargo::OfflineCommand::WorkspaceBuild),
        "test" | "test (unit only)" | "test (unit and integration)" => match test_selection {
            WorkspaceTestSelection::UnitOnly => Some(native_cargo::OfflineCommand::TestUnit),
            WorkspaceTestSelection::IntegrationOnly => None,
            WorkspaceTestSelection::Both => Some(native_cargo::OfflineCommand::TestAll),
        },
        "test (integration only)" => None,
        _ => {
            return Err(KvistError::SandboxUnavailable {
                runner: config.runner.clone(),
                reason: format!("unknown workspace stage `{stage_name}`"),
            });
        }
    };
    let source = TaskSource {
        project_dir: source_project,
        component_dir: source_project,
    };
    with_offline_cargo_workspace(
        config,
        project_root,
        scope,
        source,
        Some(cancellation),
        true,
        |request, projection| {
            if cancellation.is_cancelled() || sav::take_interrupted() {
                return Err(KvistError::Sav(sav::Error::Cancelled));
            }
            let candidate = if edits.is_empty() {
                None
            } else {
                let projection = projection.ok_or_else(|| {
                    invalid_request_input(config, "repair requires a Cargo projection")
                })?;
                Some(quality::repair_projection(
                    config,
                    source_project,
                    request.scratch_host_dir,
                    projection,
                    edits,
                )?)
            };
            let projection = candidate.as_ref().or(projection);
            // Resolve the integration-only command from the
            // projection's target enumeration: naming every
            // integration target is the only Cargo spelling that
            // runs exactly those and no unit tests.
            let stage = match stage {
                Some(stage) => stage,
                None => {
                    let Some(projection) = projection else {
                        return Err(invalid_request_input(config, "no Cargo test projection"));
                    };
                    let targets = if edits.iter().any(|edit| {
                        edit.relative_path.ends_with("Cargo.toml") || edit.original_digest.is_none()
                    }) {
                        let mut manifests = BTreeMap::new();
                        for grant in &projection.grants {
                            let path = Path::new(&grant.destination);
                            if !path.ends_with("Cargo.toml") {
                                continue;
                            }
                            let relative = path.strip_prefix("/rust/project").map_err(|_| {
                                invalid_request_input(
                                    config,
                                    "unexpected Cargo manifest projection",
                                )
                            })?;
                            let root = relative.parent().ok_or_else(|| {
                                invalid_request_input(config, "projected manifest has no parent")
                            })?;
                            let contents = crate::file_io::read_text_bounded(
                                Path::new(&grant.source),
                                1 << 20,
                            )
                            .map_err(|source| KvistError::Io {
                                operation: "read staged Cargo manifest",
                                path: project_root.join(relative),
                                source,
                            })?;
                            let manifest = contents.parse::<toml::Value>().map_err(|error| {
                                invalid_request_input(config, &error.to_string())
                            })?;
                            manifests.insert(source_project.join(root), manifest);
                        }
                        let additions: Vec<_> = edits
                            .iter()
                            .filter(|edit| edit.original_digest.is_none())
                            .map(|edit| source_project.join(&edit.relative_path))
                            .collect();
                        cargo_context::integration_targets_with_additions(&manifests, &additions)
                    } else {
                        projection.integration_targets.clone()
                    };
                    native_cargo::OfflineCommand::test_integration(targets)
                }
            };
            let inputs = projection
                .filter(|_| candidate.is_none() && source_project == project_root)
                .map(|projection| BaselineInputs::capture(request, projection));
            let command = format!("cargo {}", stage.clone().arguments().join(" "));
            if let Some(inputs) = &inputs
                && cache
                    .durable
                    .lookup(project_root, project_root, inputs, &command)
                    .is_some()
            {
                tracing::debug!(
                    component = %project_root.display(),
                    %command,
                    "reusing durable workspace verification"
                );
                return Ok(WorkspaceStageOutcome::Cached);
            }
            crate::run_reporting::pre_verification_start(&command);
            let result = execute_offline_cargo_request(
                config,
                request,
                ExecutionOptions {
                    timeout: Some(timeout),
                    output_limit: Some(output_limit),
                    live_stdout: candidate
                        .is_none()
                        .then(crate::live_verification::verbatim_sink)
                        .flatten(),
                },
                stage,
                projection,
                CargoParallelism::Normal,
                Some(cancellation),
            );
            let result = match result {
                Ok(result) => result,
                Err(error) => {
                    crate::run_reporting::pre_verification_end(&command, false);
                    return Err(error);
                }
            };
            crate::run_reporting::pre_verification_end(&command, result.output.status.success());
            if result.cancelled || sav::take_interrupted() {
                return Err(KvistError::Sav(sav::Error::Cancelled));
            }
            if let Some(reason) = cargo_storage_exhaustion(&result) {
                return Err(storage_blocker(config, request.scratch_host_dir, reason));
            }
            let exit = result.output.status.code();
            // Preserve the runner's own diagnostic: a non-verdict exit
            // (for example a stale `galla` rejecting a newer argv shape
            // with exit 2) is otherwise reported only as "no verdict",
            // which hides the one line that explains the failure.
            let runner_diagnostic = {
                let stderr = String::from_utf8_lossy(&result.output.stderr);
                let stdout = String::from_utf8_lossy(&result.output.stdout);
                let text = if stderr.trim().is_empty() {
                    &stdout
                } else {
                    &stderr
                };
                let trimmed = text.trim();
                if trimmed.is_empty() {
                    String::new()
                } else {
                    let excerpt: String = trimmed.chars().take(1024).collect();
                    format!("\nRunner diagnostic:\n{excerpt}")
                }
            };
            let verdict = if result.timed_out
                || result.output_limit_exceeded
                || result.process_limit_exceeded()
            {
                Err(KvistError::SandboxUnavailable {
                    runner: config.runner.clone(),
                    reason: format!(
                        "workspace stage `{command}` was interrupted by its deadline or output bound (exit {exit:?}); no verdict was obtained. Repair the approved verification lane and retry.{runner_diagnostic}"
                    ),
                })
            } else if !workspace_stage_has_verdict(stage_name, exit) {
                Err(KvistError::SandboxUnavailable {
                    runner: config.runner.clone(),
                    reason: format!(
                        "workspace stage `{command}` returned no verdict (exit {exit:?}); repair the approved verification lane and retry.{runner_diagnostic}"
                    ),
                })
            } else {
                Ok(())
            };
            verdict?;
            if let Some(inputs) = inputs
                && inputs.is_current()
                && result.output.status.success()
            {
                cache
                    .durable
                    .store(project_root, project_root, &inputs, &command);
            }
            Ok(WorkspaceStageOutcome::Ran(result))
        },
    )
}

fn workspace_stage_has_verdict(stage: &str, exit: Option<i32>) -> bool {
    matches!(exit, Some(0) | Some(101)) || stage == "format" && exit == Some(1)
}

#[cfg(test)]
mod workspace_verdict_tests {
    use super::workspace_stage_has_verdict;

    #[test]
    fn rustfmt_differences_are_a_verdict_not_a_runner_failure() {
        assert!(workspace_stage_has_verdict("format", Some(1)));
        assert!(workspace_stage_has_verdict("lint", Some(101)));
        assert!(!workspace_stage_has_verdict("lint", Some(1)));
        assert!(!workspace_stage_has_verdict("format", Some(2)));
        assert!(!workspace_stage_has_verdict("test", None));
    }
}

pub(crate) fn check_rust_verification_baseline(
    config: &SandboxConfig,
    project_root: &Path,
    scope: crate::vendor_command::ProtectedCargoAdmission<'_>,
    source: TaskSource<'_>,
    timeout: Duration,
    output_limit: usize,
    contract_writer: bool,
    cache: &mut RustBaselineCache,
    inspect: impl FnMut(&str, &ExecutionResult) -> Result<()>,
) -> Result<()> {
    check_rust_verification_baseline_inner(
        config,
        project_root,
        scope,
        source,
        timeout,
        output_limit,
        contract_writer,
        cache,
        inspect,
        false,
    )
}

#[allow(clippy::too_many_arguments)]
fn check_rust_verification_baseline_inner(
    config: &SandboxConfig,
    project_root: &Path,
    scope: crate::vendor_command::ProtectedCargoAdmission<'_>,
    source: TaskSource<'_>,
    timeout: Duration,
    output_limit: usize,
    contract_writer: bool,
    cache: &mut RustBaselineCache,
    mut inspect: impl FnMut(&str, &ExecutionResult) -> Result<()>,
    workspace: bool,
) -> Result<()> {
    let check_build = contract_writer
        || cargo_context::has_local_dependencies(config, source.project_dir, source.component_dir)?;
    if !check_build {
        return Ok(());
    }
    let cancellation = sav::CancellationToken::new();
    with_offline_cargo_workspace(
        config,
        project_root,
        scope,
        source,
        Some(&cancellation),
        workspace,
        |request, projection| {
            if sav::take_interrupted() {
                return Err(KvistError::Sav(sav::Error::Cancelled));
            }
            let inputs = projection.map(|projection| BaselineInputs::capture(request, projection));
            // Only the build stage is a baseline prerequisite. The
            // lint gate runs after authoring (where `CheckAllTargets`
            // surfaces compile errors first); running it preflight
            // proved fragile in fixture projects and added no
            // classification benefit over the build stage.
            let stages = [(
                native_cargo::OfflineCommand::Build,
                "cargo build --offline --locked",
            )];
            for (stage, command) in stages {
                let failure_code = 101;
                if let Some((previous, result)) = cache.observed.get(command)
                    && inputs.as_ref() == Some(previous)
                {
                    if result.output.status.code() == Some(failure_code) {
                        inspect(command, result)?;
                    }
                    continue;
                }
                // A previous run verified this exact component under
                // these exact tracked inputs; re-running would prove
                // nothing new. Any change to a tracked input
                // invalidates the record and falls through to a
                // fresh run. The durable store is keyed by command,
                // so each stage is cached independently.
                if let Some(inputs) = &inputs
                    && cache
                        .durable
                        .lookup(project_root, source.component_dir, inputs, command)
                        .is_some()
                {
                    tracing::debug!(
                        component = %source.component_dir.display(),
                        command,
                        "reusing durable component verification"
                    );
                    continue;
                }
                if timeout.is_zero() {
                    return Err(KvistError::SandboxUnavailable {
                        runner: config.runner.clone(),
                        reason: format!(
                            "Rust verification preflight exhausted its deadline before `{command}`"
                        ),
                    });
                }
                crate::run_reporting::pre_verification_start(command);
                let result = execute_offline_cargo_request(
                    config,
                    request,
                    ExecutionOptions {
                        timeout: Some(timeout),
                        output_limit: Some(output_limit),
                        live_stdout: crate::live_verification::verbatim_sink(),
                    },
                    stage.clone(),
                    projection,
                    CargoParallelism::Normal,
                    Some(&cancellation),
                );
                let result = match result {
                    Ok(result) => result,
                    Err(error) => {
                        crate::run_reporting::pre_verification_end(command, false);
                        return Err(error);
                    }
                };
                crate::run_reporting::pre_verification_end(command, result.output.status.success());
                if result.cancelled {
                    return Err(KvistError::Sav(sav::Error::Cancelled));
                }
                let exit = result.output.status.code();
                if let Some(reason) = cargo_storage_exhaustion(&result) {
                    if exit == Some(failure_code) {
                        tracing::warn!(command, %reason, "Rust baseline could not obtain a compiler verdict");
                    }
                    return Err(storage_blocker(config, request.scratch_host_dir, reason));
                }
                let unavailable = if result.timed_out {
                    Some("stage timed out")
                } else if result.output_limit_exceeded {
                    Some("stage exceeded the output limit")
                } else if result.process_limit_exceeded() {
                    Some("stage exceeded the sandbox process/thread limit")
                } else if exit != Some(0) && exit != Some(failure_code) {
                    Some("no compiler verdict was obtained")
                } else {
                    None
                };
                if let Some(reason) = unavailable {
                    return Err(KvistError::SandboxUnavailable {
                        runner: config.runner.clone(),
                        reason: format!(
                            "Rust verification preflight `{command}`: {reason} (exit {exit:?}); \
                             no inference ran. Repair the approved verification lane and retry."
                        ),
                    });
                }
                if let Some(inputs) = &inputs
                    && inputs.is_current()
                {
                    cache
                        .observed
                        .insert(command.to_owned(), (inputs.clone(), result.clone()));
                    if exit == Some(0) {
                        cache
                            .durable
                            .store(project_root, source.component_dir, inputs, command);
                    }
                }
                if exit == Some(failure_code) {
                    inspect(command, &result)?;
                }
            }
            Ok(())
        },
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn run_offline_cargo_quality_checks<T>(
    config: &SandboxConfig,
    project_root: &Path,
    scope: crate::vendor_command::ProtectedCargoAdmission<'_>,
    source: TaskSource<'_>,
    timeout: Duration,
    output_limit: usize,
    parallelism: &mut CargoParallelism,
    cancellation: Option<&sav::CancellationToken>,
    contract_tests: bool,
    named_cases: &[String],
    check_retry: impl Fn() -> Result<()>,
    mut record: impl FnMut(&str, &ExecutionResult, bool, &[String]) -> Result<(T, bool, Vec<String>)>,
) -> Result<T> {
    let fallback = sav::CancellationToken::new();
    // A non-contract task's unit gate is its own component's gate, so
    // it pins the lint and test stages to the owning package whenever
    // the component declares one. Contract tasks keep the
    // workspace-wide stages (their suite is an integration target).
    let component_package = (!contract_tests)
        .then(|| cargo_context::package_name(config, source.component_dir))
        .transpose()?
        .flatten();
    with_offline_cargo_workspace(
        config,
        project_root,
        scope,
        source,
        Some(cancellation.unwrap_or(&fallback)),
        false,
        |request, projection| {
            let started = Instant::now();
            let mut verify = |stage: native_cargo::OfflineCommand| {
                let command = format!("cargo {}", stage.clone().arguments().join(" "));
                loop {
                    let remaining = timeout.saturating_sub(started.elapsed());
                    if remaining.is_zero() {
                        return Err(KvistError::SandboxUnavailable {
                            runner: config.runner.clone(),
                            reason: format!(
                                "task verification exceeded its deadline before `{command}`"
                            ),
                        });
                    }
                    crate::run_reporting::verification_start(&command);
                    // Follow the stage live when stderr is a terminal; the
                    // bounded capture below is unchanged either way.
                    let mut live = crate::live_verification::LiveVerification::start_quiet(
                        &crate::run_reporting::stage_label(&command),
                    );
                    let result = execute_offline_cargo_request(
                        config,
                        request,
                        ExecutionOptions {
                            timeout: Some(remaining),
                            output_limit: Some(output_limit),
                            live_stdout: live.sink(),
                        },
                        stage.clone(),
                        projection,
                        *parallelism,
                        cancellation,
                    );
                    let result = match result {
                        Ok(result) => result,
                        Err(error) => {
                            live.finish(false, "", "");
                            return Err(error);
                        }
                    };
                    let stage_passed = result.output.status.success()
                        && !result.cancelled
                        && !result.timed_out
                        && !result.output_limit_exceeded;
                    live.finish(
                        stage_passed,
                        &String::from_utf8_lossy(&result.output.stdout),
                        &String::from_utf8_lossy(&result.output.stderr),
                    );
                    // Named cases are only demanded of a stage that can
                    // run them: the contract stage for contract-test
                    // tasks, and (for non-contract tasks) the targeted
                    // integration stage that follows a green unit
                    // stage. The unit stage itself never demands a
                    // named case: many named cases live in integration
                    // targets it does not run, and demanding one from
                    // it fails an otherwise green stage. The record
                    // callback reports which named cases the stage
                    // could not observe so the caller can run the
                    // stage that can.
                    // The unit stage demands named cases only when no
                    // integration stage can observe them: with
                    // integration targets present, unobserved names
                    // are deferred to the targeted integration stage
                    // instead of failing the unit gate.
                    let check_named_cases = match &stage {
                        native_cargo::OfflineCommand::ContractTest => contract_tests,
                        native_cargo::OfflineCommand::TestIntegration { .. } => !contract_tests,
                        native_cargo::OfflineCommand::TestUnit
                        | native_cargo::OfflineCommand::TestUnitPackage { .. } => projection
                            .is_none_or(|projection| projection.integration_targets.is_empty()),
                        _ => false,
                    };
                    // The record callback decides the stage's verdict
                    // from the raw result: exit-0 stages with unobserved
                    // named cases stay green (the names come back via
                    // `unobserved` so the caller can run a stage that
                    // can observe them), and only a stage that actually
                    // ran a named case and failed it is red. The unit
                    // stage reports unobserved names too (without
                    // demanding them), so the caller can run the
                    // targeted integration stage that can observe
                    // cases the unit stage does not run.
                    let expected: &[String] = match &stage {
                        native_cargo::OfflineCommand::TestUnit
                        | native_cargo::OfflineCommand::TestUnitPackage { .. }
                        | native_cargo::OfflineCommand::TestIntegration { .. }
                        | native_cargo::OfflineCommand::ContractTest => named_cases,
                        _ => &[],
                    };
                    // The record callback derives the stage verdict
                    // from the raw result: an exit-0 stage is green
                    // even when it could not observe every named
                    // case (the unobserved names come back so the
                    // caller can run the stage that can observe
                    // them), and only a stage that actually ran a
                    // named case and failed it is red.
                    let (evidence, passed, unobserved) =
                        record(&command, &result, check_named_cases, expected)?;
                    if let Some(reason) = cargo_storage_exhaustion(&result) {
                        return Err(storage_blocker(config, request.scratch_host_dir, reason));
                    }
                    if *parallelism == CargoParallelism::Normal && result.process_limit_exceeded() {
                        // The interrupted stage is already recorded by `record`
                        // above; retry only after confirming a safe retry point,
                        // then replay the exact command at the narrower
                        // host-selected parallelism for this attempt.
                        check_retry()?;
                        reset_cargo_home_mountpoint(request.scratch_host_dir)?;
                        *parallelism = CargoParallelism::Serial;
                        blad::diagnostic!(
                            "Galla ended `{command}` after exceeding its {} process/thread limit; retrying the same check with one Cargo job and one test thread.",
                            DEFAULT_MAX_PROCESSES
                        );
                        continue;
                    }
                    return Ok((evidence, passed, unobserved));
                }
            };
            let pre_test_stages = component_package.as_ref().map_or_else(
                || native_cargo::OfflineCommand::pre_test_checks(contract_tests),
                |package| native_cargo::OfflineCommand::pre_test_checks_for_package(package),
            );
            for stage in pre_test_stages {
                let (evidence, passed, _) = verify(stage)?;
                if !passed {
                    return Ok(evidence);
                }
                reset_cargo_home_mountpoint(request.scratch_host_dir)?;
            }
            if !contract_tests {
                // Unit tests are this component's own whitebox gate:
                // `#[cfg(test)]` modules in its `src/`, run in the
                // component's own projection (path dependencies are
                // inputs, not suites). Integration targets — the
                // component's `tests/` and the external blackbox
                // `tests/<member>/` suites — exercise cross-component
                // behaviour and are verified by the deferred
                // whole-workspace integration pass, never by this
                // component's task gate. Running them here let one
                // component's fixture or harness breakage block every
                // unrelated task in the component.
                //
                // Exception: a task's *named* regression cases are
                // part of its own gate. When the unit stage is green
                // but did not observe some named cases, run a
                // targeted integration stage over exactly the
                // projection's integration targets and demand the
                // cases there. A case that still is not observed
                // (for example a unit test of a binary target the
                // integration stage does not run) is reported as
                // unobserved, not failed: the gate stays green on
                // the evidence it could actually obtain, and the
                // whole-workspace integration pass owns the rest.
                let unit_stage = component_package.as_ref().map_or(
                    native_cargo::OfflineCommand::TestUnit,
                    |package| native_cargo::OfflineCommand::TestUnitPackage {
                        package: package.clone(),
                    },
                );
                let (unit_evidence, unit_passed, unit_unobserved) = verify(unit_stage)?;
                if !unit_passed {
                    return Ok(unit_evidence);
                }
                if named_cases.is_empty() || unit_unobserved.is_empty() {
                    return Ok(unit_evidence);
                }
                let targets = projection
                    .map(|projection| projection.integration_targets.clone())
                    .unwrap_or_default();
                if targets.is_empty() {
                    return Ok(unit_evidence);
                }
                reset_cargo_home_mountpoint(request.scratch_host_dir)?;
                let (evidence, passed, _) =
                    verify(native_cargo::OfflineCommand::test_integration(targets))?;
                // A green integration stage is evidence the named
                // cases pass; return the unit evidence so the
                // attempt's recorded command stays the unit gate.
                // A red integration stage is the failure to report.
                if passed {
                    return Ok(unit_evidence);
                }
                return Ok(evidence);
            }
            let (contract_evidence, passed, _) =
                verify(native_cargo::OfflineCommand::ContractTest)?;
            if !passed {
                return Ok(contract_evidence);
            }
            // A green named suite, after the lint and build stages, is
            // sufficient evidence for this component's contract task.
            // A full `cargo test` rerun here would only add failures
            // owned by other components or by tests this task cannot
            // modify; those are the integration pass's responsibility,
            // not a reason to hold this task back.
            Ok(contract_evidence)
        },
    )
}

fn reset_cargo_home_mountpoint(scratch: &Path) -> Result<()> {
    // Remove only the empty private-admin mountpoint; retain build output.
    let path = scratch.join("cargo-home");
    match fs::remove_dir(&path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(KvistError::Io {
            operation: "reset private Cargo home mountpoint between verification stages",
            path,
            source,
        }),
    }
}

fn with_offline_cargo_workspace<T>(
    config: &SandboxConfig,
    project_root: &Path,
    scope: crate::vendor_command::ProtectedCargoAdmission<'_>,
    source: TaskSource<'_>,
    protected_cancellation: Option<&sav::CancellationToken>,
    workspace: bool,
    run: impl FnOnce(&OfflineCargoVerification<'_>, Option<&cargo_context::CargoContext>) -> Result<T>,
) -> Result<T> {
    // Enforce vendoring readiness against the manifest and lock file. This fails
    // closed with a clear message when the project is not vendored, the lockfile
    // has drifted since vendoring, or a registry or Git dependency is absent.
    let project_workspace = protected_cancellation.is_some();
    let (toolchain, enforcement) = if let Some(cancellation) = protected_cancellation {
        crate::rust_readiness::verification_inputs(project_root, config, scope, cancellation)?
    } else {
        let enforcement =
            crate::language_vendoring::enforce_vendoring(project_root, false, Some(config))?;
        (
            crate::toolchain::resolve_pinned_toolchain(project_root, &config.runner)?,
            enforcement,
        )
    };
    if enforcement.language != "rust" {
        return Err(KvistError::SandboxUnavailable {
            runner: config.runner.clone(),
            reason: "verification routed to offline cargo verification but the project is not Rust"
                .to_owned(),
        });
    }
    if source.project_dir != project_root {
        cargo_context::require_lockfile_identity(
            config,
            source.project_dir,
            &enforcement.lockfile_digest,
        )?;
    }
    let component_dir = source.component_dir;

    // The read-only vendored registry and sandbox cargo configuration are the
    // mounts an offline build needs; their host sources come from the enforced
    // manifest. Each is pinned to its fixed sandbox destination.
    let mut registry = None;
    let mut git = None;
    for mount in &enforcement.mounts {
        match mount.destination.as_str() {
            native_cargo::REGISTRY => registry = Some(mount.source.clone()),
            native_cargo::GIT => git = Some(mount.source.clone()),
            _ => {}
        }
    }
    let runtime_bin = provision_toolchain_bin(project_root, &config.runner)?;
    if project_workspace {
        for tool in crate::toolchain::QUALITY_TOOLS {
            link_runtime_entry(
                runtime_bin.path(),
                tool,
                &format!("{CARGO_TOOLCHAIN_DEST}/bin/{tool}"),
                &config.runner,
            )?;
        }
        link_runtime_entry(
            runtime_bin.path(),
            "cargo",
            &format!("{CARGO_TOOLCHAIN_DEST}/bin/cargo"),
            &config.runner,
        )?;
    }
    let scratch = cargo_scratch(config, project_workspace.then_some(project_root))?;
    let projection = project_workspace
        .then(|| {
            let result = if workspace && component_dir == source.project_dir {
                cargo_context::prepare_workspace_verification(
                    config,
                    source.project_dir,
                    Instant::now(),
                )
            } else {
                cargo_context::prepare_verification(
                    config,
                    source.project_dir,
                    component_dir,
                    Instant::now(),
                )
            };
            result.or_else(|error| {
                crate::rust_readiness::require_lockfile(project_root)?;
                Err(error)
            })
        })
        .transpose()?;
    let staged_component = if projection.is_some() {
        None
    } else {
        prepare_native_component_verification_workspace(
            project_root,
            component_dir,
            &toolchain.cargo,
            &roetter::rust::cache::home()?,
            config,
        )?
    };
    let effective_component_dir = staged_component
        .as_ref()
        .map_or(component_dir, tempfile::TempDir::path);

    tracing::info!(
        component = %component_dir.display(),
        "executing native-cache offline Cargo verification"
    );

    let request = OfflineCargoVerification {
        project_root,
        vcs_selection: scope.vcs,
        toolchain_root: &toolchain.root,
        cargo_path: &toolchain.cargo,
        sources: CargoSources::Native {
            registry: registry.as_deref(),
            git: git.as_deref(),
        },
        runtime_bin: runtime_bin.path(),
        scratch_host_dir: scratch.path(),
        component_dir: effective_component_dir,
        lockfile_digest: enforcement.lockfile_digest,
        policy_identity: scope.policy_identity,
        backend: scope.backend,
        config,
        expected_runner: scope.runner,
    };

    run(&request, projection.as_ref())
}

fn prepare_native_component_verification_workspace(
    project_root: &Path,
    component_dir: &Path,
    cargo_path: &Path,
    cargo_home: &Path,
    config: &SandboxConfig,
) -> Result<Option<tempfile::TempDir>> {
    let runner = &config.runner;
    let root_lock = project_root.join("Cargo.lock");
    if component_dir.join("Cargo.lock").is_file() || !root_lock.is_file() {
        return Ok(None);
    }
    let staged = tempfile::tempdir().map_err(|source| KvistError::Io {
        operation: "create staged component workspace for offline cargo verification",
        path: component_dir.to_path_buf(),
        source,
    })?;
    copy_component_verification_tree(component_dir, staged.path())?;
    let staged_lock = staged.path().join("Cargo.lock");
    fs::copy(&root_lock, &staged_lock).map_err(|source| KvistError::Io {
        operation: "copy workspace Cargo.lock into staged component verification directory",
        path: staged_lock,
        source,
    })?;
    let administrative = tempfile::tempdir().map_err(|source| KvistError::Io {
        operation: "create private Cargo home for lockfile normalization",
        path: component_dir.to_path_buf(),
        source,
    })?;
    for child in ["registry", "git"] {
        if let Some(origin) = native_cargo::data(config, cargo_home, child)? {
            symlink(&origin, administrative.path().join(child)).map_err(|source| {
                KvistError::Io {
                    operation: "link approved native data into private metadata home",
                    path: origin,
                    source,
                }
            })?;
        }
    }
    let bin = cargo_path
        .parent()
        .ok_or_else(|| KvistError::SandboxUnavailable {
            runner: runner.into(),
            reason: format!("Cargo executable `{}` has no parent", cargo_path.display()),
        })?;
    let arguments = vec![
        "--ignore-environment".into(),
        format!("HOME={}", administrative.path().display()),
        format!("CARGO_HOME={}", administrative.path().display()),
        "CARGO_NET_OFFLINE=true".into(),
        format!("PATH={}", bin.display()),
        format!("RUSTC={}", bin.join("rustc").display()),
        "RUSTC_WRAPPER=".into(),
        "RUSTC_WORKSPACE_WRAPPER=".into(),
        cargo_path.to_string_lossy().into_owned(),
        "metadata".into(),
        "--offline".into(),
        "--no-deps".into(),
        "--format-version=1".into(),
    ];
    let limits = roetter::VendorLimits::load(project_root)?;
    let policy = sav::SupervisionPolicy {
        idle_timeout: Duration::from_secs(30),
        attempt_timeout: Some(Duration::from_secs(30)),
        detect_loops: false,
        max_retries: 0,
        max_output_bytes: limits.max_output_bytes,
    };
    sav::run_supervised_observed(
        &policy,
        &sav::CommandSpec::new("/usr/bin/env", arguments).in_directory(staged.path()),
        &sav::CancellationToken::new(),
        &mut |_, _| Ok(()),
    ).map_err(|error| KvistError::SandboxUnavailable {
        runner: runner.into(),
        reason: format!(
            "cannot prepare component Cargo.lock offline for `{}` within 30 seconds: {error}; no host build or network fallback",
            component_dir.display()
        ),
    })?;
    Ok(Some(staged))
}

fn copy_component_verification_tree(src: &Path, dst: &Path) -> Result<()> {
    let entries = fs::read_dir(src).map_err(|source| KvistError::Io {
        operation: "read component directory for verification staging",
        path: src.to_path_buf(),
        source,
    })?;
    for entry in entries {
        let entry = entry.map_err(|source| KvistError::Io {
            operation: "read component directory entry for verification staging",
            path: src.to_path_buf(),
            source,
        })?;
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if matches!(
            name_str.as_ref(),
            ".git" | ".kvist" | ".kvist-attempts" | "target"
        ) {
            continue;
        }
        let src_path = entry.path();
        let dst_path = dst.join(&name);
        let metadata = fs::symlink_metadata(&src_path).map_err(|source| KvistError::Io {
            operation: "inspect component entry for verification staging",
            path: src_path.clone(),
            source,
        })?;
        if metadata.file_type().is_symlink() {
            continue;
        }
        if metadata.is_dir() {
            fs::create_dir_all(&dst_path).map_err(|source| KvistError::Io {
                operation: "create staged verification subdirectory",
                path: dst_path.clone(),
                source,
            })?;
            copy_component_verification_tree(&src_path, &dst_path)?;
        } else if metadata.is_file() {
            fs::copy(&src_path, &dst_path).map_err(|source| KvistError::Io {
                operation: "copy component file into staged verification directory",
                path: dst_path,
                source,
            })?;
        }
    }
    Ok(())
}

/// Spawns the verified runner launch with one protocol argument, optionally
/// writes a request to its standard input, and captures its output under a hard
/// deadline and combined-output cap using the bounded capture and process-group
/// termination machinery. It never calls the unbounded `Command::output()`.
/// Clears the registered process group when the supervision scope ends.
struct ProcessGroupGuard {
    /// Registered process group ID.
    pgid: i32,
}

impl Drop for ProcessGroupGuard {
    fn drop(&mut self) {
        // Clear only when this guard's registration is still the active one,
        // so a newer nested registration is never clobbered by an older scope.
        let _ = sav::clear_active_process_group_if(self.pgid);
    }
}

fn run_launched_bounded(
    launch: &VerifiedRunnerLaunch,
    config: &SandboxConfig,
    argument: &str,
    stdin_bytes: Option<&[u8]>,
    timeout: Option<Duration>,
    output_limit: Option<usize>,
    live_stdout: Option<LiveStdoutSink>,
) -> Result<ExecutionResult> {
    run_launched_bounded_controlled(
        launch,
        config,
        argument,
        stdin_bytes,
        timeout,
        output_limit,
        live_stdout,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
fn run_launched_bounded_controlled(
    launch: &VerifiedRunnerLaunch,
    config: &SandboxConfig,
    argument: &str,
    stdin_bytes: Option<&[u8]>,
    timeout: Option<Duration>,
    output_limit: Option<usize>,
    mut live_stdout: Option<LiveStdoutSink>,
    cancellation: Option<&sav::CancellationToken>,
) -> Result<ExecutionResult> {
    let mut attempts = 0;
    let child = loop {
        if cancellation.is_some_and(sav::CancellationToken::is_cancelled) {
            return Err(KvistError::Sav(sav::Error::Cancelled));
        }
        let res = launch
            .command(config)
            .arg(argument)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn();
        match res {
            Err(ref e) if e.raw_os_error() == Some(26) && attempts < 5 => {
                attempts += 1;
                tracing::warn!(
                    runner = %config.runner,
                    attempt = attempts,
                    "transient Text file busy (os error 26) spawning runner copy; retrying in 10ms"
                );
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            other => break other,
        }
    };
    let mut child =
        child.map_err(|source| sandbox_error(config, "start sandbox runner", source))?;
    // The runner runs in its own process group (PGID == runner PID). Register
    // it so SIGINT/SIGTERM reaches the runner and its descendants.
    let pgid = i32::try_from(child.id()).map_err(|_| KvistError::SandboxUnavailable {
        runner: config.runner.clone(),
        reason: "sandbox runner process ID exceeds the supported range".to_owned(),
    })?;
    sav::set_active_process_group(pgid);
    let _group_guard = ProcessGroupGuard { pgid };
    let stdin = child
        .stdin
        .take()
        .ok_or_else(|| KvistError::SandboxUnavailable {
            runner: config.runner.clone(),
            reason: "sandbox runner did not provide standard input".to_owned(),
        })?;
    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| KvistError::SandboxUnavailable {
            runner: config.runner.clone(),
            reason: "sandbox runner did not provide standard output".to_owned(),
        })?;
    let mut stderr = child
        .stderr
        .take()
        .ok_or_else(|| KvistError::SandboxUnavailable {
            runner: config.runner.clone(),
            reason: "sandbox runner did not provide standard error".to_owned(),
        })?;
    set_nonblocking(&stdin, config, "configure sandbox runner standard input")?;
    set_nonblocking(&stdout, config, "configure sandbox runner standard output")?;
    set_nonblocking(&stderr, config, "configure sandbox runner standard error")?;

    let started = Instant::now();
    let stdin_bytes = stdin_bytes.unwrap_or_default();
    let mut stdin_offset = 0;
    let mut stdin = Some(stdin);
    let mut stdout_open = true;
    let mut stderr_open = true;
    let mut status = None;
    let mut captured_stdout = Vec::new();
    let mut captured_stderr = Vec::new();
    let mut captured_total = 0_usize;

    loop {
        if let Some(stream) = stdin.as_mut() {
            if stdin_offset < stdin_bytes.len() {
                match stream.write(&stdin_bytes[stdin_offset..]) {
                    Ok(0) => stdin = None,
                    Ok(count) => stdin_offset += count,
                    Err(source) if source.kind() == io::ErrorKind::WouldBlock => {}
                    Err(source) if source.kind() == io::ErrorKind::BrokenPipe => stdin = None,
                    Err(source) => {
                        return Err(sandbox_error(config, "write sandbox request", source));
                    }
                }
            } else {
                stdin = None;
            }
        }

        let mut output_limit_exceeded = false;
        if stdout_open {
            let before = captured_stdout.len();
            output_limit_exceeded |= drain_stream_bounded(
                &mut stdout,
                &mut captured_stdout,
                &mut stdout_open,
                &mut captured_total,
                output_limit,
                config,
                "read sandbox runner stdout",
            )?;
            if let Some(sink) = live_stdout.as_mut()
                && captured_stdout.len() > before
            {
                sink(LiveStream::Stdout, &captured_stdout[before..]);
            }
        }
        if stderr_open {
            let before = captured_stderr.len();
            output_limit_exceeded |= drain_stream_bounded(
                &mut stderr,
                &mut captured_stderr,
                &mut stderr_open,
                &mut captured_total,
                output_limit,
                config,
                "read sandbox runner stderr",
            )?;
            if let Some(sink) = live_stdout.as_mut()
                && captured_stderr.len() > before
            {
                sink(LiveStream::Stderr, &captured_stderr[before..]);
            }
        }

        if status.is_none() {
            status = child
                .try_wait()
                .map_err(|source| sandbox_error(config, "wait for sandbox runner", source))?;
        }

        if sav::take_interrupted() || cancellation.is_some_and(sav::CancellationToken::is_cancelled)
        {
            tracing::info!(runner = %config.runner, "sandbox execution cancellation requested");
            match killpg(Pid::from_raw(pgid), Signal::SIGTERM) {
                Ok(()) | Err(Errno::ESRCH) => {}
                Err(error) => {
                    return Err(sandbox_error(config, "cancel sandbox process group", error));
                }
            }
            for _ in 0..20 {
                let exited = child
                    .try_wait()
                    .map_err(|source| {
                        sandbox_error(config, "wait for interrupted sandbox runner", source)
                    })?
                    .is_some();
                if exited {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            terminate_process_group(&child, config, "interrupted")?;
            let status = match status {
                Some(status) => status,
                None => child.wait().map_err(|source| {
                    sandbox_error(config, "wait for interrupted sandbox runner", source)
                })?,
            };
            return Ok(ExecutionResult {
                output: std::process::Output {
                    status,
                    stdout: captured_stdout,
                    stderr: captured_stderr,
                },
                timed_out: false,
                output_limit_exceeded: false,
                cancelled: true,
            });
        }

        let timed_out = timeout.is_some_and(|limit| started.elapsed() >= limit);
        if output_limit_exceeded || timed_out {
            terminate_process_group(
                &child,
                config,
                if output_limit_exceeded {
                    "output-limited"
                } else {
                    "timed-out"
                },
            )?;
            let status = match status {
                Some(status) => status,
                None => child.wait().map_err(|source| {
                    sandbox_error(config, "wait for terminated sandbox runner", source)
                })?,
            };
            if timed_out {
                tracing::warn!(timeout = ?timeout, "sandbox execution timed out");
            }
            if output_limit_exceeded {
                tracing::warn!(limit = ?output_limit, "sandbox execution exceeded output limit");
            }
            // A direct runner can exit while an escaped descendant keeps either
            // pipe open. Do not wait for that holder after terminating its group.
            return Ok(ExecutionResult {
                output: std::process::Output {
                    status,
                    stdout: captured_stdout,
                    stderr: captured_stderr,
                },
                timed_out,
                output_limit_exceeded,
                cancelled: false,
            });
        }

        if let Some(status) = status
            && !stdout_open
            && !stderr_open
        {
            tracing::debug!(status = ?status, "sandbox runner exited normally");
            return Ok(ExecutionResult {
                output: std::process::Output {
                    status,
                    stdout: captured_stdout,
                    stderr: captured_stderr,
                },
                timed_out: false,
                output_limit_exceeded: false,
                cancelled: false,
            });
        }

        std::thread::sleep(SUPERVISION_POLL_INTERVAL);
    }
}

fn terminate_process_group(
    child: &std::process::Child,
    config: &SandboxConfig,
    reason: &'static str,
) -> Result<()> {
    let pid = i32::try_from(child.id()).map_err(|_| KvistError::SandboxUnavailable {
        runner: config.runner.clone(),
        reason: "sandbox runner process ID exceeds the supported range".to_owned(),
    })?;
    match killpg(Pid::from_raw(pid), Signal::SIGKILL) {
        Ok(()) | Err(Errno::ESRCH) => {}
        Err(source) => {
            return Err(KvistError::SandboxUnavailable {
                runner: config.runner.clone(),
                reason: format!("cannot terminate {reason} sandbox runner process group: {source}"),
            });
        }
    }
    Ok(())
}

fn validate_request_inputs(
    config: &SandboxConfig,
    program: &str,
    arguments: &[String],
    environment: &BTreeMap<String, String>,
) -> Result<()> {
    let argc = arguments
        .len()
        .checked_add(1)
        .ok_or_else(|| invalid_request_input(config, "argv entry count overflows"))?;
    if argc > MAX_ARGV_ENTRIES {
        return Err(invalid_request_input(
            config,
            &format!(
                "argv has {argc} entries, exceeding the {MAX_ARGV_ENTRIES}-entry runner limit"
            ),
        ));
    }
    validate_request_value(config, program, "argv entry 0")?;
    for (index, argument) in arguments.iter().enumerate() {
        validate_request_value(config, argument, &format!("argv entry {}", index + 1))?;
    }

    if environment.len() > MAX_SANDBOX_ENVIRONMENT_ENTRIES {
        return Err(invalid_request_input(
            config,
            &format!(
                "environment has {} entries, exceeding the {MAX_SANDBOX_ENVIRONMENT_ENTRIES}-entry runner limit",
                environment.len()
            ),
        ));
    }
    for (name, value) in environment {
        if name.len() > MAX_SANDBOX_ENVIRONMENT_NAME_BYTES {
            return Err(invalid_request_input(
                config,
                &format!(
                    "environment name exceeds the {MAX_SANDBOX_ENVIRONMENT_NAME_BYTES}-byte runner limit"
                ),
            ));
        }
        if !is_portable_environment_name(name) {
            return Err(invalid_request_input(
                config,
                "environment names must be portable identifiers",
            ));
        }
        validate_request_value(config, value, "environment value")?;
    }
    Ok(())
}

fn validate_request_value(config: &SandboxConfig, value: &str, label: &str) -> Result<()> {
    if value.len() > MAX_REQUEST_VALUE_BYTES {
        return Err(invalid_request_input(
            config,
            &format!("{label} exceeds the {MAX_REQUEST_VALUE_BYTES}-byte runner limit"),
        ));
    }
    if value.contains('\0') {
        return Err(invalid_request_input(
            config,
            &format!("{label} contains an interior NUL byte"),
        ));
    }
    Ok(())
}

fn is_portable_environment_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    matches!(bytes.next(), Some(byte) if byte == b'_' || byte.is_ascii_alphabetic())
        && bytes.all(|byte| byte == b'_' || byte.is_ascii_alphanumeric())
}

fn invalid_request_input(config: &SandboxConfig, reason: &str) -> KvistError {
    KvistError::SandboxUnavailable {
        runner: config.runner.clone(),
        reason: format!("invalid sandbox request before runner execution: {reason}"),
    }
}

fn set_nonblocking<T: AsFd>(
    stream: &T,
    config: &SandboxConfig,
    operation: &'static str,
) -> Result<()> {
    let flags = fcntl(stream, FcntlArg::F_GETFL)
        .map_err(|source| sandbox_error(config, operation, source))?;
    let flags = OFlag::from_bits_truncate(flags);
    fcntl(stream, FcntlArg::F_SETFL(flags | OFlag::O_NONBLOCK))
        .map_err(|source| sandbox_error(config, operation, source))?;
    Ok(())
}

fn drain_stream_bounded<R: Read>(
    stream: &mut R,
    captured: &mut Vec<u8>,
    open: &mut bool,
    captured_total: &mut usize,
    output_limit: Option<usize>,
    config: &SandboxConfig,
    operation: &'static str,
) -> Result<bool> {
    let mut buffer = [0_u8; 8_192];
    let mut drained = 0;
    while drained < STREAM_DRAIN_BUDGET {
        let read_len = buffer.len().min(STREAM_DRAIN_BUDGET - drained);
        match stream.read(&mut buffer[..read_len]) {
            Ok(0) => {
                *open = false;
                return Ok(false);
            }
            Ok(count) => {
                drained += count;
                let remaining =
                    output_limit.map_or(usize::MAX, |limit| limit.saturating_sub(*captured_total));
                let accepted = count.min(remaining);
                captured.extend_from_slice(&buffer[..accepted]);
                *captured_total += accepted;
                if accepted < count {
                    return Ok(true);
                }
            }
            Err(source) if source.kind() == io::ErrorKind::WouldBlock => return Ok(false),
            Err(source) => return Err(sandbox_error(config, operation, source)),
        }
    }
    Ok(false)
}

fn validate_runner(
    config: &SandboxConfig,
    project_root: &Path,
    vcs_selection: VcsSelection,
) -> Result<(PathBuf, [PathBuf; 2])> {
    let runner = Path::new(&config.runner);
    if !runner.is_absolute() {
        return Err(KvistError::SandboxUnavailable {
            runner: config.runner.clone(),
            reason: "the runner path must be absolute".to_owned(),
        });
    }
    let metadata = match fs::symlink_metadata(runner) {
        Ok(metadata) => metadata,
        Err(source) if source.kind() == io::ErrorKind::NotFound => {
            return Err(KvistError::SandboxUnavailable {
                runner: config.runner.clone(),
                reason: format!(
                    "the configured sandbox runner `{}` is not installed at that path; \
                     install the `galla` runner there (build it with \
                     `cargo build --release -p galla`, then copy the `galla` \
                     executable to that path) before running a sandboxed task",
                    config.runner
                ),
            });
        }
        Err(source) => {
            return Err(sandbox_error(
                config,
                "inspect trusted sandbox runner",
                source,
            ));
        }
    };
    // The runner can be a regular non-symlink file or a directory containing
    // handler scripts. Symlinks are rejected for security reasons.
    if metadata.file_type().is_symlink() {
        return Err(KvistError::SandboxUnavailable {
            runner: config.runner.clone(),
            reason: "the runner must be a regular non-symlink file or directory".to_owned(),
        });
    }
    if !metadata.file_type().is_file() && !metadata.file_type().is_dir() {
        return Err(KvistError::SandboxUnavailable {
            runner: config.runner.clone(),
            reason: "the runner must be a regular file or directory".to_owned(),
        });
    }
    let canonical_project = project_root
        .canonicalize()
        .map_err(|source| sandbox_error(config, "canonicalize project root", source))?;
    let inspection = vcs::inspect(project_root, vcs_selection, Vec::new());
    let worktree_root =
        inspection
            .repository_root
            .ok_or_else(|| KvistError::SandboxUnavailable {
                runner: config.runner.clone(),
                reason: format!(
                    "cannot resolve the selected VCS worktree root: {}",
                    inspection.diagnostic.unwrap_or(inspection.summary)
                ),
            })?;
    let canonical_worktree = worktree_root.canonicalize().map_err(|source| {
        sandbox_error(config, "canonicalize selected VCS worktree root", source)
    })?;
    let canonical_runner = runner
        .canonicalize()
        .map_err(|source| sandbox_error(config, "canonicalize trusted sandbox runner", source))?;
    if canonical_runner.starts_with(&canonical_project) {
        return Err(KvistError::SandboxUnavailable {
            runner: config.runner.clone(),
            reason: "the runner must be installed outside the project root".to_owned(),
        });
    }
    if canonical_runner.starts_with(&canonical_worktree) {
        return Err(KvistError::SandboxUnavailable {
            runner: config.runner.clone(),
            reason: "the runner must be installed outside the selected VCS worktree".to_owned(),
        });
    }
    Ok((canonical_runner, [canonical_project, canonical_worktree]))
}

/// Builds the environment visible to the sandbox runner and declared for the
/// sandboxed child. Test execution can further restrict it with `additional`.
pub fn allowed_environment(
    config: &SandboxConfig,
    additional: Option<&[String]>,
) -> BTreeMap<String, String> {
    config
        .environment_allowlist
        .iter()
        .filter_map(|name| {
            if let Some(allowed) = additional.as_ref()
                && !allowed.contains(name)
            {
                return None;
            }
            std::env::var(name).ok().map(|value| (name.clone(), value))
        })
        .collect()
}

fn checked_runner_launch(
    config: &SandboxConfig,
    project_root: &Path,
    vcs_selection: VcsSelection,
    expected_runner: &RunnerIdentity,
) -> Result<VerifiedRunnerLaunch> {
    let (current, checkout_roots) = identify_runner(config, project_root, vcs_selection)?;
    if &current != expected_runner {
        return Err(KvistError::SandboxUnavailable {
            runner: config.runner.clone(),
            reason: "trusted sandbox runner identity or content changed after approval".to_owned(),
        });
    }
    let scratch = runner_scratch_root(
        config,
        &checkout_roots,
        std::env::var_os("KVIST_TEMPORARY_DIR").as_deref(),
        std::env::var_os("TMPDIR").as_deref(),
    )?;
    VerifiedRunnerLaunch::create(expected_runner, &scratch)
}

fn runner_scratch_root(
    config: &SandboxConfig,
    checkout_roots: &[PathBuf],
    explicit: Option<&std::ffi::OsStr>,
    tmpdir: Option<&std::ffi::OsStr>,
) -> Result<PathBuf> {
    let checked = |candidate: &Path| {
        if !candidate.is_absolute() {
            return Err(io::Error::other("temporary base must be absolute"));
        }
        let canonical = candidate.canonicalize()?;
        if !canonical.is_dir()
            || checkout_roots
                .iter()
                .any(|root| canonical.starts_with(root))
        {
            return Err(io::Error::other(
                "temporary base must be a directory outside the project and VCS worktree",
            ));
        }
        Ok(canonical)
    };
    if let Some(explicit) = explicit {
        return checked(Path::new(explicit)).map_err(|error| KvistError::SandboxUnavailable {
            runner: config.runner.clone(),
            reason: format!("invalid KVIST_TEMPORARY_DIR: {error}"),
        });
    }
    if let Some(tmpdir) = tmpdir
        && let Ok(root) = checked(Path::new(tmpdir))
    {
        return Ok(root);
    }
    checked(Path::new("/tmp")).map_err(|error| KvistError::SandboxUnavailable {
        runner: config.runner.clone(),
        reason: format!(
            "no safe runner temporary base: {error}; set KVIST_TEMPORARY_DIR to an existing absolute directory on an executable filesystem outside the checkout"
        ),
    })
}

/// A security-hardened runner launch handle.
///
/// It uses direct binary execution with no shell, environment pollution, and
/// no path traversal. The runner binary is copied to a secure, user-owned
/// state directory before execution.
///
/// Invariant: the runner binary is copied to a secure, user-owned state
/// directory with restricted permissions (`0o500` file, `0o700` directory) before
/// execution.
struct VerifiedRunnerLaunch {
    _file: File,
    _copy_path: PathBuf,
    launch_path: PathBuf,
    _temp_dir: tempfile::TempDir,
}

impl VerifiedRunnerLaunch {
    fn create(expected_runner: &RunnerIdentity, scratch: &Path) -> Result<Self> {
        use std::os::unix::fs::PermissionsExt;

        let canonical_path = Path::new(&expected_runner.canonical_path);
        let is_directory_runner = canonical_path.is_dir();

        // Collect the bytes from the runner (file or directory).
        let bytes = if is_directory_runner {
            // Directory runner: collect handler scripts in sorted order.
            let mut bytes = Vec::new();
            let entries =
                fs::read_dir(canonical_path).map_err(|source| KvistError::SandboxUnavailable {
                    runner: expected_runner.canonical_path.clone(),
                    reason: format!("read trusted sandbox runner directory: {source}"),
                })?;
            let mut sorted_entries: Vec<_> = entries
                .filter_map(|entry| {
                    entry.ok().and_then(|e| {
                        let path = e.path();
                        if path.is_file() { Some(path) } else { None }
                    })
                })
                .collect();
            sorted_entries.sort_by(|a, b| a.file_name().cmp(&b.file_name()));
            for path in sorted_entries {
                if let Ok(contents) = fs::read(&path) {
                    bytes.extend_from_slice(&contents);
                }
            }
            bytes
        } else {
            fs::read(canonical_path).map_err(|source| KvistError::SandboxUnavailable {
                runner: expected_runner.canonical_path.clone(),
                reason: format!("read verified sandbox runner: {source}"),
            })?
        };

        let digest = format!("sha256:{}", hex::encode(Sha256::digest(&bytes)));
        if digest != expected_runner.digest {
            return Err(KvistError::SandboxUnavailable {
                runner: expected_runner.canonical_path.clone(),
                reason: "trusted sandbox runner content changed before launch".to_owned(),
            });
        }

        let temp_dir = tempfile::Builder::new()
            .prefix("kvist-runner-")
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in(scratch)
            .map_err(|source| KvistError::SandboxUnavailable {
                runner: expected_runner.canonical_path.clone(),
                reason: format!(
                    "create private runner directory: {source}; check KVIST_TEMPORARY_DIR"
                ),
            })?;

        let (file, copy_path, launch_path) =
            create_descriptor_bound_copy(canonical_path, &temp_dir, &bytes, is_directory_runner)?;
        Ok(Self {
            _file: file,
            _copy_path: copy_path,
            launch_path,
            _temp_dir: temp_dir,
        })
    }

    fn command(&self, config: &SandboxConfig) -> Command {
        use std::os::unix::process::CommandExt;

        let mut command = Command::new(&self.launch_path);
        command.env_clear().process_group(0);
        for (name, value) in allowed_environment(config, None) {
            command.env(name, value);
        }
        command
    }
}

fn create_descriptor_bound_copy(
    runner_path: &Path,
    temp_dir: &tempfile::TempDir,
    bytes: &[u8],
    is_directory_runner: bool,
) -> Result<(File, PathBuf, PathBuf)> {
    use std::fs::OpenOptions;
    use std::os::unix::fs::OpenOptionsExt;
    use std::os::unix::fs::PermissionsExt;

    let temp_dir_path = temp_dir.path();
    if is_directory_runner {
        secure_copy_directory_or_file(runner_path, temp_dir_path, is_directory_runner)?;
    }

    let mut nonce = [0_u8; 16];
    getrandom::fill(&mut nonce).map_err(|_error| KvistError::SandboxUnavailable {
        runner: runner_path.to_string_lossy().into_owned(),
        reason: "generate descriptor-bound runner copy name: random number generation failed"
            .to_owned(),
    })?;
    let copy_path = temp_dir_path.join(format!(
        "runner-{}",
        nonce
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    ));
    let mut options = OpenOptions::new();
    options.write(true).read(true).create_new(true).mode(0o700);
    let mut writable_file = options.open(&copy_path).map_err(|source| {
        KvistError::SandboxUnavailable {
            runner: runner_path.to_string_lossy().into_owned(),
            reason: format!(
                "create descriptor-bound runner copy: permission denied or file exists: {source}"
            ),
        }
    })?;
    if let Err(source) = writable_file
        .write_all(bytes)
        .and_then(|()| writable_file.sync_all())
    {
        drop(writable_file);
        let _ = fs::remove_file(&copy_path);
        return Err(KvistError::SandboxUnavailable {
            runner: runner_path.to_string_lossy().into_owned(),
            reason: format!("write descriptor-bound runner copy: write error: {source}"),
        });
    }
    drop(writable_file);
    fs::set_permissions(&copy_path, fs::Permissions::from_mode(0o500)).map_err(|source| {
        KvistError::SandboxUnavailable {
            runner: runner_path.to_string_lossy().into_owned(),
            reason: format!("protect descriptor-bound runner copy: permission denied: {source}"),
        }
    })?;
    let file = File::open(&copy_path).map_err(|source| KvistError::SandboxUnavailable {
        runner: runner_path.to_string_lossy().into_owned(),
        reason: format!("reopen descriptor-bound runner copy: permission denied: {source}"),
    })?;
    nix::fcntl::fcntl(
        &file,
        nix::fcntl::FcntlArg::F_SETFD(nix::fcntl::FdFlag::empty()),
    )
    .map_err(|source| KvistError::SandboxUnavailable {
        runner: runner_path.to_string_lossy().into_owned(),
        reason: format!("retain descriptor-bound runner across execve: syscall failed: {source}"),
    })?;
    let launch_path = copy_path.clone();
    Ok((file, copy_path, launch_path))
}

fn secure_copy_directory_or_file(
    runner_path: &Path,
    temp_dir_path: &Path,
    is_directory_runner: bool,
) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;

    // Copy the runner to the temporary directory.
    if is_directory_runner {
        // Directory runner: copy all handler scripts.
        let entries =
            fs::read_dir(runner_path).map_err(|source| KvistError::SandboxUnavailable {
                runner: runner_path.to_string_lossy().into_owned(),
                reason: format!("copy trusted sandbox runner directory: {source}"),
            })?;
        for entry in entries {
            let entry = entry.map_err(|source| KvistError::SandboxUnavailable {
                runner: runner_path.to_string_lossy().into_owned(),
                reason: format!("copy trusted sandbox runner directory: {source}"),
            })?;
            let src_path = entry.path();
            if src_path.is_file() {
                let file_name =
                    src_path
                        .file_name()
                        .ok_or_else(|| KvistError::SandboxUnavailable {
                            runner: runner_path.to_string_lossy().into_owned(),
                            reason: "trusted sandbox runner directory entry has no file name"
                                .to_owned(),
                        })?;
                let dest_path = temp_dir_path.join(file_name);
                fs::copy(&src_path, &dest_path).map_err(|source| {
                    KvistError::SandboxUnavailable {
                        runner: runner_path.to_string_lossy().into_owned(),
                        reason: format!("copy trusted sandbox runner file: {source}"),
                    }
                })?;
            }
        }
    } else {
        // File runner: copy the runner file.
        let dest_path = temp_dir_path.join(format!("runner-{}", sha256_hash(runner_path)));
        fs::copy(runner_path, &dest_path).map_err(|source| KvistError::SandboxUnavailable {
            runner: runner_path.to_string_lossy().into_owned(),
            reason: format!("copy trusted sandbox runner: {source}"),
        })?;
    }

    // Set restrictive permissions on the copy directory.
    let permissions = fs::Permissions::from_mode(0o700);
    fs::set_permissions(temp_dir_path, permissions).map_err(|source| {
        KvistError::SandboxUnavailable {
            runner: runner_path.to_string_lossy().into_owned(),
            reason: format!("set restrictive permissions on runner copy directory: {source}"),
        }
    })?;

    Ok(())
}

/// Returns the SHA-256 hash of the given path as a hexadecimal string.
fn sha256_hash(path: &Path) -> String {
    let mut hasher = Sha256::new();
    if let Ok(contents) = fs::read(path) {
        hasher.update(&contents);
    } else {
        hasher.update(path.to_string_lossy().as_bytes());
    }
    hex::encode(hasher.finalize())
}

/// Returns a sandbox error with the given context.
fn sandbox_path_error(
    config: &SandboxConfig,
    context: &str,
    path: &Path,
    source: impl std::error::Error,
) -> KvistError {
    sandbox_error(
        config,
        &format!("sandbox error in {context} `{}`", path.display()),
        source,
    )
}

/// Returns a sandbox error with the given context.
fn sandbox_error(
    config: &SandboxConfig,
    context: &str,
    source: impl std::error::Error,
) -> KvistError {
    KvistError::SandboxUnavailable {
        runner: config.runner.clone(),
        reason: format!("sandbox error in {context}: {source}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        os::unix::fs::PermissionsExt,
        time::{Duration, Instant},
    };
    use tempfile::TempDir;

    fn sample_backend() -> BackendIdentity {
        BackendIdentity {
            kind: "bubblewrap".to_owned(),
            path: "/usr/bin/bwrap".to_owned(),
            digest: format!("sha256:{}", "a".repeat(64)),
        }
    }

    #[test]
    fn durable_verification_record_round_trips_and_rejects_changed_inputs() {
        let root = TempDir::new().unwrap();
        let project = root.path().join("project");
        let component = project.join("maerg");
        fs::create_dir_all(component.join("src")).unwrap();
        fs::write(component.join("src/lib.rs"), "pub fn f() {}\n").unwrap();
        let inputs = BaselineInputs {
            paths: vec![(
                component.join("src/lib.rs"),
                rust_environment::fingerprint(
                    &fs::symlink_metadata(component.join("src/lib.rs")).unwrap(),
                ),
            )],
            lock: "sha256:lock".into(),
            policy: "sha256:policy".into(),
            directory: "/rust/project/maerg".into(),
            toolchain: PathBuf::from("/rust/toolchain"),
        };
        let record = DurableVerificationRecord::from_inputs(
            &component,
            &inputs,
            "cargo test --offline --locked",
            "2026-12-22T00:00:00Z".into(),
        )
        .unwrap();
        assert!(record.matches(&component, &inputs));
        write_durable_verification(&project, &component, &record).unwrap();
        let loaded =
            read_durable_verification(&project, &component, "cargo test --offline --locked")
                .expect("durable record loads");
        assert_eq!(loaded, record);
        assert!(loaded.matches(&component, &inputs));
        // A changed tracked input invalidates the record.
        fs::write(component.join("src/lib.rs"), "pub fn g() {}\n").unwrap();
        let changed = BaselineInputs {
            paths: vec![(
                component.join("src/lib.rs"),
                rust_environment::fingerprint(
                    &fs::symlink_metadata(component.join("src/lib.rs")).unwrap(),
                ),
            )],
            ..inputs.clone()
        };
        assert!(!loaded.matches(&component, &changed));
        // A different command is a different record.
        assert!(
            read_durable_verification(&project, &component, "cargo build --offline --locked")
                .is_none()
        );
    }

    #[test]
    fn fresh_baseline_cache_consults_the_durable_record() {
        // Regression: `RustBaselineCache.durable` used to be an
        // `Option` initialized to `None`, and `lookup` was gated behind
        // `is_some_and`, so a fresh cache never read the on-disk record
        // and the first stage of every `kvist verify` re-ran. A cache
        // built after the record was stored must find it.
        let root = TempDir::new().unwrap();
        let project = root.path().join("project");
        let component = project.join("maerg");
        fs::create_dir_all(component.join("src")).unwrap();
        fs::write(component.join("src/lib.rs"), "pub fn f() {}\n").unwrap();
        let inputs = BaselineInputs {
            paths: vec![(
                component.join("src/lib.rs"),
                rust_environment::fingerprint(
                    &fs::symlink_metadata(component.join("src/lib.rs")).unwrap(),
                ),
            )],
            lock: "sha256:lock".into(),
            policy: "sha256:policy".into(),
            directory: "/rust/project/maerg".into(),
            toolchain: PathBuf::from("/rust/toolchain"),
        };
        DurableVerificationCache::default().store(
            &project,
            &component,
            &inputs,
            "cargo test --offline --locked",
        );
        let mut fresh = RustBaselineCache::default();
        assert!(
            fresh
                .durable
                .lookup(
                    &project,
                    &component,
                    &inputs,
                    "cargo test --offline --locked",
                )
                .is_some(),
            "a fresh cache must find the stored durable record"
        );
    }

    #[test]
    fn cargo_storage_errors_are_distinct_from_test_output() {
        use std::{os::unix::process::ExitStatusExt, process::Output};

        let failed = |stdout: &str, stderr: &str| ExecutionResult {
            output: Output {
                status: std::process::ExitStatus::from_raw(101 << 8),
                stdout: stdout.as_bytes().to_vec(),
                stderr: stderr.as_bytes().to_vec(),
            },
            timed_out: false,
            output_limit_exceeded: false,
            cancelled: false,
        };
        assert_eq!(
            cargo_storage_exhaustion(&failed(
                "",
                "rustc-LLVM ERROR: IO failure on output stream: Disk quota exceeded"
            )),
            Some("disk quota exceeded (EDQUOT)")
        );
        assert_eq!(
            cargo_storage_exhaustion(&failed(
                "",
                "Caused by:\n  No space left on device (os error 28)"
            )),
            Some("no space left on device (ENOSPC)")
        );
        assert_eq!(
            cargo_storage_exhaustion(&failed(
                "thread 'fixture' panicked: No space left on device",
                "error: test failed"
            )),
            None
        );
    }

    #[test]
    fn public_rustdoc_recognizes_cli_only_workspaces_without_hiding_build_errors() {
        use std::os::unix::process::ExitStatusExt;

        let failed = |stderr: &str, timed_out| ExecutionResult {
            output: std::process::Output {
                status: std::process::ExitStatus::from_raw(101 << 8),
                stdout: Vec::new(),
                stderr: stderr.as_bytes().to_vec(),
            },
            timed_out,
            output_limit_exceeded: false,
            cancelled: false,
        };
        let single = "error: no library targets found in package `first`\n";
        assert!(cargo_doc_has_no_library(&failed(single, false)));
        assert!(cargo_doc_has_no_library(&failed(
            "warning: workspace configuration\nerror: no library targets found in packages: first, second\n",
            false,
        )));
        assert!(!cargo_doc_has_no_library(&failed(single, true)));
        assert!(!cargo_doc_has_no_library(&failed(
            &format!("{single}error: could not document `peer`\n"),
            false,
        )));
    }

    #[test]
    fn rust_test_baseline_distinguishes_cargo_child_signals_from_assertions() {
        use std::os::unix::process::ExitStatusExt;

        let mut result = ExecutionResult {
            output: std::process::Output {
                status: std::process::ExitStatus::from_raw(101 << 8),
                stdout: Vec::new(),
                stderr: format!(
                    concat!(
                        "error: test failed, to rerun pass `--test fixture`\n\nCaused by:\n",
                        "  process didn't exit successfully: `/target/fixture` ",
                        "(signal: {}, SIGSEGV: invalid memory reference)\n"
                    ),
                    nix::libc::SIGSEGV,
                )
                .into_bytes(),
            },
            timed_out: false,
            output_limit_exceeded: false,
            cancelled: false,
        };
        assert!(
            rust_test_baseline_failure(&result)
                .is_some_and(|reason| reason.contains(&format!("signal: {}", nix::libc::SIGSEGV))),
        );
        assert_eq!(compiler_crash_cause(&result), None);
        result.output.stderr = String::from_utf8_lossy(&result.output.stderr)
            .replace(
                "/target/fixture",
                "/rust/runtime/bin/rustc --crate-name fixture",
            )
            .into_bytes();
        assert!(
            compiler_crash_cause(&result).is_some_and(|cause| {
                cause.contains("rustc terminated by SIGSEGV (compiler crash)")
                    && cause.contains("RUST_MIN_STACK")
            }),
            "the SIGSEGV crash cause names the RUST_MIN_STACK remedy"
        );
        result.timed_out = true;
        assert_eq!(compiler_crash_cause(&result), None);
        result.timed_out = false;

        result.output.stderr = b"assertion failed: expected `(signal: 11, SIGSEGV)`\n".to_vec();
        result.output.stdout =
            b"test rejects_signal ... FAILED\ntest result: FAILED. 0 passed; 1 failed; 0 ignored\n"
                .to_vec();
        assert_eq!(rust_test_baseline_failure(&result), None);
    }

    #[test]
    fn toolchain_preflight_verifies_the_language_needed_tools_before_dispatch() {
        // The guaranteed prerequisite: the tools this project's language needs
        // are real executables before any task runs. A Rust project guarantees
        // the Rust set plus the always-needed utilities; nothing runs unless
        // this pass succeeds.
        let root = tempfile::tempdir().unwrap();
        let project = root.path().join("project");
        fs::create_dir(&project).unwrap();
        fs::write(project.join("Cargo.lock"), "").unwrap();
        let verified = toolchain_preflight(&project, "preflight test runner").unwrap();
        for name in [
            "rustup", "cc", "ar", "as", "cargo", "rustc", "git", "head", "tr",
        ] {
            assert!(
                verified
                    .iter()
                    .any(|entry| entry.contains(&format!("{name} at "))),
                "preflight did not verify `{name}`: {verified:?}"
            );
        }
    }

    #[test]
    fn toolchain_preflight_does_not_force_rust_on_a_non_rust_project() {
        // A Go project needs the Go set, not the Rust set: the preflight
        // verifies go and gofmt plus the always-needed utilities, and never
        // checks or forces the Rust tools.
        let root = tempfile::tempdir().unwrap();
        let project = root.path().join("project");
        fs::create_dir(&project).unwrap();
        fs::write(project.join("go.sum"), "").unwrap();
        let verified = toolchain_preflight(&project, "preflight test runner").unwrap();
        for name in ["go", "gofmt", "git", "head", "tr"] {
            assert!(
                verified
                    .iter()
                    .any(|entry| entry.contains(&format!("{name} at "))),
                "preflight did not verify `{name}`: {verified:?}"
            );
        }
        assert!(
            !verified.iter().any(|entry| entry.contains("rustup")),
            "a Go project must not be forced to provide rustup: {verified:?}"
        );
        assert!(
            !verified.iter().any(|entry| entry.contains("cargo")),
            "a Go project must not be forced to provide cargo: {verified:?}"
        );
    }

    #[test]
    fn runtime_bin_is_external_independent_and_removed_with_its_owner() {
        let root = tempfile::tempdir().unwrap();
        let project = root.path().join("project");
        fs::create_dir(&project).unwrap();
        let first = provision_toolchain_bin(&project, "test runner").unwrap();
        let first_path: &Path = first.as_ref();
        assert!(!first_path.starts_with(&project), "{first_path:?}");
        assert!(!project.join(".kvist/toolchain-bin").exists());
        let second = provision_toolchain_bin(&project, "test runner").unwrap();
        let second_path: &Path = second.as_ref();
        assert_ne!(first_path, second_path);
        for directory in [first_path, second_path] {
            for name in ["rustc", "rustdoc"] {
                assert_eq!(
                    fs::read_link(directory.join(name)).unwrap(),
                    PathBuf::from(format!("{CARGO_TOOLCHAIN_DEST}/bin/{name}"))
                );
            }
            for name in ["rustup", "cc", "ar", "as", "git", "head", "tr"] {
                assert_eq!(
                    fs::read_link(directory.join(name)).unwrap(),
                    locate_system_binary(name, "test runner").unwrap()
                );
            }
            assert!(!directory.join("galla").exists());
        }
        let first_path = first_path.to_owned();
        let second_path = second_path.to_owned();
        drop(first);
        assert!(!first_path.exists());
        assert!(second_path.is_dir());
        drop(second);
        assert!(!second_path.exists());
    }

    fn build_request(phase: ExecutionPhase, argv: &[String], grants: Vec<SandboxGrant>) -> Vec<u8> {
        let network = SandboxNetwork {
            mode: "deny",
            allowed_sources: Vec::new(),
        };
        let resources = SandboxResources {
            wall_time_ms: 5000,
            max_output_bytes: 65536,
            max_processes: DEFAULT_MAX_PROCESSES,
            max_files: DEFAULT_MAX_FILES,
            max_file_bytes: Some(DEFAULT_MAX_FILE_BYTES),
            max_stack_bytes: Some(DEFAULT_MAX_STACK_BYTES),
            max_scratch_bytes: DEFAULT_MAX_SCRATCH_BYTES,
            max_cache_bytes: None,
        };
        let toolchain_identity = digest_label(b"kvist-system-toolchain:/usr");
        let backend = sample_backend();
        let request = SandboxRequest {
            protocol: REQUEST_PROTOCOL,
            protocol_version: PROTOCOL_VERSION,
            phase: phase.wire(),
            argv,
            working_directory: "/workspace/component",
            environment: &BTreeMap::new(),
            network,
            resources,
            identities: SandboxIdentities {
                runner: format!("sha256:{}", "b".repeat(64)),
                backend: SandboxBackend {
                    kind: backend.kind.clone(),
                    path: backend.path.clone(),
                    digest: backend.digest.clone(),
                },
                policy: digest_label(b"policy"),
                toolchain: toolchain_identity.clone(),
                command: digest_label(b"command"),
                mount_plan: digest_label(b"mount"),
            },
            grants: &grants,
            toolchain: SandboxToolchain::System {
                identity: toolchain_identity,
                root: "/usr".to_owned(),
            },
            cache: None,
            scratch: None,
        };
        serde_json::to_vec(&request).expect("serialize request")
    }

    #[test]
    fn emits_the_closed_version_one_authoring_shape() {
        let argv = vec!["/usr/bin/true".to_owned()];
        let grants = vec![SandboxGrant {
            source: "/host/component".to_owned(),
            destination: "/workspace/component".to_owned(),
            access: "read-write",
            purpose: "authoring",
            identity: digest_label(b"component"),
        }];
        let encoded = build_request(ExecutionPhase::Authoring, &argv, grants);
        let text = String::from_utf8(encoded).expect("utf8");
        assert!(text.contains("\"protocol\":\"kvist-sandbox-request-v1\""));
        assert!(text.contains("\"protocol_version\":1"));
        assert!(text.contains("\"phase\":\"authoring\""));
        assert!(text.contains("\"argv\":[\"/usr/bin/true\"]"));
        assert!(text.contains("\"network\":{\"mode\":\"deny\",\"allowed_sources\":[]}"));
        // No retired fields.
        assert!(!text.contains("\"program\""));
        assert!(!text.contains("\"arguments\""));
        assert!(!text.contains("\"mounts\""));
        assert!(!text.contains("\"context_files\""));
    }

    #[test]
    fn authoring_preflight_validates_the_complete_request_without_launching() {
        let project = tempfile::tempdir().unwrap();
        let component = project.path().join("component");
        fs::create_dir_all(component.join("src")).unwrap();
        for document in COMPONENT_INTENT_DOCUMENTS {
            fs::write(component.join(document), "intent").unwrap();
        }
        let staged = project.path().join("intent.json");
        fs::write(&staged, "").unwrap();
        let config = SandboxConfig {
            runner: "/runner-not-invoked".into(),
            backend: "/backend-not-invoked".into(),
            environment_allowlist: Vec::new(),
            max_stack_bytes: None,
            acquisition: crate::config::AcquisitionConfig::default(),
        };
        let runner = RunnerIdentity {
            canonical_path: config.runner.clone(),
            digest: digest_label(b"runner"),
        };
        let backend = sample_backend();
        let policy = digest_label(b"policy");
        let check = |destination: &str| {
            preflight_authoring_request(
                &config,
                ExecutionRequest {
                    project_root: project.path(),
                    vcs_selection: VcsSelection::Auto,
                    component_dir: &component,
                    phase: ExecutionPhase::Authoring,
                    program: "/usr/bin/bash",
                    arguments: &[],
                    environment: BTreeMap::new(),
                    read_only_mounts: &[ReadOnlyMount::file(
                        staged.clone(),
                        destination.to_owned(),
                    )],
                    scratch_host_dir: None,
                    backend: &backend,
                    policy_identity: &policy,
                },
                &ExecutionOptions::default(),
                &runner,
                None,
            )
        };
        check("/workspace/context/intent.json").unwrap();
        let Err(KvistError::AuthoringSandboxRequestRejected { source, .. }) =
            check("/usr/bin/bash")
        else {
            panic!("preflight must reject an overlapping system grant");
        };
        assert!(source.to_string().contains("reserved sandbox"));
    }

    #[test]
    fn projected_authoring_mounts_only_private_source_and_canonical_intent() {
        let project = tempfile::tempdir().unwrap();
        let component = project.path().join("component");
        let projected = tempfile::tempdir().unwrap();
        let projected_component = projected.path().join("component");
        fs::create_dir_all(component.join("src")).unwrap();
        fs::create_dir_all(projected_component.join("src")).unwrap();
        for document in COMPONENT_INTENT_DOCUMENTS {
            fs::write(component.join(document), "canonical").unwrap();
            fs::write(projected_component.join(document), "committed").unwrap();
        }
        let config = SandboxConfig {
            runner: "/runner-not-invoked".into(),
            backend: "/backend-not-invoked".into(),
            environment_allowlist: Vec::new(),
            max_stack_bytes: None,
            acquisition: crate::config::AcquisitionConfig::default(),
        };
        let mut grants = Vec::new();
        append_authoring_grants(
            &config,
            &component,
            &projected_component,
            project.path(),
            &mut grants,
        )
        .unwrap();
        for grant in &grants {
            let source = Path::new(&grant.source);
            if grant.access == "read-write" {
                assert_eq!(source, projected_component.join("src"));
            } else {
                assert_eq!(grant.access, "read-only");
                assert!(source.starts_with(&component));
            }
        }
        assert_eq!(
            grants
                .iter()
                .filter(|grant| grant.access == "read-write")
                .count(),
            1
        );
    }

    #[test]
    fn contract_authoring_preflight_and_dispatch_reject_the_same_invalid_request() {
        let project = tempfile::tempdir().unwrap();
        let component = project.path().join("component");
        let projected = tempfile::tempdir().unwrap();
        let projected_component = projected.path().join("component");
        let suite = projected.path().join("tests/component");
        let entry = suite.join("contract.rs");
        fs::create_dir(&component).unwrap();
        fs::create_dir_all(projected_component.join("src")).unwrap();
        fs::create_dir_all(&suite).unwrap();
        fs::write(&entry, "").unwrap();
        fs::write(
            projected_component.join("Cargo.toml"),
            "[[test]]\nname = 'kvist-contract'\npath = '../tests/component/contract.rs'\n",
        )
        .unwrap();
        let staged = project.path().join("intent.json");
        fs::write(&staged, "").unwrap();
        let mounts = [ReadOnlyMount::file(
            staged,
            "/workspace/authoring/intent.json",
        )];
        let config = SandboxConfig {
            runner: "/runner-not-invoked".into(),
            backend: "/backend-not-invoked".into(),
            environment_allowlist: Vec::new(),
            max_stack_bytes: None,
            acquisition: crate::config::AcquisitionConfig::default(),
        };
        let runner = RunnerIdentity {
            canonical_path: config.runner.clone(),
            digest: digest_label(b"runner"),
        };
        let backend = sample_backend();
        let policy = digest_label(b"policy");
        let workspace = AuthoringWorkspace {
            source: TaskSource {
                project_dir: projected.path(),
                component_dir: &projected_component,
            },
            suite: Some(&suite),
        };
        let request = |path: Option<&str>| ExecutionRequest {
            project_root: project.path(),
            vcs_selection: VcsSelection::Auto,
            component_dir: &component,
            phase: ExecutionPhase::Authoring,
            program: "/usr/bin/bash",
            arguments: &[],
            environment: path
                .map(|path| ("PATH".into(), path.into()))
                .into_iter()
                .collect(),
            read_only_mounts: &mounts,
            scratch_host_dir: None,
            backend: &backend,
            policy_identity: &policy,
        };
        let preflight = |path| {
            preflight_authoring_request(
                &config,
                request(path),
                &ExecutionOptions::default(),
                &runner,
                Some(workspace),
            )
        };
        let dispatch = |path| {
            execute_task_effect(
                &config,
                request(path),
                ExecutionOptions::default(),
                &runner,
                &sav::CancellationToken::new(),
                workspace,
            )
        };
        for path in ["/usr/bin:", "relative:/usr/bin"] {
            for error in [
                preflight(Some(path)).unwrap_err(),
                dispatch(Some(path)).err().expect("invalid request"),
            ] {
                assert!(error.is_authoring_pre_dispatch_failure());
                assert!(matches!(
                    error,
                    KvistError::AuthoringSandboxRequestRejected { source, .. }
                        if source.to_string().contains("authoring PATH entry")
                ));
            }
        }
        preflight(None).unwrap();
        let prepared = prepare_execution_request(
            &config,
            &request(None),
            &ExecutionOptions::default(),
            &runner,
            Some(workspace),
        )
        .unwrap();
        let json: serde_json::Value = serde_json::from_slice(&prepared.encoded).unwrap();
        let grants = json["grants"].as_array().unwrap();
        let sources = grants
            .iter()
            .filter_map(|grant| grant["source"].as_str())
            .filter(|path| Path::new(path).starts_with(projected.path()))
            .map(Path::new)
            .collect::<Vec<_>>();
        assert_eq!(sources, vec![suite.as_path()]);
        let error = dispatch(None).err().expect("unavailable backend");
        assert!(matches!(error, KvistError::SandboxUnavailable { .. }));
        assert!(!error.is_authoring_pre_dispatch_failure());

        fs::remove_file(entry).unwrap();
        let error = dispatch(None).err().expect("missing suite entry");
        assert!(error.is_authoring_pre_dispatch_failure());
        assert!(
            error
                .to_string()
                .contains("entry must be a regular non-link file")
        );
    }

    #[test]
    fn serialization_is_deterministic() {
        let argv = vec!["/usr/bin/true".to_owned()];
        let grants = vec![SandboxGrant {
            source: "/host/component".to_owned(),
            destination: "/workspace/component".to_owned(),
            access: "read-only",
            purpose: "verification",
            identity: digest_label(b"component"),
        }];
        let first = build_request(ExecutionPhase::Verification, &argv, grants.clone());
        let second = build_request(ExecutionPhase::Verification, &argv, grants);
        assert_eq!(
            first, second,
            "identical requests must serialize identically"
        );
    }

    #[test]
    fn probe_digest_validation_rejects_noncanonical_values() {
        let config = SandboxConfig {
            runner: "/runner".to_owned(),
            backend: "/usr/bin/true".to_owned(),
            environment_allowlist: Vec::new(),
            max_stack_bytes: None,
            acquisition: crate::config::AcquisitionConfig::default(),
        };
        assert!(
            validate_probe_digest(&config, &format!("sha256:{}", "a".repeat(64)), "runner").is_ok()
        );
        assert!(validate_probe_digest(&config, "sha1:deadbeef", "runner").is_err());
        assert!(
            validate_probe_digest(&config, &format!("sha256:{}", "A".repeat(64)), "runner")
                .is_err()
        );
    }

    #[test]
    fn producer_rejects_runner_invalid_argv_and_environment_before_launch() {
        let config = SandboxConfig {
            runner: "/runner-not-started".to_owned(),
            backend: "/backend-not-started".to_owned(),
            environment_allowlist: Vec::new(),
            max_stack_bytes: None,
            acquisition: crate::config::AcquisitionConfig::default(),
        };
        assert!(
            validate_request_inputs(
                &config,
                "/usr/bin/echo",
                &["p".repeat(MAX_REQUEST_VALUE_BYTES + 1)],
                &BTreeMap::new(),
            )
            .is_err(),
            "an oversized rendered prompt argument must fail before runner execution"
        );
        assert!(
            validate_request_inputs(
                &config,
                "/usr/bin/echo",
                &vec!["arg".to_owned(); MAX_ARGV_ENTRIES],
                &BTreeMap::new(),
            )
            .is_err(),
            "argv including its program must not exceed the runner limit"
        );

        let excessive_environment = (0..=MAX_SANDBOX_ENVIRONMENT_ENTRIES)
            .map(|index| (format!("ENV_{index}"), "value".to_owned()))
            .collect();
        assert!(
            validate_request_inputs(&config, "/usr/bin/echo", &[], &excessive_environment,)
                .is_err(),
            "environment entry count must not exceed the runner limit"
        );
        for (name, value) in [
            ("9INVALID".to_owned(), "value".to_owned()),
            (
                "A".repeat(MAX_SANDBOX_ENVIRONMENT_NAME_BYTES + 1),
                "value".to_owned(),
            ),
            ("VALID".to_owned(), "x".repeat(MAX_REQUEST_VALUE_BYTES + 1)),
        ] {
            let environment = BTreeMap::from([(name, value)]);
            assert!(
                validate_request_inputs(&config, "/usr/bin/echo", &[], &environment).is_err(),
                "runner-invalid environment input must fail before runner execution"
            );
        }
    }

    fn launched_test_runner(script: &str) -> (TempDir, SandboxConfig, VerifiedRunnerLaunch) {
        let directory = tempfile::tempdir().expect("create runner fixture");
        let runner = directory.path().join("runner");
        fs::write(&runner, script).expect("write runner fixture");
        fs::set_permissions(&runner, fs::Permissions::from_mode(0o755))
            .expect("make runner fixture executable");
        let canonical_path = runner
            .canonicalize()
            .expect("canonicalize runner fixture")
            .to_string_lossy()
            .into_owned();
        let identity = RunnerIdentity {
            canonical_path,
            digest: digest_label(&fs::read(&runner).expect("read runner fixture")),
        };
        let config = SandboxConfig {
            runner: runner.to_string_lossy().into_owned(),
            backend: "/usr/bin/true".to_owned(),
            environment_allowlist: Vec::new(),
            max_stack_bytes: None,
            acquisition: crate::config::AcquisitionConfig::default(),
        };
        let launch = VerifiedRunnerLaunch::create(&identity, directory.path())
            .expect("create verified launch");
        (directory, config, launch)
    }

    #[test]
    fn runner_scratch_never_uses_the_checkout() {
        let (outside, config, launch) = launched_test_runner("#!/bin/sh\nexit 0\n");
        let outside = outside.path().canonicalize().unwrap();
        let checkout = outside.join("worktree");
        fs::create_dir(&checkout).unwrap();
        let project = checkout.join("nested");
        fs::create_dir(&project).unwrap();
        let alias = outside.join("alias");
        std::os::unix::fs::symlink(&checkout, &alias).unwrap();
        let roots = [project, checkout];
        let choose = |explicit, tmpdir| runner_scratch_root(&config, &roots, explicit, tmpdir);
        for invalid in [
            std::ffi::OsStr::new("."),
            roots[1].as_os_str(),
            alias.as_os_str(),
        ] {
            assert!(
                choose(Some(invalid), None)
                    .unwrap_err()
                    .to_string()
                    .contains("KVIST_TEMPORARY_DIR")
            );
            assert_eq!(
                choose(None, Some(invalid)).unwrap(),
                Path::new("/tmp").canonicalize().unwrap()
            );
        }
        assert_eq!(choose(Some(outside.as_os_str()), None).unwrap(), outside);
        assert_eq!(choose(None, Some(outside.as_os_str())).unwrap(), outside);
        assert_eq!(
            launch
                ._temp_dir
                .path()
                .metadata()
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
    }

    #[test]
    fn supervision_times_out_when_exited_runner_leaves_pipe_holder() {
        let (_directory, config, launch) = launched_test_runner("#!/bin/sh\n(sleep 5) &\nexit 0\n");
        let started = Instant::now();
        let result = run_launched_bounded(
            &launch,
            &config,
            "--test",
            None,
            Some(Duration::from_millis(75)),
            Some(1024),
            None,
        )
        .expect("supervision must return after deadline");
        assert!(result.timed_out);
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "a descendant retaining an output descriptor must not delay return"
        );
    }

    #[test]
    fn explicit_cancellation_reaches_a_quiet_effect_without_a_process_signal() {
        let (_directory, config, launch) = launched_test_runner("#!/bin/sh\nexec sleep 30\n");
        let cancellation = sav::CancellationToken::new();
        let token = cancellation.clone();
        let worker = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            token.cancel();
        });
        let started = Instant::now();
        let result = run_launched_bounded_controlled(
            &launch,
            &config,
            "--test",
            None,
            Some(Duration::from_secs(3)),
            Some(1024),
            None,
            Some(&cancellation),
        )
        .expect("cancelled runner");
        worker.join().expect("canceller");
        assert!(result.cancelled);
        assert!(!result.timed_out);
        assert!(started.elapsed() < Duration::from_secs(3));
    }

    #[test]
    fn supervision_kills_pipe_holder_when_exited_runner_overflows_output() {
        let (_directory, config, launch) =
            launched_test_runner("#!/bin/sh\n(sleep 5) &\nprintf 'overflow'\nexit 0\n");
        let started = Instant::now();
        let result = run_launched_bounded(
            &launch,
            &config,
            "--test",
            None,
            Some(Duration::from_secs(1)),
            Some(4),
            None,
        )
        .expect("supervision must return after output overflow");
        assert!(result.output_limit_exceeded);
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "output overflow must terminate descendants even after parent exit"
        );
    }

    /// A valid offline Cargo verification request must satisfy the shared runner's
    /// validator, which enforces the closed four-grant Cargo topology (`cargo
    /// test --locked`, denied network, the exact Cargo environment allowlist).
    /// This is a producer-side contract test: it proves the builder emits a
    /// well-formed request without requiring a live runner.
    #[test]
    fn offline_cargo_request_satisfies_the_shared_runner_validator() {
        use galla::protocol::{Access, Purpose, Toolchain};
        use galla::validation;
        use std::os::unix::fs::PermissionsExt;

        let root = tempfile::tempdir().expect("tmp root");
        let project = root.path().join("project");
        fs::create_dir_all(&project).expect("project dir");

        // Immutable toolchain root holding an exact cargo executable beneath it.
        let toolchain = tempfile::tempdir().expect("toolchain");
        let bin = toolchain.path().join("bin");
        fs::create_dir_all(&bin).expect("toolchain bin");
        let cargo = bin.join("cargo");
        fs::write(&cargo, "#!/bin/sh\n").expect("cargo file");
        fs::set_permissions(&cargo, std::fs::Permissions::from_mode(0o755))
            .expect("cargo executable");
        fs::write(bin.join("rustc"), "").expect("rustc file");

        // Vendored, approved Cargo home with its registry and git children.
        let cargo_home = tempfile::tempdir().expect("cargo home");
        fs::create_dir_all(cargo_home.path().join("registry/cache/c")).expect("registry subdir");
        fs::create_dir_all(cargo_home.path().join("git/db")).expect("git subdir");

        // Writable scratch directory and the verification workspace (the project).
        let scratch = tempfile::tempdir().expect("scratch");

        // Read-only vendored registry, its offline resolver configuration, and
        // the provisioned runtime bin directory.
        let vendored_registry = tempfile::tempdir().expect("vendored registry");
        let cargo_config = tempfile::tempdir().expect("cargo config");
        let runtime_bin = tempfile::tempdir().expect("runtime bin");
        let lockfile_digest = digest_label(b"kvist-cargo-lockfile");

        let config = SandboxConfig {
            runner: "/usr/bin/bwrap".to_owned(),
            backend: "/usr/bin/true".to_owned(),
            environment_allowlist: Vec::new(),
            max_stack_bytes: None,
            acquisition: crate::config::AcquisitionConfig::default(),
        };
        let backend = sample_backend();
        let runner_digest = format!("sha256:{}", "c".repeat(64));
        let toolchain_identity = digest_label(b"kvist-cargo-toolchain");

        let encoded = build_offline_cargo_verification_request(
            &config,
            &runner_digest,
            &backend,
            &digest_label(b"policy"),
            &toolchain_identity,
            &lockfile_digest,
            toolchain.path(),
            &cargo,
            cargo_home.path(),
            vendored_registry.path(),
            cargo_config.path(),
            runtime_bin.path(),
            scratch.path(),
            &project,
        )
        .expect("build offline cargo verification request");
        let request = validation::parse_and_validate(&encoded)
            .expect("offline cargo request must satisfy the closed Cargo topology validator");

        // The closed topology is exactly the four base grants plus the three
        // read-only extensions: toolchain, dependency-cache, scratch,
        // verification, registry, cargo-config, and runtime bin.
        assert_eq!(
            request.grants.len(),
            7,
            "closed Cargo topology is seven grants"
        );
        let purposes: Vec<_> = request.grants.iter().map(|grant| grant.purpose).collect();
        assert!(purposes.contains(&Purpose::Registry));
        assert!(purposes.contains(&Purpose::CargoConfig));
        assert!(purposes.contains(&Purpose::Runtime));

        // The vendored registry mount is pinned, read-only, at its fixed
        // destination, and identified by the lock-file digest.
        let registry = request
            .grants
            .iter()
            .find(|grant| grant.purpose == Purpose::Registry)
            .expect("registry grant");
        assert_eq!(registry.destination, crate::vendoring::VENDOR_SANDBOX_MOUNT);
        assert_eq!(registry.access, Access::ReadOnly);
        assert_eq!(registry.identity, lockfile_digest);

        let cargo_config_mount = request
            .grants
            .iter()
            .find(|grant| grant.purpose == Purpose::CargoConfig)
            .expect("cargo-config grant");
        assert_eq!(
            cargo_config_mount.destination,
            crate::vendoring::SANDBOX_CARGO_CONFIG_MOUNT
        );
        assert_eq!(cargo_config_mount.access, Access::ReadOnly);
        assert_eq!(cargo_config_mount.identity, lockfile_digest);

        // The runtime bin is read-only, pinned to its fixed destination, and
        // `PATH` points at it so the build resolves `rustc` and the linker.
        let runtime_mount = request
            .grants
            .iter()
            .find(|grant| grant.purpose == Purpose::Runtime)
            .expect("runtime grant");
        assert_eq!(runtime_mount.destination, CARGO_RUNTIME_BIN_DEST);
        assert_eq!(runtime_mount.access, Access::ReadOnly);
        let path_env = request
            .environment
            .get("PATH")
            .expect("PATH is set for the offline build");
        assert_eq!(path_env, CARGO_RUNTIME_BIN_DEST);

        // The Cargo toolchain `cargo` must equal argv[0] (the sandbox path of the
        // executable), so the runner binds the exact binary it runs.
        let Toolchain::Cargo { cargo, .. } = &request.toolchain else {
            panic!("offline verification uses a Cargo toolchain");
        };
        assert_eq!(*cargo, request.argv[0]);
        assert!(
            request.argv[0].starts_with(&format!("{CARGO_TOOLCHAIN_DEST}/")),
            "cargo must be the sandbox path under the toolchain root"
        );
    }

    #[test]
    fn cargo_toolchain_from_path_accepts_a_complete_toolchain_layout() {
        let root = tempfile::tempdir().expect("toolchain root");
        fs::create_dir_all(root.path().join("rustlib")).expect("rustlib");
        fs::create_dir_all(root.path().join("bin")).expect("bin");
        fs::write(root.path().join("bin").join("cargo"), b"cargo").expect("cargo");

        let cargo = root.path().join("bin").join("cargo");
        let resolved = cargo_toolchain_from_path(&cargo.to_string_lossy(), "/runner")
            .expect("complete toolchain validates");

        // The root is the canonical toolchain directory, and cargo is a real file
        // strictly beneath it, so the single read-only toolchain grant covers it.
        assert_eq!(
            resolved.root,
            root.path().canonicalize().expect("canonical root")
        );
        assert!(resolved.cargo.is_file());
        assert!(resolved.cargo.starts_with(&resolved.root));
    }

    #[test]
    fn cargo_toolchain_from_path_rejects_a_toolchain_missing_rustlib() {
        let root = tempfile::tempdir().expect("toolchain root");
        fs::create_dir_all(root.path().join("bin")).expect("bin");
        fs::write(root.path().join("bin").join("cargo"), b"cargo").expect("cargo");

        let cargo = root.path().join("bin").join("cargo");
        let error = cargo_toolchain_from_path(&cargo.to_string_lossy(), "/runner")
            .expect_err("a toolchain without rustlib is not complete");
        assert!(
            error.to_string().contains("rustlib"),
            "diagnostic should name the missing rustlib marker: {error}"
        );
    }

    #[test]
    fn cargo_toolchain_from_path_rejects_a_path_outside_a_toolchain_root() {
        let error = cargo_toolchain_from_path("cargo", "/runner")
            .expect_err("a bare program name is not inside a toolchain root");
        assert!(
            error.to_string().contains("toolchain root"),
            "diagnostic should name the missing toolchain root: {error}"
        );
    }

    #[test]
    fn run_offline_cargo_verification_fails_closed_without_vendoring() {
        let project = tempfile::tempdir().expect("project root");
        assert!(
            std::process::Command::new("git")
                .args(["init", "--quiet", "--template="])
                .current_dir(project.path())
                .status()
                .expect("initialize test Git worktree")
                .success()
        );
        let runner = Path::new("/usr/bin/true").canonicalize().unwrap();
        let config = SandboxConfig {
            runner: runner.to_str().unwrap().to_owned(),
            backend: runner.to_str().unwrap().to_owned(),
            environment_allowlist: Vec::new(),
            max_stack_bytes: None,
            acquisition: crate::config::AcquisitionConfig::default(),
        };
        let runner = runner_identity(&config, project.path(), VcsSelection::Git).unwrap();
        let probe = SandboxProbe {
            runner_path: runner.canonical_path,
            runner_digest: runner.digest,
            backend: sample_backend(),
        };
        let result = run_offline_cargo_verification(
            &config,
            project.path(),
            VcsSelection::Git,
            &probe,
            "policy",
            project.path(),
            ExecutionOptions {
                timeout: None,
                output_limit: None,
                live_stdout: None,
            },
        )
        .err()
        .expect("verification must fail closed when the project is not vendored");
        assert!(
            matches!(result, KvistError::VendoringUnavailable { .. }),
            "expected a dependency readiness failure: {result}"
        );
    }
}

#[test]
fn authoring_grants_mount_component_benchmarks_read_only_only() {
    let project = tempfile::tempdir().unwrap();
    let component = project.path().join("component");
    fs::create_dir_all(component.join("src")).unwrap();
    for document in COMPONENT_INTENT_DOCUMENTS {
        fs::write(component.join(document), "canonical").unwrap();
    }
    let config = SandboxConfig {
        runner: "/runner-not-invoked".into(),
        backend: "/backend-not-invoked".into(),
        environment_allowlist: Vec::new(),
        max_stack_bytes: None,
        acquisition: crate::config::AcquisitionConfig::default(),
    };
    // No benchmarks area yet: no benchmarks grant.
    let mut grants = Vec::new();
    append_authoring_grants(&config, &component, &component, project.path(), &mut grants).unwrap();
    assert!(
        !grants
            .iter()
            .any(|grant| grant.destination == "/workspace/benchmarks"),
        "absent benchmarks area must not be granted: {grants:?}"
    );
    // A real directory named after the component is granted read-only.
    fs::create_dir_all(project.path().join("benchmarks/component")).unwrap();
    fs::write(
        project.path().join("benchmarks/component/bench.rs"),
        "fn bench() {}",
    )
    .unwrap();
    let mut grants = Vec::new();
    append_authoring_grants(&config, &component, &component, project.path(), &mut grants).unwrap();
    let benchmarks: Vec<_> = grants
        .iter()
        .filter(|grant| grant.destination == "/workspace/benchmarks")
        .collect();
    assert_eq!(
        benchmarks.len(),
        1,
        "exactly one benchmarks grant: {grants:?}"
    );
    assert_eq!(benchmarks[0].access, "read-only");
    assert_eq!(
        Path::new(&benchmarks[0].source),
        project.path().join("benchmarks/component")
    );
    // A sibling component's benchmarks are never granted.
    fs::create_dir_all(project.path().join("benchmarks/other")).unwrap();
    let mut grants = Vec::new();
    append_authoring_grants(&config, &component, &component, project.path(), &mut grants).unwrap();
    assert!(
        !grants
            .iter()
            .any(|grant| grant.source.contains("benchmarks/other")),
        "sibling benchmarks must not be granted"
    );
}
