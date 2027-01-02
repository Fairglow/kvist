//! Strict, closed version-one wire protocol for the Kvist sandbox runner.
//!
//! These types are the runner's independent statement of the
//! `kvist-sandbox-request-v1` contract. Every type rejects unknown fields:
//! accepting an omitted or unrecognised capability is never compatible with
//! this pre-release protocol.

use std::collections::BTreeMap;

use hex::encode as hex_encode;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// The exact accepted request protocol identifier.
pub const REQUEST_PROTOCOL: &str = "kvist-sandbox-request-v1";
/// The exact accepted probe protocol identifier.
pub const PROBE_PROTOCOL: &str = "kvist-sandbox-probe-v1";
/// The single supported version of both protocol messages.
pub const PROTOCOL_VERSION: u32 = 1;

/// Maximum accepted request size before parsing. Sanity bound only:
/// a large projection's request must still parse.
pub const MAX_REQUEST_BYTES: usize = 1 << 21;
/// Maximum grants in one request. Must stay at least the Cargo
/// projection's mount ceiling (`MAX_MOUNTS` in
/// `maerg/src/sandbox/cargo_context.rs`), or a large projection
/// would be rejected here after being built.
pub const MAX_GRANTS: usize = 512;
/// Maximum environment entries in one request.
pub const MAX_ENVIRONMENT_ENTRIES: usize = 512;
/// Maximum argv entries in one request.
pub const MAX_ARGV_ENTRIES: usize = 2048;
/// Maximum package sources in one request, including crates.io.
pub const MAX_NETWORK_SOURCES: usize = 128;
/// Maximum promotion-manifest entries in one request.
pub const MAX_CACHE_MANIFEST_ENTRIES: usize = 8192;
/// Maximum byte length of one scalar protocol value.
pub const MAX_VALUE_BYTES: usize = 8192;

/// Maximum accepted wall-clock time (24 hours).
pub const MAX_WALL_TIME_MS: u64 = 24 * 60 * 60 * 1000;
/// Maximum captured output (512 MiB).
pub const MAX_OUTPUT_BYTES: u64 = 512 * 1024 * 1024;
/// Maximum concurrent processes and threads.
pub const MAX_PROCESSES: u64 = 8192;
/// Exit status of a non-interactive process-limit kill.
pub const PROCESS_LIMIT_EXIT: u8 = 3;
/// Terminal stderr line of a non-interactive process-limit kill.
pub const PROCESS_LIMIT_DIAGNOSTIC: &str = "galla: process count limit exceeded";
/// The sole additional native Cargo test target allowed for contract evidence.
pub const CARGO_CONTRACT_TEST_ARGS: [&str; 5] =
    ["test", "--offline", "--locked", "--test", "kvist-contract"];
/// Workspace unit tests only: the `#[cfg(test)]` modules inside
/// `src/` of every member, in library and binary targets. `--lib` and
/// `--bins` together (rather than `--lib` alone) keep bin-only
/// packages in the set, and `--workspace` selects every member rather
/// than only the workspace's `default-members`. This is the
/// whole-workspace lane (`kvist verify`); a component task gate uses
/// the package-scoped prefix below instead, so one member's unit
/// tests cannot block unrelated tasks in another member.
pub const CARGO_UNIT_TEST_ARGS: [&str; 6] = [
    "test",
    "--offline",
    "--locked",
    "--lib",
    "--bins",
    "--workspace",
];
/// Package-scoped prefix of the unit-test lane for one owning
/// package: `test --offline --locked --lib --bins --package <name>`.
/// The caller appends exactly one `--package <name>` pair naming the
/// owning component's package; naming the package is what restricts
/// the run to that component's own `#[cfg(test)]` modules, so a red
/// test in a sibling member defers that member's tasks instead of
/// blocking this component's. `--lib --bins` keeps bin-only
/// packages in the set.
pub const CARGO_UNIT_TEST_PACKAGE_PREFIX: [&str; 5] =
    ["test", "--offline", "--locked", "--lib", "--bins"];
/// The fixed prefix of an integration-only invocation. The caller
/// appends one `--test NAME` pair per integration target it wants
/// to run: a bare `--tests` is a kind filter, not a restriction,
/// and would also run the unit tests, while `--test NAME` only adds
/// targets, so the target list is the only thing that makes an
/// invocation integration-only.
pub const CARGO_TEST_INTEGRATION_PREFIX: [&str; 4] =
    ["test", "--offline", "--locked", "--workspace"];
/// Workspace unit and integration tests: `--lib --bins` plus every
/// integration target. The explicit `--tests` is required here, not
/// redundant: without it, `--lib --bins` alone already runs the
/// integration targets too, and adding `--test kvist-contract` would
/// only *add* that one target to the set rather than restrict it.
/// `--workspace` selects every member. This is the default `kvist
/// verify` test stage.
pub const CARGO_ALL_TEST_ARGS: [&str; 7] = [
    "test",
    "--offline",
    "--locked",
    "--lib",
    "--bins",
    "--tests",
    "--workspace",
];
/// The workspace public library documentation profile, including dependencies.
pub const CARGO_PUBLIC_DOC_ARGS: [&str; 6] = [
    "doc",
    "--offline",
    "--locked",
    "--workspace",
    "--all-features",
    "--lib",
];
/// Unit-only clippy: library and binary targets only, never
/// integration targets. Task verification uses this for non-contract
/// tasks, whose test gate is likewise unit-only; integration targets
/// are linted by the whole-workspace lane (and the deferred
/// integration pass), so a `tests/` compile error cannot gate a
/// component task that cannot influence it. `--lib` and `--bins`
/// together keep bin-only packages in the set, and `--workspace`
/// selects every member rather than only `default-members`. This is
/// the whole-workspace lane; a component task gate uses the
/// package-scoped prefix below.
pub const CARGO_CLIPPY_UNIT_ARGS: [&str; 9] = [
    "clippy",
    "--offline",
    "--locked",
    "--lib",
    "--bins",
    "--workspace",
    "--",
    "-D",
    "warnings",
];
/// Package-scoped prefix of the unit-only clippy lane for one owning
/// package: `clippy --offline --locked --lib --bins --package
/// <name> -- -D warnings`. The caller appends exactly one
/// `--package <name>` pair followed by the `-- -D warnings` lint
/// arguments, naming the owning component's package; naming the
/// package is what restricts the lint to that component's own unit
/// targets, so a lint failure in a sibling member cannot gate this
/// component's tasks.
pub const CARGO_CLIPPY_UNIT_PACKAGE_PREFIX: [&str; 5] =
    ["clippy", "--offline", "--locked", "--lib", "--bins"];
/// Compile-only check over every target, run before clippy in the
/// contract-task gate so a suite compile error is reported (and
/// repaired) as a compile error, not as a lint failure.
pub const CARGO_CHECK_ALL_TARGETS_ARGS: [&str; 4] =
    ["check", "--offline", "--locked", "--all-targets"];
/// Cargo quality commands permitted to edit only a private candidate.
pub const CARGO_FMT_FIX_ARGS: [&str; 1] = ["fmt"];
/// Format all members in an isolated quality candidate.
pub const CARGO_WORKSPACE_FMT_FIX_ARGS: [&str; 2] = ["fmt", "--all"];
/// Check formatting for all workspace members.
pub const CARGO_WORKSPACE_FMT_CHECK_ARGS: [&str; 3] = ["fmt", "--all", "--check"];
/// Lint all targets in all workspace members, including non-default members.
pub const CARGO_WORKSPACE_CLIPPY_ARGS: [&str; 8] = [
    "clippy",
    "--offline",
    "--locked",
    "--workspace",
    "--all-targets",
    "--",
    "-D",
    "warnings",
];
/// Apply Clippy suggestions to all workspace targets in a private candidate.
pub const CARGO_WORKSPACE_CLIPPY_FIX_ARGS: [&str; 7] = [
    "clippy",
    "--fix",
    "--offline",
    "--locked",
    "--workspace",
    "--all-targets",
    "--allow-no-vcs",
];
/// Build all workspace members without updating the lockfile or using the network.
pub const CARGO_WORKSPACE_BUILD_ARGS: [&str; 4] = ["build", "--offline", "--locked", "--workspace"];
/// Package-scoped clippy fixer prefix. The caller appends exactly one
/// `--package <name>` pair naming the owning component's package.
/// Pinning the fixer to one package is deliberate: the projected
/// workspace contains every member's `[[test]]` targets, so an
/// unscoped `--workspace --all-targets` fix fails target resolution
/// on a sibling component's suite (for example `tests/<member>/`)
/// before it can fix the component that owns the failure. A single
/// named package can only resolve its own targets, and dependency
/// crates are still checked as dependencies, so suggestions stay
/// complete for the files the fixer is allowed to edit.
pub const CARGO_CLIPPY_FIX_PREFIX: [&str; 7] = [
    "clippy",
    "--fix",
    "--offline",
    "--locked",
    "--all-targets",
    "--all-features",
    "--allow-no-vcs",
];
/// A native quality candidate lives under this private scratch child.
pub const CARGO_QUALITY_CANDIDATE: &str = "quality";
/// The only permitted native verification parallelism override.
pub const SERIAL_CARGO_ENV: [(&str, &str); 2] =
    [("CARGO_BUILD_JOBS", "1"), ("RUST_TEST_THREADS", "1")];
/// Maximum open files.
pub const MAX_FILES: u64 = 1 << 20;
/// Maximum payload stack size (`RLIMIT_STACK`, 32 GiB). A compiler thread
/// stack remedy (for example a raised `RUST_MIN_STACK`) is enforceable only
/// when the rlimit admits it, so the ceiling is generous but bounded.
pub const MAX_STACK_BYTES: u64 = 32 * 1024 * 1024 * 1024;
/// Maximum individual file size (16 GiB).
pub const MAX_FILE_BYTES: u64 = 16 * 1024 * 1024 * 1024;
/// Maximum scratch storage (128 GiB).
pub const MAX_SCRATCH_BYTES: u64 = 128 * 1024 * 1024 * 1024;
/// Maximum mediated Cargo-home storage (128 GiB).
pub const MAX_CACHE_BYTES: u64 = 128 * 1024 * 1024 * 1024;

/// The disjoint authority phase of a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Phase {
    /// An authoring agent.
    Authoring,
    /// A network-denied build/test verification or native source-only admission.
    Verification,
    /// A non-compiling Cargo dependency acquisition.
    DependencyAcquisition,
}

/// Mount access mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Access {
    /// The destination is read-only.
    ReadOnly,
    /// The destination is read-write.
    ReadWrite,
}

/// The fixed purpose of a mount grant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Purpose {
    /// Read-only task context.
    Context,
    /// Writable implementation or test root.
    Authoring,
    /// Read-only verification workspace.
    Verification,
    /// Read-only executable/toolchain material.
    Toolchain,
    /// Writable target and HOME scratch.
    Scratch,
    /// Cargo-home content.
    DependencyCache,
    /// Isolated writable workspace containing the acquisition lockfile.
    Lockfile,
    /// Registry data: read-only for verification, writable only for native
    /// dependency acquisition; also explicit read-only vendor exports.
    Registry,
    /// Read-only language offline configuration that directs the resolver at
    /// the vendored material (for example a `.cargo/config.toml`).
    CargoConfig,
    /// Read-only runtime bin directory exposing the toolchain binaries the
    /// build invokes by name (`rustc`, `rustdoc`) plus the system linker and
    /// archiver (`cc`, `ar`, `as`) so a locked build can compile and link
    /// without a host `PATH`.
    Runtime,
}

impl Purpose {
    /// The canonical mount-plan byte for this purpose. The byte values are
    /// the stable encoding the runner re-digests to bind an approved mount
    /// plan to the grants that actually mount.
    pub fn byte(self) -> u8 {
        match self {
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
        }
    }
}

/// Network authority requested by the phase.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum NetworkMode {
    /// No network authority.
    Deny,
    /// Typed package-source authority for Cargo acquisition only.
    PackageSources,
}

/// The only supported enforcement backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BackendKind {
    /// A Bubblewrap Linux namespace backend.
    Bubblewrap,
}

/// A source Cargo may contact in the acquisition phase.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum AllowedSource {
    /// A Cargo registry with separate sparse-index and crate-download origins.
    CargoRegistry {
        /// Registry name.
        name: String,
        /// Exact canonical index origin.
        index_origin: String,
        /// Exact canonical download origin.
        download_origin: String,
        /// Derived source identity.
        identity: String,
    },
    /// An immutable Cargo Git dependency.
    CargoGit {
        /// Exact canonical HTTPS repository URL.
        repository: String,
        /// Immutable 40-digit lower-case revision.
        revision: String,
        /// Derived source identity.
        identity: String,
    },
}

/// The network capability block.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Network {
    /// Requested network mode.
    pub mode: NetworkMode,
    /// Sources the transport may contact in package-source mode.
    ///
    /// The list is capped at [`MAX_NETWORK_SOURCES`] entries (crates.io
    /// included) and each entry must carry its derived
    /// [`registry_identity`](crate::validation::registry_identity) or
    /// [`git_identity`](crate::validation::git_identity) exactly. A deny-mode
    /// request must leave this list empty; any populated list is rejected.
    pub allowed_sources: Vec<AllowedSource>,
}

/// Bounded resource limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Resources {
    /// Wall-clock budget for the whole run in milliseconds; exceeding it
    /// kills the process group. Capped at [`MAX_WALL_TIME_MS`].
    pub wall_time_ms: u64,
    /// Combined stdout+stderr byte bound before the run is killed. Capped at
    /// [`MAX_OUTPUT_BYTES`].
    pub max_output_bytes: u64,
    /// Concurrent processes and threads in the run's process group. Capped
    /// at [`MAX_PROCESSES`]; exceeding it exits with
    /// [`PROCESS_LIMIT_EXIT`](crate::protocol::PROCESS_LIMIT_EXIT).
    pub max_processes: u64,
    /// `RLIMIT_NOFILE` cap inherited by the payload. Capped at [`MAX_FILES`].
    pub max_files: u64,
    /// Optional per-process file-write cap (`RLIMIT_FSIZE`), not a quota on
    /// existing host files. Omission means no payload file-size cap. Capped
    /// at [`MAX_FILE_BYTES`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_file_bytes: Option<u64>,
    /// Optional payload stack size (`RLIMIT_STACK`, the `ulimit -s` knob).
    /// The compiler thread-stack remedy `RUST_MIN_STACK` only works when the
    /// rlimit admits it, so the default is generous. Capped at
    /// [`MAX_STACK_BYTES`]; omission means no explicit stack cap.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_stack_bytes: Option<u64>,
    /// Bounded RAM budget enforced by the private `/tmp` and `/run` tmpfs
    /// mounts. Capped at [`MAX_SCRATCH_BYTES`].
    pub max_scratch_bytes: u64,
    /// Optional mediated Cargo-home storage bound. Capped at [`MAX_CACHE_BYTES`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_cache_bytes: Option<u64>,
}

/// Enforcement-backend identity covered by approval.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BackendIdentity {
    /// The enforcement backend family. Only [`BackendKind::Bubblewrap`] exists.
    pub kind: BackendKind,
    /// Installed backend executable path.
    pub path: String,
    /// `sha256:` digest of the installed backend the request was approved
    /// against. The runner re-hashes the located backend before any payload
    /// runs and refuses a mismatch.
    pub digest: String,
}

/// Approval-bound request identities.
///
/// Every field is an approval input the runner re-verifies against reality
/// before execution: [`runner`](Self::runner) and
/// [`backend`](Self::backend) against the installed binaries,
/// [`command`](Self::command) against the request argv via
/// [`command_identity`], and [`mount_plan`](Self::mount_plan) against the
/// request grants via [`mount_plan_identity`]. A mismatch is a refusal, not a
/// downgrade.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Identities {
    /// `sha256:` digest of the approved runner executable.
    pub runner: String,
    /// The approved enforcement backend identity.
    pub backend: BackendIdentity,
    /// The approved policy identity.
    pub policy: String,
    /// The approved toolchain identity.
    pub toolchain: String,
    /// The approved command identity; see [`command_identity`].
    pub command: String,
    /// The approved mount-plan identity; see [`mount_plan_identity`].
    pub mount_plan: String,
}

/// The canonical digest of an approval-bound command, recomputed from the
/// request argv. The encoding is `command` followed by a NUL, then each argv
/// element joined by NUL separators (the first element is not preceded by a
/// separator). This is the exact byte sequence the runner re-digests to bind
/// an approved command to the argv that actually runs.
/// The canonical digest of an approval-bound command, recomputed from the
/// request argv. The encoding is `command` followed by a NUL, then each argv
/// element joined by NUL separators (the first element is not preceded by a
/// separator). This is the exact byte sequence the runner re-digests to bind
/// an approved command to the argv that actually runs.
///
/// ```
/// let argv = vec!["/usr/bin/true".to_owned()];
/// assert_eq!(
///     galla::protocol::command_identity(&argv),
///     galla::protocol::command_identity(&argv)
/// );
/// ```
pub fn command_identity(argv: &[String]) -> String {
    let mut input = b"command\0".to_vec();
    for (index, argument) in argv.iter().enumerate() {
        if index > 0 {
            input.push(b'\0');
        }
        input.extend_from_slice(argument.as_bytes());
    }
    format!("sha256:{}", hex_encode(Sha256::digest(&input)))
}

/// The canonical digest of an approval-bound mount plan, recomputed from the
/// request grants. Each grant contributes its destination, a NUL, an access
/// byte (`0` read-only, `1` read-write), a purpose byte (see
/// [`Purpose::byte`]), and a NUL. The runner re-digests the concatenation to
/// bind the approved mount plan to the grants that actually mount.
pub fn mount_plan_identity(grants: &[Grant]) -> String {
    let mut plan = Vec::new();
    for grant in grants {
        plan.extend_from_slice(grant.destination.as_bytes());
        plan.push(b'\0');
        plan.push(match grant.access {
            Access::ReadOnly => b'0',
            Access::ReadWrite => b'1',
        });
        plan.push(grant.purpose.byte());
        plan.push(b'\0');
    }
    format!("sha256:{}", hex_encode(Sha256::digest(&plan)))
}

/// One typed host-to-sandbox mount grant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Grant {
    /// Canonical absolute host source path.
    pub source: String,
    /// Fixed canonical absolute sandbox destination.
    pub destination: String,
    /// Whether the destination is mounted read-only or read-write.
    pub access: Access,
    /// The fixed purpose that determines which phases may mount this grant
    /// and with which access.
    pub purpose: Purpose,
    /// The approval-bound grant identity.
    pub identity: String,
}

/// The approved toolchain.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Toolchain {
    /// A generic system toolchain rooted at an approval-bound immutable root.
    System {
        /// The approval-bound toolchain identity.
        identity: String,
        /// The canonical absolute immutable root of the toolchain.
        root: String,
    },
    /// A usable Cargo toolchain: an approval-bound immutable root that contains
    /// `cargo`, `rustc`, `rustlib`, and the linker dependencies, plus the exact
    /// `cargo` executable path beneath that root. The single read-only
    /// toolchain grant is the root, not the executable file alone.
    Cargo {
        /// The approval-bound toolchain identity.
        identity: String,
        /// The canonical absolute immutable root of the toolchain.
        root: String,
        /// The exact `cargo` executable path beneath that root.
        cargo: String,
    },
}

/// A cache endpoint backed by one exact grant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CacheEndpoint {
    /// Canonical absolute sandbox destination backed by exactly one grant.
    pub destination: String,
    /// The approval-bound endpoint identity.
    pub identity: String,
}

/// The pre-execution identity of the isolated writable lockfile workspace.
///
/// Only `before_identity` (the `Cargo.lock` content before `cargo fetch`) is a
/// legitimate authorization input. The post-fetch lockfile identity is an
/// *observation* the runner integration takes after the child exits; it is
/// deliberately absent from the request so no producer can assert an after
/// state the runner did not itself measure.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LockfileWorkspace {
    /// Writable workspace mount containing `Cargo.lock`.
    pub destination: String,
    /// The lockfile content identity before acquisition.
    pub before_identity: String,
}

/// Pre-execution authorization intent for constructing an immutable cache
/// generation from the fetched Cargo home.
///
/// This object carries only inputs that can be honestly authorized before the
/// child runs: whether promotion is intended and the writable Cargo home that
/// will supply the bytes. The post-fetch manifest, promoted-file checksums,
/// the observed lockfile-after identity, and the resulting generation identity
/// are all derived by the runner integration *after* the child exits and are
/// never accepted from the request. The destination is likewise absent: the
/// integration opens a provider-owned generation parent and passes that
/// capability directly to the cache primitive, so this wire object never
/// authorizes mutation of an arbitrary path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CachePromotion {
    /// Whether immutable-generation promotion is intended after the fetch.
    pub enabled: bool,
    /// Must be the real writable Cargo home used by `cargo fetch`.
    pub source: String,
}

/// The Cargo-home topology for a Cargo phase.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cache {
    /// The actual `CARGO_HOME`, not an unrelated staging cache.
    pub cargo_home: String,
    /// Native fixed data destination, or `${cargo_home}/registry` in export mode.
    pub registry: String,
    /// Native fixed data destination, or `${cargo_home}/git` in export mode.
    pub git: String,
    /// Explicit native data mode with private scratch-owned Cargo admin state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native: Option<NativeCache>,
    /// Writable Cargo-home endpoint in acquisition.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub writable: Option<CacheEndpoint>,
    /// Read-only project-approved Cargo-home endpoint in verification.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approved: Option<CacheEndpoint>,
    /// Acquisition lockfile workspace.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lockfile: Option<LockfileWorkspace>,
    /// Bound acquisition result ready for immutable generation creation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub promotion: Option<CachePromotion>,
}

/// Native Cargo data grants, excluding whole-home administration/configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeCache {
    /// Optional registry index, archives and expanded source data.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub registry: Option<CacheEndpoint>,
    /// Optional Git databases and checkouts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git: Option<CacheEndpoint>,
    /// Approved named registry aliases, excluding ambient configuration.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub registries: Option<Vec<NativeRegistryAlias>>,
}

/// One explicitly approved native registry name, index origin and protocol.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeRegistryAlias {
    /// Unique safe non-built-in registry name.
    pub name: String,
    /// Canonical HTTPS index origin, without Cargo's `sparse+` prefix.
    pub index_origin: String,
    /// Index transport semantics; omission selects sparse.
    #[serde(default)]
    pub protocol: NativeRegistryProtocol,
}

/// Cargo index semantics, independent of source networking authority.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum NativeRegistryProtocol {
    /// Preserve an HTTPS Git index URL without a sparse prefix.
    Git,
    /// Prefix an HTTPS index URL ending in `/` with `sparse+`.
    #[default]
    Sparse,
}

/// Writable target/HOME scratch endpoint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scratch {
    /// Canonical absolute sandbox destination for writable target/HOME scratch.
    pub destination: String,
    /// The approval-bound scratch identity.
    pub identity: String,
}

/// The complete closed execution request.
///
/// The request is read as one bounded JSON document (at most
/// [`MAX_REQUEST_BYTES`]) and every field is required unless marked
/// optional; unknown fields are rejected. Parsing and validation are
/// fail-closed and independent of the producer: a successfully validated
/// request is *authorized*, not *enforced*. The runner still re-verifies
/// installed binary digests, identities, mount origins, and host-code state
/// before any payload runs, and enforcement can additionally fail closed
/// (exit status 3) when its prerequisites are unavailable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SandboxRequest {
    /// Must be exactly [`REQUEST_PROTOCOL`].
    pub protocol: String,
    /// Must be exactly [`PROTOCOL_VERSION`].
    pub protocol_version: u32,
    /// The disjoint authority phase; determines which grant purposes, argv
    /// forms, and cache topology are admissible.
    pub phase: Phase,
    /// The exact payload argv, capped at [`MAX_ARGV_ENTRIES`] entries; the
    /// first entry is a canonical absolute executable path.
    pub argv: Vec<String>,
    /// The canonical absolute sandbox working directory, which must be one
    /// of the grant destinations.
    pub working_directory: String,
    /// The bounded environment (at most [`MAX_ENVIRONMENT_ENTRIES`] entries,
    /// each value at most [`MAX_VALUE_BYTES`] bytes). Cargo phases enforce an
    /// exact allowlisted environment.
    pub environment: BTreeMap<String, String>,
    /// The requested network authority.
    pub network: Network,
    /// Bounded resource limits for the run.
    pub resources: Resources,
    /// The approval-bound identities the runner re-verifies before execution.
    pub identities: Identities,
    /// Typed host-to-sandbox mount grants (at most [`MAX_GRANTS`]), with
    /// non-overlapping destinations.
    pub grants: Vec<Grant>,
    /// The approved toolchain (`system` or `cargo`).
    pub toolchain: Toolchain,
    /// The Cargo-home topology, required only by Cargo phases.
    pub cache: Option<Cache>,
    /// The writable target/HOME scratch endpoint, when the phase requires it.
    pub scratch: Option<Scratch>,
    /// The canonical absolute sandbox destination for the user home, mounted
    /// as a writable tmpfs. When `Some`, the enforcement mounts a tmpfs at
    /// this path before the grants, so read-only toolchain caches can be
    /// mounted into it at their expected `$HOME`-relative locations. When
    /// `None`, no home tmpfs is mounted and the `HOME` environment variable
    /// is set to the working directory.
    #[serde(default)]
    pub home: Option<String>,
}

/// Reference to a verified executable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExecutableReference {
    /// Canonical absolute executable path.
    pub path: String,
    /// `sha256:` digest of the executable.
    pub digest: String,
}

/// Kernel namespace capabilities verified by a future probe.
///
/// Every field is confirmed by actually executing the backend with the
/// corresponding isolation, not by inspecting the prober's own namespace
/// state; any unconfirmed capability fails the whole probe closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Namespaces {
    /// The mount namespace is isolated.
    pub mount: bool,
    /// The network namespace is isolated.
    pub network: bool,
    /// The PID namespace is isolated.
    pub pid: bool,
    /// The IPC namespace is isolated.
    pub ipc: bool,
    /// The UTS namespace is isolated.
    pub uts: bool,
    /// The user namespace is isolated.
    pub user: bool,
}

/// Verified backend capabilities.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Capabilities {
    /// The verified kernel namespace types.
    pub namespaces: Namespaces,
    /// Session creation (`setsid`) is confirmed.
    pub new_session: bool,
    /// Parent-death signal binding is confirmed.
    pub parent_death_signal: bool,
}

/// Closed probe response shape retained for the later Linux backend.
///
/// The response is emitted only when every production enforcement
/// capability is confirmed by real backend execution; a probe never reports
/// an unverified capability as available.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SandboxProbe {
    /// Exactly [`PROBE_PROTOCOL`].
    pub protocol: String,
    /// Exactly [`PROTOCOL_VERSION`].
    pub protocol_version: u32,
    /// The probed runner executable and its digest.
    pub runner: ExecutableReference,
    /// The located, verified enforcement backend and its digest.
    pub backend: BackendReference,
    /// The confirmed enforcement capabilities.
    pub capabilities: Capabilities,
}

/// Probe reference to the enforcement backend.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BackendReference {
    /// The kind of enforcement backend.
    pub kind: BackendKind,
    /// Canonical absolute backend path (never a symlink).
    pub path: String,
    /// `sha256:` digest of the installed backend.
    pub digest: String,
}
