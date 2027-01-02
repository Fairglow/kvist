//! Independent, fail-closed validation of untrusted version-one requests.
//!
//! Validation has two layers. Every request, regardless of phase or toolchain,
//! is checked against the generic protocol invariants: bounded canonical paths,
//! portable environment names, resource maxima, digest-shaped identities, a
//! `system` or `cargo` toolchain, phase-appropriate grant purposes and access,
//! non-overlapping destinations, and a structural correspondence between each
//! declared cache/scratch/lockfile endpoint and exactly one matching grant.
//!
//! The exact mediated-Cargo constraints (offline locked test verification,
//! native source-only metadata admission, or `<cargo> fetch --locked` acquisition with its
//! writable Cargo home, lockfile workspace, and promotion intent) are layered
//! on **only** when a Cargo toolchain or a Cargo cache is selected. A generic
//! system-toolchain authoring or verification request keeps its established
//! shape and is never forced into the Cargo topology.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Component, Path, PathBuf};

use sha2::{Digest, Sha256};

mod native_cache;

use crate::origin::{
    self, CANONICAL_CRATES_IO_DOWNLOAD_ORIGIN, CANONICAL_CRATES_IO_INDEX_ORIGIN,
    CANONICAL_CRATES_IO_NAME,
};
use crate::protocol::{
    Access, AllowedSource, Cache, CacheEndpoint, CachePromotion, Grant, LockfileWorkspace,
    MAX_ARGV_ENTRIES, MAX_CACHE_BYTES, MAX_ENVIRONMENT_ENTRIES, MAX_FILE_BYTES, MAX_FILES,
    MAX_GRANTS, MAX_NETWORK_SOURCES, MAX_OUTPUT_BYTES, MAX_PROCESSES, MAX_REQUEST_BYTES,
    MAX_SCRATCH_BYTES, MAX_STACK_BYTES, MAX_VALUE_BYTES, MAX_WALL_TIME_MS, NetworkMode,
    PROTOCOL_VERSION, Phase, Purpose, REQUEST_PROTOCOL, Resources, SandboxRequest, Scratch,
    Toolchain,
};

/// A precise, non-secret reason a request is refused.
///
/// A validation success attests only that the request is well-formed and
/// within policy. It does **not** attest that host isolation was enforced:
/// the runner still re-verifies installed digests, identities, mount
/// origins, and host-code state at execution time, and enforcement can fail
/// closed when its prerequisites are unavailable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProtocolError {
    /// The request exceeds the bounded size limit before parsing.
    TooLarge {
        /// The actual byte count.
        size: usize,
        /// The accepted byte limit.
        limit: usize,
    },
    /// The bytes are not well-formed version-one JSON, or carry an unknown field.
    Malformed {
        /// A non-secret detail describing the shape problem.
        detail: String,
    },
    /// The request is well-formed but violates a protocol invariant.
    Invalid {
        /// A non-secret detail describing the violated invariant.
        detail: String,
    },
}

impl fmt::Display for ProtocolError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLarge { size, limit } => write!(
                formatter,
                "sandbox request of {size} bytes exceeds the {limit}-byte protocol limit"
            ),
            Self::Malformed { detail } => {
                write!(formatter, "malformed version-one sandbox request: {detail}")
            }
            Self::Invalid { detail } => {
                write!(formatter, "invalid version-one sandbox request: {detail}")
            }
        }
    }
}

impl std::error::Error for ProtocolError {}

fn invalid(detail: impl Into<String>) -> ProtocolError {
    ProtocolError::Invalid {
        detail: detail.into(),
    }
}

/// Fixed, non-overlapping sandbox destinations for the read-only vendored
/// dependency material, its offline resolver configuration, and the runtime bin
/// directory. They are pinned here so a Cargo verification cannot smuggle
/// unbounded read-only authority at an arbitrary destination: the vendored
/// registry is only ever mounted at `/workspace/vendored`, the offline
/// configuration only at `/workspace/.cargo`, and the runtime bin only at
/// `/workspace/bin`.
const VENDORED_REGISTRY_MOUNT: &str = "/workspace/vendored";
const VENDORED_CARGO_CONFIG_MOUNT: &str = "/workspace/.cargo";
const RUNTIME_BIN_MOUNT: &str = "/workspace/bin";

/// Parses the bounded, closed wire request without trusting its producer.
pub fn parse_request(bytes: &[u8]) -> Result<SandboxRequest, ProtocolError> {
    if bytes.len() > MAX_REQUEST_BYTES {
        return Err(ProtocolError::TooLarge {
            size: bytes.len(),
            limit: MAX_REQUEST_BYTES,
        });
    }
    serde_json::from_slice(bytes).map_err(|error| ProtocolError::Malformed {
        detail: error.to_string(),
    })
}

/// Parses and validates a request in one fail-closed operation.
///
/// Use this at the request boundary. A successful result attests only that
/// the request is well-formed and within policy; it does **not** attest that
/// host isolation was enforced, and it must never be treated as a substitute
/// for the runner's independent re-validation and enforcement.
///
/// ```
/// let bytes = br#"{"protocol":"kvist-sandbox-request-v1","protocol_version":1,"unknown":true}"#;
/// assert!(matches!(
///     galla::validation::parse_and_validate(bytes),
///     Err(galla::validation::ProtocolError::Malformed { .. })
/// ));
/// ```
pub fn parse_and_validate(bytes: &[u8]) -> Result<SandboxRequest, ProtocolError> {
    let request = parse_request(bytes)?;
    validate(&request)?;
    Ok(request)
}

/// Whether a path selects a standard administrative directory or its contents.
///
/// This normalizes lexical components, not filesystem symlinks. Callers
/// selecting host executables check both their original and canonical paths.
pub fn is_administrative_path(path: &Path) -> bool {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::ParentDir => {
                normalized.pop();
            }
            Component::CurDir => {}
            component => normalized.push(component.as_os_str()),
        }
    }
    ["/sbin", "/usr/sbin", "/usr/local/sbin"]
        .iter()
        .any(|directory| normalized.starts_with(directory))
}

pub(crate) fn is_system_grant(grant: &Grant) -> bool {
    matches!(grant.destination.as_str(), "/usr" | "/usr/local")
        && grant.source == grant.destination
        && grant.access == Access::ReadOnly
        && grant.purpose == Purpose::Toolchain
}

/// Validates all host-independent protocol invariants.
pub fn validate(request: &SandboxRequest) -> Result<(), ProtocolError> {
    validate_request(request, REQUEST_PROTOCOL)
}

/// Validates the closed version-one namespace/grant/resource/identity contract
/// for the named protocol identifier.
///
/// The one-shot request and the versioned session launch share this exact
/// contract: the session mode is a separate, explicit protocol mode beside the
/// one-shot request, not a reinterpretation of it. Both must name the same
/// closed namespace, grant, resource, and identity invariants before any
/// session-specific authority is considered.
pub(crate) fn validate_request(
    request: &SandboxRequest,
    expected_protocol: &str,
) -> Result<(), ProtocolError> {
    if request.protocol != expected_protocol {
        return Err(invalid(format!(
            "protocol must be `{expected_protocol}`, not `{}`",
            request.protocol
        )));
    }
    if request.protocol_version != PROTOCOL_VERSION {
        return Err(invalid(format!(
            "protocol_version must be {PROTOCOL_VERSION}, not {}",
            request.protocol_version
        )));
    }

    // Generic invariants apply to every request, whatever its phase or
    // toolchain. Cargo-specific rules are layered on afterwards.
    validate_argv(&request.argv)?;
    validate_absolute(&request.working_directory, "working directory")?;
    if let Some(home) = &request.home {
        validate_absolute(home, "home mount")?;
        if reserved_launch_path(home) {
            return Err(invalid(
                "home mount overlaps the reserved sandbox launcher or system layout",
            ));
        }
    }
    validate_environment_shape(request)?;
    validate_resources(&request.resources)?;
    validate_identities(request)?;
    validate_toolchain(request)?;
    validate_grants(request)?;
    validate_path_grants(request)?;
    validate_network(request)?;
    validate_optional_roots(request)?;

    match request.phase {
        Phase::Authoring => validate_authoring(request),
        Phase::DependencyAcquisition => validate_acquisition(request),
        Phase::Verification => validate_verification(request),
    }?;
    if request.network.mode != NetworkMode::Deny {
        return Err(invalid(
            "cross-boundary networking is forbidden; use deny with no allowed_sources",
        ));
    }
    Ok(())
}

fn validate_argv(argv: &[String]) -> Result<(), ProtocolError> {
    if argv.is_empty() || argv.len() > MAX_ARGV_ENTRIES {
        return Err(invalid(format!(
            "argv must contain between 1 and {MAX_ARGV_ENTRIES} entries"
        )));
    }
    for (index, argument) in argv.iter().enumerate() {
        bounded(argument, &format!("argv entry {index}"))?;
        if argument.contains('\0') {
            return Err(invalid(format!("argv entry {index} contains a NUL byte")));
        }
    }
    validate_absolute(&argv[0], "argv program")
}

fn validate_environment_shape(request: &SandboxRequest) -> Result<(), ProtocolError> {
    let environment = &request.environment;

    if environment.len() > MAX_ENVIRONMENT_ENTRIES {
        return Err(invalid(format!(
            "environment has more than {MAX_ENVIRONMENT_ENTRIES} entries"
        )));
    }
    for (name, value) in environment {
        bounded(name, &format!("environment name `{name}`"))?;
        bounded(value, &format!("environment value for `{name}`"))?;
        if !is_portable_environment_name(name) {
            return Err(invalid(format!(
                "environment name `{name}` must be a portable identifier"
            )));
        }
        if value.contains('\0') {
            return Err(invalid(format!(
                "environment value for `{name}` contains a NUL byte"
            )));
        }
        if request.phase != Phase::Authoring && is_dangerous_environment_name(name) {
            return Err(invalid(format!(
                "environment variable `{name}` is not permitted in a sandbox request"
            )));
        }
    }
    Ok(())
}

/// Whether every `PATH` entry selects a directory inside one granted
/// read-only destination. This runs after grants are validated so a PATH
/// entry cannot be rejected before a more specific identity or source
/// requirement is reported.
fn validate_path_grants(request: &SandboxRequest) -> Result<(), ProtocolError> {
    let path_value = request
        .environment
        .get("PATH")
        .map(String::as_str)
        .unwrap_or_default();
    if path_value.is_empty() {
        return Ok(());
    }
    // Administrative trees are blocked in every phase: a PATH entry selecting
    // one would resolve to masked-empty destinations anyway, so the request is
    // rejected with the actionable reason instead of silently wasting a run.
    for entry in path_value.split(':') {
        if is_administrative_path(Path::new(entry)) {
            return Err(invalid(
                "PATH must not select administrative directories (/sbin, /usr/sbin, /usr/local/sbin); use /usr/bin, /bin or /usr/local/bin",
            ));
        }
    }
    if request.phase == Phase::Authoring {
        for entry in path_value.split(':') {
            validate_absolute(entry, "authoring PATH entry")?;
        }
        return Ok(());
    }
    if path_value
        .split(':')
        .any(|entry| !path_within_grants(request, entry))
    {
        return Err(invalid(
            "PATH must select only granted read-only directories",
        ));
    }
    Ok(())
}

fn is_portable_environment_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    matches!(bytes.next(), Some(byte) if byte == b'_' || byte.is_ascii_alphabetic())
        && bytes.all(|byte| byte == b'_' || byte.is_ascii_alphanumeric())
}

fn is_dangerous_environment_name(name: &str) -> bool {
    name.starts_with("LD_")
        || name.ends_with("_PROXY")
        || name == "NO_PROXY"
        || name == "GIT_ASKPASS"
        || name == "SSH_ASKPASS"
        || name == "GIT_SSH"
        || name == "GIT_SSH_COMMAND"
        || name == "GIT_CONFIG"
        || name == "GIT_CONFIG_GLOBAL"
        || name == "GIT_CONFIG_SYSTEM"
        || name.starts_with("CARGO_SOURCE_")
        || name.starts_with("CARGO_REGISTRIES_")
        || name.starts_with("CARGO_HTTP_")
        || name == "CARGO_REGISTRY_TOKEN"
}

fn validate_resources(resources: &Resources) -> Result<(), ProtocolError> {
    for (name, value, maximum) in [
        ("wall_time_ms", resources.wall_time_ms, MAX_WALL_TIME_MS),
        (
            "max_output_bytes",
            resources.max_output_bytes,
            MAX_OUTPUT_BYTES,
        ),
        ("max_processes", resources.max_processes, MAX_PROCESSES),
        ("max_files", resources.max_files, MAX_FILES),
        (
            "max_scratch_bytes",
            resources.max_scratch_bytes,
            MAX_SCRATCH_BYTES,
        ),
    ] {
        if value == 0 || value > maximum {
            return Err(invalid(format!(
                "resource {name} must be nonzero and no greater than the safe maximum {maximum}"
            )));
        }
    }
    if let Some(value) = resources.max_file_bytes
        && (value == 0 || value > MAX_FILE_BYTES)
    {
        return Err(invalid(format!(
            "resource max_file_bytes must be nonzero and no greater than the safe maximum {MAX_FILE_BYTES}"
        )));
    }
    if let Some(value) = resources.max_stack_bytes
        && (value == 0 || value > MAX_STACK_BYTES)
    {
        return Err(invalid(format!(
            "resource max_stack_bytes must be nonzero and no greater than the safe maximum {MAX_STACK_BYTES}"
        )));
    }
    if let Some(value) = resources.max_cache_bytes
        && (value == 0 || value > MAX_CACHE_BYTES)
    {
        return Err(invalid(format!(
            "resource max_cache_bytes must be nonzero and no greater than the safe maximum {MAX_CACHE_BYTES}"
        )));
    }
    Ok(())
}

fn validate_identities(request: &SandboxRequest) -> Result<(), ProtocolError> {
    for (label, value) in [
        ("runner identity", request.identities.runner.as_str()),
        ("policy identity", request.identities.policy.as_str()),
        ("toolchain identity", request.identities.toolchain.as_str()),
        ("command identity", request.identities.command.as_str()),
        (
            "mount plan identity",
            request.identities.mount_plan.as_str(),
        ),
        (
            "backend identity",
            request.identities.backend.digest.as_str(),
        ),
    ] {
        validate_digest(value, label)?;
    }
    validate_absolute(&request.identities.backend.path, "backend path")
}

/// Confirms the toolchain shape for either kind, and binds its identity to the
/// approval-bound `identities.toolchain`. A Cargo toolchain additionally names
/// an immutable root plus a `cargo` executable that must live strictly beneath
/// that root.
fn validate_toolchain(request: &SandboxRequest) -> Result<(), ProtocolError> {
    match &request.toolchain {
        Toolchain::System { identity, root } => {
            validate_digest(identity, "toolchain block identity")?;
            validate_absolute(root, "toolchain root")?;
            require_toolchain_identity(request, identity)?;
        }
        Toolchain::Cargo {
            identity,
            root,
            cargo,
        } => {
            validate_digest(identity, "toolchain block identity")?;
            validate_absolute(root, "Cargo toolchain root")?;
            validate_absolute(cargo, "Cargo toolchain path")?;
            if cargo == root || !path_contains(root, cargo) {
                return Err(invalid(
                    "Cargo toolchain cargo path must live strictly beneath the toolchain root",
                ));
            }
            require_toolchain_identity(request, identity)?;
        }
    }
    Ok(())
}

fn require_toolchain_identity(
    request: &SandboxRequest,
    identity: &str,
) -> Result<(), ProtocolError> {
    if request.identities.toolchain != *identity {
        return Err(invalid(
            "toolchain block identity must equal identities.toolchain",
        ));
    }
    Ok(())
}

fn reserved_launch_path(path: &str) -> bool {
    [
        crate::context::SANDBOX_MARKER,
        "/usr",
        "/lib",
        "/lib64",
        "/bin",
        "/sbin",
        "/etc/ld.so.preload",
        "/etc/ld.so.cache",
    ]
    .iter()
    .chain(crate::private_network::SOCKET_DIRECTORIES.iter())
    .any(|reserved| path_contains(reserved, path) || path_contains(path, reserved))
}

fn validate_grants(request: &SandboxRequest) -> Result<(), ProtocolError> {
    if request.grants.is_empty() || request.grants.len() > MAX_GRANTS {
        return Err(invalid(format!(
            "request must declare between 1 and {MAX_GRANTS} grants"
        )));
    }
    let mut destinations: Vec<String> = Vec::with_capacity(request.grants.len());
    let mut seen: BTreeSet<String> = BTreeSet::new();
    for (index, grant) in request.grants.iter().enumerate() {
        let label = format!("grant {index}");
        validate_absolute(&grant.source, &format!("{label} source"))?;
        validate_absolute(&grant.destination, &format!("{label} destination"))?;
        if reserved_launch_path(&grant.destination) && !is_system_grant(grant) {
            return Err(invalid(format!(
                "{label} destination overlaps the reserved sandbox marker, launcher or system layout"
            )));
        }
        if grant.destination.contains("/../")
            || grant.destination.contains("/./")
            || grant.destination.ends_with("/..")
            || grant.destination.ends_with("/.")
        {
            return Err(invalid(format!(
                "{label} destination `{}` contains non-canonical components",
                grant.destination
            )));
        }
        let source_path = std::path::Path::new(&grant.source);
        if let Ok(meta) = source_path.symlink_metadata()
            && meta.file_type().is_symlink()
        {
            return Err(invalid(format!(
                "{label} source `{}` is a symbolic link",
                grant.source
            )));
        }
        validate_digest(&grant.identity, &format!("{label} identity"))?;
        validate_grant_purpose_access(grant.purpose, grant.access, request.phase, &label)?;
        validate_phase_purpose(request.phase, grant.purpose, &label)?;
        if !seen.insert(grant.destination.clone()) {
            return Err(invalid(format!(
                "grant destination `{}` is declared more than once",
                grant.destination
            )));
        }
        destinations.push(grant.destination.clone());
    }
    for (left_index, left) in destinations.iter().enumerate() {
        for right in destinations.iter().skip(left_index + 1) {
            if path_contains(left, right) || path_contains(right, left) {
                return Err(invalid(format!(
                    "grant destination `{left}` overlaps grant destination `{right}`"
                )));
            }
        }
    }
    Ok(())
}

fn validate_grant_purpose_access(
    purpose: Purpose,
    access: Access,
    phase: Phase,
    label: &str,
) -> Result<(), ProtocolError> {
    let write = access == Access::ReadWrite;
    // A dependency cache and the lockfile workspace may be writable only during
    // mediated acquisition; a dependency cache is strictly read-only during
    // verification.
    let acquisition = phase == Phase::DependencyAcquisition;
    let allows_write = matches!(purpose, Purpose::Authoring | Purpose::Scratch)
        || (matches!(
            purpose,
            Purpose::DependencyCache | Purpose::Lockfile | Purpose::Registry
        ) && acquisition);
    if write && !allows_write {
        return Err(invalid(format!(
            "{label} grants read-write access to a read-only purpose in this phase"
        )));
    }
    if purpose == Purpose::Scratch && !write {
        return Err(invalid(format!(
            "{label} scratch purpose requires read-write access"
        )));
    }
    Ok(())
}

fn validate_phase_purpose(
    phase: Phase,
    purpose: Purpose,
    label: &str,
) -> Result<(), ProtocolError> {
    let permitted = match phase {
        Phase::Authoring => matches!(
            purpose,
            Purpose::Context | Purpose::Authoring | Purpose::Toolchain | Purpose::Scratch
        ),
        Phase::Verification => matches!(
            purpose,
            Purpose::Context
                | Purpose::Verification
                | Purpose::Authoring
                | Purpose::Toolchain
                | Purpose::DependencyCache
                | Purpose::Scratch
                | Purpose::Registry
                | Purpose::CargoConfig
                | Purpose::Runtime
        ),
        Phase::DependencyAcquisition => matches!(
            purpose,
            Purpose::Toolchain
                | Purpose::Runtime
                | Purpose::Scratch
                | Purpose::DependencyCache
                | Purpose::Registry
                | Purpose::Lockfile
        ),
    };
    if !permitted {
        return Err(invalid(format!(
            "{label} purpose is not permitted in this phase"
        )));
    }
    Ok(())
}

fn validate_network(request: &SandboxRequest) -> Result<(), ProtocolError> {
    let network = &request.network;
    if network.allowed_sources.len() > MAX_NETWORK_SOURCES {
        return Err(invalid(format!(
            "network allowed_sources exceeds the {MAX_NETWORK_SOURCES}-source limit"
        )));
    }
    match network.mode {
        NetworkMode::Deny if !network.allowed_sources.is_empty() => Err(invalid(
            "network mode `deny` must declare no allowed_sources",
        )),
        NetworkMode::Deny => Ok(()),
        NetworkMode::PackageSources if request.phase != Phase::DependencyAcquisition => {
            Err(invalid(
                "network mode `package-sources` is permitted only during dependency acquisition",
            ))
        }
        NetworkMode::PackageSources if network.allowed_sources.is_empty() => Err(invalid(
            "network mode `package-sources` requires at least one source",
        )),
        NetworkMode::PackageSources => {
            let mut names = BTreeSet::new();
            let mut identities = BTreeSet::new();
            let mut origins = Vec::new();
            for (index, source) in network.allowed_sources.iter().enumerate() {
                let identity = validate_source(source, index, &mut names, &mut origins)?;
                if !identities.insert(identity) {
                    return Err(invalid(
                        "network allowed sources must have distinct derived identities",
                    ));
                }
            }
            for (left_index, left) in origins.iter().enumerate() {
                for right in origins.iter().skip(left_index + 1) {
                    if origin::origins_overlap(left, right) {
                        return Err(invalid(
                            "network allowed sources declare overlapping package-source origins",
                        ));
                    }
                }
            }
            Ok(())
        }
    }
}

fn validate_source(
    source: &AllowedSource,
    index: usize,
    names: &mut BTreeSet<String>,
    origins: &mut Vec<origin::Origin>,
) -> Result<String, ProtocolError> {
    let label = format!("network allowed source {index}");
    match source {
        AllowedSource::CargoRegistry {
            name,
            index_origin,
            download_origin,
            identity,
        } => {
            bounded(name, &format!("{label} name"))?;
            if !is_safe_registry_name(name) || !names.insert(name.clone()) {
                return Err(invalid(format!(
                    "{label} registry name must be a unique nonempty safe token"
                )));
            }
            let (index_origin_parsed, download_origin_parsed) = if name == CANONICAL_CRATES_IO_NAME
            {
                if index_origin != CANONICAL_CRATES_IO_INDEX_ORIGIN
                    || download_origin != CANONICAL_CRATES_IO_DOWNLOAD_ORIGIN
                {
                    return Err(invalid(format!(
                        "{label} `crates-io` must use its exact canonical origins"
                    )));
                }
                (
                    origin::parse_production(index_origin)
                        .map_err(|error| invalid(format!("{label} index origin: {error}")))?,
                    origin::parse_production(download_origin)
                        .map_err(|error| invalid(format!("{label} download origin: {error}")))?,
                )
            } else {
                let index_parsed = canonical_production_origin(index_origin, &label)?;
                let download_parsed = canonical_production_origin(download_origin, &label)?;
                if index_origin == CANONICAL_CRATES_IO_INDEX_ORIGIN
                    || download_origin == CANONICAL_CRATES_IO_DOWNLOAD_ORIGIN
                {
                    return Err(invalid(format!(
                        "{label} must not impersonate the built-in crates.io origins"
                    )));
                }
                (index_parsed, download_parsed)
            };
            origins.push(index_origin_parsed);
            origins.push(download_origin_parsed);
            let derived = registry_identity(name, index_origin, download_origin);
            if identity != &derived {
                return Err(invalid(format!(
                    "{label} identity does not equal the independently derived registry identity"
                )));
            }
            Ok(derived)
        }
        AllowedSource::CargoGit {
            repository,
            revision,
            identity,
        } => {
            bounded(repository, &format!("{label} repository"))?;
            if !is_immutable_git_revision(revision) {
                return Err(invalid(format!(
                    "{label} revision must be exactly 40 lower-case hexadecimal digits"
                )));
            }
            let parsed = canonical_production_origin(repository, &label)?;
            if parsed.scheme() != origin::Scheme::Https {
                return Err(invalid(format!("{label} repository must use HTTPS")));
            }
            origins.push(parsed);
            let derived = git_identity(repository, revision);
            if identity != &derived {
                return Err(invalid(format!(
                    "{label} identity does not equal the independently derived Git identity"
                )));
            }
            Ok(derived)
        }
    }
}

fn canonical_production_origin(value: &str, label: &str) -> Result<origin::Origin, ProtocolError> {
    bounded(value, &format!("{label} origin"))?;
    if !origin::is_canonical_origin_url(value) {
        return Err(invalid(format!(
            "{label} origin must be a canonical origin without credentials, query, fragment, or percent aliases"
        )));
    }
    if let Ok(parsed) = origin::parse_production(value) {
        return Ok(parsed);
    }
    if let Ok(parsed) = origin::parse(value) {
        return Ok(parsed);
    }
    Err(invalid(format!(
        "{label} origin must be a canonical HTTPS or loopback origin without credentials, query, fragment, or percent aliases"
    )))
}

/// Confirms every declared scratch/cache/lockfile endpoint corresponds to
/// exactly one already-validated grant at the same destination with the correct
/// access, purpose, and approval-bound identity. Grant destinations are unique
/// and non-overlapping, so a matching grant means the endpoint neither overlaps
/// an unrelated grant nor smuggles authority the grant set does not declare.
fn validate_optional_roots(request: &SandboxRequest) -> Result<(), ProtocolError> {
    let grants = grants_by_destination(request);
    if let Some(cache) = &request.cache {
        if cache.native.is_some() {
            native_cache::validate_structure(request, cache, &grants)?;
        }
        validate_cache_structural(cache, &grants)?;
    }
    if let Some(scratch) = &request.scratch {
        validate_scratch_structural(scratch, &grants)?;
    }
    Ok(())
}

fn validate_cache_structural(
    cache: &Cache,
    grants: &BTreeMap<&str, &Grant>,
) -> Result<(), ProtocolError> {
    validate_cache_paths(cache)?;
    if let Some(writable) = &cache.writable {
        validate_cache_endpoint(
            writable,
            grants,
            Access::ReadWrite,
            "cache writable Cargo home",
        )?;
    }
    if let Some(approved) = &cache.approved {
        validate_cache_endpoint(
            approved,
            grants,
            Access::ReadOnly,
            "cache approved Cargo home",
        )?;
    }
    if let Some(lockfile) = &cache.lockfile {
        validate_lockfile_structural(lockfile, grants)?;
    }
    if let Some(promotion) = &cache.promotion {
        validate_promotion_structural(cache, promotion, grants)?;
    }
    Ok(())
}

fn validate_cache_endpoint(
    endpoint: &CacheEndpoint,
    grants: &BTreeMap<&str, &Grant>,
    access: Access,
    label: &str,
) -> Result<(), ProtocolError> {
    validate_absolute(&endpoint.destination, &format!("{label} destination"))?;
    validate_digest(&endpoint.identity, &format!("{label} identity"))?;
    require_endpoint_grant(
        grants,
        &endpoint.destination,
        &endpoint.identity,
        access,
        Purpose::DependencyCache,
        label,
    )
}

fn validate_lockfile_structural(
    lockfile: &LockfileWorkspace,
    grants: &BTreeMap<&str, &Grant>,
) -> Result<(), ProtocolError> {
    validate_absolute(&lockfile.destination, "cache lockfile destination")?;
    validate_digest(&lockfile.before_identity, "cache lockfile before identity")?;
    require_endpoint_grant(
        grants,
        &lockfile.destination,
        &lockfile.before_identity,
        Access::ReadWrite,
        Purpose::Lockfile,
        "cache lockfile workspace",
    )
}

fn validate_promotion_structural(
    cache: &Cache,
    promotion: &CachePromotion,
    grants: &BTreeMap<&str, &Grant>,
) -> Result<(), ProtocolError> {
    validate_absolute(&promotion.source, "cache promotion source")?;
    let grant = grants.get(promotion.source.as_str()).ok_or_else(|| {
        invalid(format!(
            "cache promotion source `{}` does not correspond to any declared grant",
            promotion.source
        ))
    })?;
    if grant.purpose != Purpose::DependencyCache || grant.access != Access::ReadWrite {
        return Err(invalid(
            "cache promotion source must correspond to a read-write dependency-cache grant",
        ));
    }
    if promotion.source != cache.cargo_home {
        return Err(invalid(
            "cache promotion source must be the real acquisition CARGO_HOME",
        ));
    }
    if let Some(writable) = &cache.writable
        && promotion.source != writable.destination
    {
        return Err(invalid(
            "cache promotion source must be the declared writable Cargo-home endpoint",
        ));
    }
    Ok(())
}

fn validate_scratch_structural(
    scratch: &Scratch,
    grants: &BTreeMap<&str, &Grant>,
) -> Result<(), ProtocolError> {
    validate_absolute(&scratch.destination, "scratch destination")?;
    validate_digest(&scratch.identity, "scratch identity")?;
    require_endpoint_grant(
        grants,
        &scratch.destination,
        &scratch.identity,
        Access::ReadWrite,
        Purpose::Scratch,
        "scratch",
    )
}

fn require_endpoint_grant(
    grants: &BTreeMap<&str, &Grant>,
    destination: &str,
    identity: &str,
    access: Access,
    purpose: Purpose,
    label: &str,
) -> Result<(), ProtocolError> {
    let grant = grants.get(destination).ok_or_else(|| {
        invalid(format!(
            "{label} destination `{destination}` does not correspond to any declared grant"
        ))
    })?;
    if grant.access != access {
        return Err(invalid(format!(
            "{label} destination `{destination}` corresponds to a grant with the wrong access mode"
        )));
    }
    if grant.purpose != purpose {
        return Err(invalid(format!(
            "{label} destination `{destination}` corresponds to a grant with the wrong purpose"
        )));
    }
    if grant.identity != identity {
        return Err(invalid(format!(
            "{label} destination `{destination}` identity does not match its corresponding grant"
        )));
    }
    Ok(())
}

fn grants_by_destination(request: &SandboxRequest) -> BTreeMap<&str, &Grant> {
    request
        .grants
        .iter()
        .map(|grant| (grant.destination.as_str(), grant))
        .collect()
}

/// Whether `value` selects a directory inside one granted read-only
/// destination. A PATH entry must resolve to authority the request explicitly
/// granted read-only: it cannot point at writable scratch, an unmounted host
/// directory, or any destination the grant set does not cover. Standard bin
/// directories are part of the read-only System view; administrative sbin
/// trees are blocked, never selectable.
fn granted_read_only_contains(request: &SandboxRequest, value: &str) -> bool {
    matches!(value, "/bin" | "/usr/bin" | "/usr/local/bin")
        || request.grants.iter().any(|grant| {
            grant.access == Access::ReadOnly && path_contains(&grant.destination, value)
        })
}

/// Whether every `PATH` entry selects a directory inside one granted
/// read-only destination. This is the generic check applied to any request
/// that declares a `PATH`; the exact Cargo phases additionally require the
/// single entry to be one explicit directory.
fn path_within_grants(request: &SandboxRequest, entry: &str) -> bool {
    granted_read_only_contains(request, entry)
}

// -- Phase-specific validation -------------------------------------------------

fn validate_authoring(request: &SandboxRequest) -> Result<(), ProtocolError> {
    if request.network.mode != NetworkMode::Deny {
        return Err(invalid("authoring must have denied network"));
    }
    if matches!(request.toolchain, Toolchain::Cargo { .. }) {
        return Err(invalid("Cargo toolchain is reserved for Cargo phases"));
    }
    if request.cache.is_some() {
        return Err(invalid("authoring must not declare a Cargo cache"));
    }
    Ok(())
}

/// True when a request selects the mediated-Cargo topology and must satisfy the
/// exact Cargo phase constraints in addition to the generic invariants.
fn is_cargo_phase(request: &SandboxRequest) -> bool {
    matches!(request.toolchain, Toolchain::Cargo { .. }) || request.cache.is_some()
}

fn validate_verification(request: &SandboxRequest) -> Result<(), ProtocolError> {
    if request.network.mode != NetworkMode::Deny {
        return Err(invalid("verification requires denied network"));
    }
    if is_cargo_phase(request) {
        validate_cargo_verification(request)
    } else {
        // A generic system-toolchain verification keeps its established shape:
        // a denied network plus the generic grant/purpose invariants already
        // checked above are sufficient.
        Ok(())
    }
}

fn validate_acquisition(request: &SandboxRequest) -> Result<(), ProtocolError> {
    if request.network.mode != NetworkMode::PackageSources {
        return Err(invalid(
            "dependency acquisition requires package-sources network mode",
        ));
    }
    if request.argv.len() != 3 || request.argv[1] != "fetch" || request.argv[2] != "--locked" {
        return Err(invalid(
            "dependency-acquisition argv must be exactly `<cargo> fetch --locked` and must not execute build scripts",
        ));
    }
    let (cargo_identity, cargo_path) = cargo_toolchain(request)?;
    require_cargo_toolchain_root_grant(request, cargo_identity)?;
    if request.argv[0] != *cargo_path {
        return Err(invalid("Cargo toolchain cargo path must equal argv[0]"));
    }
    let cache = request
        .cache
        .as_ref()
        .ok_or_else(|| invalid("dependency acquisition requires a Cargo cache"))?;
    let scratch = request
        .scratch
        .as_ref()
        .ok_or_else(|| invalid("dependency acquisition requires writable scratch"))?;
    if cache.native.is_some() {
        return native_cache::validate_phase(request, cache, scratch, false, false);
    }
    let writable = cache
        .writable
        .as_ref()
        .ok_or_else(|| invalid("dependency acquisition requires a writable Cargo-home endpoint"))?;
    let lockfile = cache.lockfile.as_ref().ok_or_else(|| {
        invalid("dependency acquisition requires an isolated writable lockfile workspace")
    })?;
    let promotion = cache
        .promotion
        .as_ref()
        .ok_or_else(|| invalid("dependency acquisition requires cache-promotion intent"))?;
    if cache.approved.is_some() {
        return Err(invalid(
            "dependency acquisition must not declare a read-only approved Cargo home",
        ));
    }
    if request.resources.max_cache_bytes.is_none() {
        return Err(invalid(
            "dependency acquisition requires a nonzero max_cache_bytes bound",
        ));
    }
    if writable.destination != cache.cargo_home {
        return Err(invalid(
            "acquisition writable Cargo-home endpoint must equal cache cargo_home",
        ));
    }
    if promotion.source != cache.cargo_home {
        return Err(invalid(
            "cache promotion source must be the real acquisition CARGO_HOME",
        ));
    }
    if request.working_directory != lockfile.destination {
        return Err(invalid(
            "dependency acquisition working_directory must equal the lockfile workspace",
        ));
    }
    require_exact_environment(
        request,
        &request.environment,
        &[
            ("HOME", child_path(&scratch.destination, "home")?),
            ("PATH", String::new()),
            ("CARGO_HOME", cache.cargo_home.clone()),
            (
                "CARGO_TARGET_DIR",
                child_path(&scratch.destination, "target")?,
            ),
            ("CARGO_NET_GIT_FETCH_WITH_CLI", "false".to_owned()),
        ],
    )?;
    ensure_exact_cargo_purposes(
        request,
        &[
            Purpose::Toolchain,
            Purpose::Runtime,
            Purpose::DependencyCache,
            Purpose::Scratch,
            Purpose::Lockfile,
        ],
    )
}

/// Whether `args` (the argv after `cargo`) is an integration-only
/// invocation: the approved `CARGO_TEST_INTEGRATION_PREFIX` followed
/// by one or more `--test NAME` pairs, with no other flags. The
/// target name must be a single path segment — never empty, never
/// `.`/`..`, and never containing `/`, `\\` or a NUL — matching
/// Cargo's own target-name rule, so a request cannot smuggle a path
/// or a second flag in through a name. At least one pair is required:
/// the bare prefix alone would run every target, unit tests
/// included.
fn is_integration_only_test<'a>(args: impl Iterator<Item = &'a str>) -> bool {
    let mut args = args.peekable();
    if !args
        .by_ref()
        .take(crate::protocol::CARGO_TEST_INTEGRATION_PREFIX.len())
        .eq(crate::protocol::CARGO_TEST_INTEGRATION_PREFIX)
    {
        return false;
    }
    let mut pairs = 0;
    while let Some(flag) = args.next() {
        if flag != "--test" {
            return false;
        }
        let Some(name) = args.next() else {
            return false;
        };
        if name.is_empty()
            || name.starts_with('-')
            || name.contains(['/', '\\', '\0'])
            || matches!(name, "." | "..")
        {
            return false;
        }
        pairs += 1;
    }
    pairs > 0
}

/// A package-scoped `clippy --fix`: the approved prefix followed by
/// exactly one `--package <name>` pair. The name is validated with
/// the same shape rules as integration `--test` names, so a crafted
/// argv cannot smuggle extra flags or paths past the approval bound.
/// Exactly one package is required: zero would fix the workspace
/// default member (the wrong component), and more than one would
/// reintroduce sibling-suite target resolution failures.
/// `test --offline --locked --lib --bins --package <name>` and
/// nothing else: the package-scoped unit-test lane for one owning
/// package. Naming exactly one package is what makes the run
/// component-local; a bare `--workspace` spelling (or a second
/// `--package`) would re-admit sibling members' unit tests.
fn is_package_scoped_unit_test<'a>(args: impl Iterator<Item = &'a str>) -> bool {
    let mut args = args.peekable();
    if !args
        .by_ref()
        .take(crate::protocol::CARGO_UNIT_TEST_PACKAGE_PREFIX.len())
        .eq(crate::protocol::CARGO_UNIT_TEST_PACKAGE_PREFIX)
    {
        return false;
    }
    if args.next() != Some("--package") {
        return false;
    }
    let Some(name) = args.next() else {
        return false;
    };
    if name.is_empty()
        || name.starts_with('-')
        || name.contains(['/', '\\', '\0'])
        || matches!(name, "." | "..")
    {
        return false;
    }
    args.next().is_none()
}

/// `clippy --offline --locked --lib --bins --package <name> -- -D
/// warnings` and nothing else: the package-scoped unit-only clippy
/// lane for one owning package, mirroring the unit-test lane.
fn is_package_scoped_unit_clippy<'a>(args: impl Iterator<Item = &'a str>) -> bool {
    let mut args = args.peekable();
    if !args
        .by_ref()
        .take(crate::protocol::CARGO_CLIPPY_UNIT_PACKAGE_PREFIX.len())
        .eq(crate::protocol::CARGO_CLIPPY_UNIT_PACKAGE_PREFIX)
    {
        return false;
    }
    if args.next() != Some("--package") {
        return false;
    }
    let Some(name) = args.next() else {
        return false;
    };
    if name.is_empty()
        || name.starts_with('-')
        || name.contains(['/', '\\', '\0'])
        || matches!(name, "." | "..")
    {
        return false;
    }
    args.next() == Some("--")
        && args.next() == Some("-D")
        && args.next() == Some("warnings")
        && args.next().is_none()
}

fn is_package_scoped_clippy_fix<'a>(args: impl Iterator<Item = &'a str>) -> bool {
    let mut args = args.peekable();
    if !args
        .by_ref()
        .take(crate::protocol::CARGO_CLIPPY_FIX_PREFIX.len())
        .eq(crate::protocol::CARGO_CLIPPY_FIX_PREFIX)
    {
        return false;
    }
    if args.next() != Some("--package") {
        return false;
    }
    let Some(name) = args.next() else {
        return false;
    };
    if name.is_empty()
        || name.starts_with('-')
        || name.contains(['/', '\\', '\0'])
        || matches!(name, "." | "..")
    {
        return false;
    }
    args.next().is_none()
}

fn validate_cargo_verification(request: &SandboxRequest) -> Result<(), ProtocolError> {
    let native = request
        .cache
        .as_ref()
        .is_some_and(|cache| cache.native.is_some());
    let args = request.argv.iter().skip(1).map(String::as_str);
    // The test selections are exact, distinct argv shapes, except
    // the integration-only one, which is parameterized: the
    // approved `test --offline --locked --workspace` prefix plus
    // one `--test NAME` pair per integration target. Naming the
    // targets is what makes it integration-only — Cargo's
    // `--tests` is a kind filter, not a restriction, and
    // `--test NAME` only adds targets, so a bare `--tests`
    // invocation (or one with a single `--test`) would silently
    // also run the unit tests.
    let test = args.clone().eq(["test", "--offline", "--locked"])
        || (native
            && (args.clone().eq(crate::protocol::CARGO_CONTRACT_TEST_ARGS)
                || args.clone().eq(crate::protocol::CARGO_UNIT_TEST_ARGS)
                || args.clone().eq(crate::protocol::CARGO_ALL_TEST_ARGS)
                || is_package_scoped_unit_test(args.clone())
                || is_integration_only_test(args.clone())));
    let fix = native
        && (args.clone().eq(crate::protocol::CARGO_FMT_FIX_ARGS)
            || args
                .clone()
                .eq(crate::protocol::CARGO_WORKSPACE_FMT_FIX_ARGS)
            || args
                .clone()
                .eq(crate::protocol::CARGO_WORKSPACE_CLIPPY_FIX_ARGS)
            || is_package_scoped_clippy_fix(args.clone()));
    let quality = native
        && (args.clone().eq(["fmt", "--check"])
            || args
                .clone()
                .eq(crate::protocol::CARGO_WORKSPACE_FMT_CHECK_ARGS)
            || args
                .clone()
                .eq(crate::protocol::CARGO_WORKSPACE_CLIPPY_ARGS)
            || args.clone().eq(crate::protocol::CARGO_WORKSPACE_BUILD_ARGS)
            || args.clone().eq([
                "clippy",
                "--offline",
                "--locked",
                "--all-targets",
                "--",
                "-D",
                "warnings",
            ])
            || args.clone().eq(crate::protocol::CARGO_CLIPPY_UNIT_ARGS)
            || is_package_scoped_unit_clippy(args.clone())
            || args
                .clone()
                .eq(crate::protocol::CARGO_CHECK_ALL_TARGETS_ARGS)
            || args.clone().eq(["build", "--offline", "--locked"])
            || args.clone().eq(crate::protocol::CARGO_PUBLIC_DOC_ARGS));
    let metadata = native
        && args.eq([
            "metadata",
            "--offline",
            "--locked",
            "--format-version",
            "1",
            "--all-features",
        ]);
    if !test && !metadata && !quality && !fix {
        return Err(invalid(if native {
            "native Cargo verification requires exact offline test, fmt, clippy, build, doc, or metadata arguments"
        } else {
            "Cargo verification argv must be exactly `<cargo> test --offline --locked`"
        }));
    }
    let (cargo_identity, cargo_path) = cargo_toolchain(request)?;
    require_cargo_toolchain_root_grant(request, cargo_identity)?;
    if request.argv[0] != *cargo_path {
        return Err(invalid("Cargo toolchain cargo path must equal argv[0]"));
    }
    let cache = request
        .cache
        .as_ref()
        .ok_or_else(|| invalid("Cargo verification requires an approved Cargo home"))?;
    let scratch = request
        .scratch
        .as_ref()
        .ok_or_else(|| invalid("Cargo verification requires writable target scratch"))?;
    if cache.native.is_some() {
        return native_cache::validate_phase(request, cache, scratch, !metadata, fix);
    }
    let approved = cache.approved.as_ref().ok_or_else(|| {
        invalid("Cargo verification requires a read-only approved Cargo-home endpoint")
    })?;
    if request.resources.max_cache_bytes.is_none() {
        return Err(invalid(
            "Cargo verification against an approved Cargo home requires max_cache_bytes",
        ));
    }
    if cache.writable.is_some() || cache.lockfile.is_some() || cache.promotion.is_some() {
        return Err(invalid(
            "Cargo verification cache may contain only the approved Cargo-home endpoint",
        ));
    }
    if approved.destination != cache.cargo_home {
        return Err(invalid(
            "Cargo verification approved endpoint must equal cache cargo_home",
        ));
    }
    require_exact_environment(
        request,
        &request.environment,
        &[
            ("HOME", child_path(&scratch.destination, "home")?),
            ("PATH", String::new()),
            ("CARGO_HOME", cache.cargo_home.clone()),
            (
                "CARGO_TARGET_DIR",
                child_path(&scratch.destination, "target")?,
            ),
            ("CARGO_NET_OFFLINE", "true".to_owned()),
        ],
    )?;
    let workspace_present = request.grants.iter().any(|grant| {
        grant.destination == request.working_directory
            && grant.purpose == Purpose::Verification
            && grant.access == Access::ReadOnly
    });
    if !workspace_present {
        return Err(invalid(
            "Cargo verification working_directory requires a matching read-only verification grant",
        ));
    }
    // The vendored registry and its offline resolver configuration are
    // read-only extensions of the closed topology, each pinned to its fixed,
    // non-overlapping destination.
    require_vendored_mount(request, Purpose::Registry, VENDORED_REGISTRY_MOUNT)?;
    require_vendored_mount(request, Purpose::CargoConfig, VENDORED_CARGO_CONFIG_MOUNT)?;
    // The runtime bin is what `PATH` resolves `rustc`, `rustdoc`, and the system
    // linker from; it is a read-only extension pinned to its fixed destination.
    require_vendored_mount(request, Purpose::Runtime, RUNTIME_BIN_MOUNT)?;
    ensure_exact_cargo_purposes(
        request,
        &[
            Purpose::Toolchain,
            Purpose::DependencyCache,
            Purpose::Scratch,
            Purpose::Verification,
            Purpose::Registry,
            Purpose::CargoConfig,
            Purpose::Runtime,
        ],
    )
}

fn cargo_toolchain(request: &SandboxRequest) -> Result<(&str, &str), ProtocolError> {
    let Toolchain::Cargo {
        identity, cargo, ..
    } = &request.toolchain
    else {
        return Err(invalid("Cargo phases require Toolchain::Cargo"));
    };
    Ok((identity, cargo))
}

/// Returns the single read-only vendored-material grant for `purpose`, pinning
/// it to its fixed, non-overlapping sandbox destination. Requiring both a
/// distinct destination and read-only access keeps the vendored mounts a
/// constrained, non-writable extension of the closed Cargo topology.
fn require_vendored_mount(
    request: &SandboxRequest,
    purpose: Purpose,
    destination: &str,
) -> Result<(), ProtocolError> {
    let grant = request
        .grants
        .iter()
        .find(|grant| grant.purpose == purpose)
        .ok_or_else(|| {
            invalid(format!(
                "Cargo verification requires a {purpose:?} mount at {destination}"
            ))
        })?;
    if grant.destination != destination {
        return Err(invalid(format!(
            "Cargo verification {purpose:?} mount must be at {destination}, not {}",
            grant.destination
        )));
    }
    if grant.access != Access::ReadOnly {
        return Err(invalid(format!(
            "Cargo verification {purpose:?} mount at {destination} must be read-only"
        )));
    }
    Ok(())
}

/// Confirms there is exactly one read-only toolchain grant whose destination is
/// the Cargo toolchain root and whose identity is bound to the toolchain block
/// (and thus to `identities.toolchain`). The single grant is the immutable
/// root, not the executable file alone.
fn require_cargo_toolchain_root_grant(
    request: &SandboxRequest,
    identity: &str,
) -> Result<(), ProtocolError> {
    let Toolchain::Cargo { root, .. } = &request.toolchain else {
        return Err(invalid("Cargo phases require Toolchain::Cargo"));
    };
    let grants = grants_by_destination(request);
    require_endpoint_grant(
        &grants,
        root,
        identity,
        Access::ReadOnly,
        Purpose::Toolchain,
        "Cargo toolchain root",
    )
}

fn validate_cache_paths(cache: &Cache) -> Result<(), ProtocolError> {
    validate_absolute(&cache.cargo_home, "cache cargo_home")?;
    validate_absolute(&cache.registry, "cache registry")?;
    validate_absolute(&cache.git, "cache git")?;
    if cache.native.is_some() {
        return Ok(());
    }
    if cache.registry != child_path(&cache.cargo_home, "registry")?
        || cache.git != child_path(&cache.cargo_home, "git")?
    {
        return Err(invalid(
            "cache registry and git must be the exact registry and git children of cargo_home",
        ));
    }
    Ok(())
}

/// Confirms the grant set consists of exactly one grant per required purpose and
/// no others. Cargo phases have an exact, closed mount topology.
fn ensure_exact_cargo_purposes(
    request: &SandboxRequest,
    expected_purposes: &[Purpose],
) -> Result<(), ProtocolError> {
    ensure_exact_cargo_grants(
        request.grants.iter().map(|grant| grant.purpose),
        expected_purposes,
    )
}

fn ensure_exact_cargo_grants(
    purposes: impl Iterator<Item = Purpose> + Clone,
    expected_purposes: &[Purpose],
) -> Result<(), ProtocolError> {
    if purposes.clone().count() != expected_purposes.len()
        || purposes
            .clone()
            .any(|purpose| !expected_purposes.contains(&purpose))
        || expected_purposes
            .iter()
            .any(|purpose| purposes.clone().filter(|actual| actual == purpose).count() != 1)
    {
        return Err(invalid(
            "Cargo phase grants must be the exact required toolchain, cache, scratch, and workspace topology",
        ));
    }
    Ok(())
}

fn require_exact_environment(
    request: &SandboxRequest,
    environment: &BTreeMap<String, String>,
    required: &[(&str, String)],
) -> Result<(), ProtocolError> {
    let required_names: BTreeSet<&str> = required.iter().map(|(name, _)| *name).collect();
    if environment.len() != required_names.len()
        || environment
            .keys()
            .any(|name| !required_names.contains(name.as_str()))
    {
        return Err(invalid(
            "Cargo phase environment must contain exactly its phase-specific allowlist",
        ));
    }
    for (name, expected) in required {
        let actual = environment
            .get(*name)
            .ok_or_else(|| invalid(format!("Cargo phase environment requires `{name}`")))?;
        if *name == "PATH" {
            validate_path_environment(actual, request)?;
        } else if actual != expected {
            return Err(invalid(format!(
                "Cargo phase environment `{name}` must be exactly `{expected}`"
            )));
        }
    }
    Ok(())
}

fn validate_path_environment(value: &str, request: &SandboxRequest) -> Result<(), ProtocolError> {
    if value.is_empty() || value.contains(':') {
        return Err(invalid(
            "Cargo PATH must be one explicit nonempty canonical absolute directory",
        ));
    }
    validate_absolute(value, "Cargo PATH")?;
    // A Cargo PATH selects the single runtime directory the build resolves
    // executables from. It must live strictly inside one granted read-only
    // destination so it cannot point at writable scratch, an unmounted host
    // directory, or any authority the request did not explicitly grant.
    if !granted_read_only_contains(request, value) {
        return Err(invalid(
            "Cargo PATH must select a directory inside a granted read-only destination",
        ));
    }
    Ok(())
}

fn child_path(parent: &str, child: &str) -> Result<String, ProtocolError> {
    validate_absolute(parent, "parent path")?;
    Ok(if parent == "/" {
        format!("/{child}")
    } else {
        format!("{parent}/{child}")
    })
}

/// Independently derives the canonical registry identity used by the maerg.
///
/// The identity is bound to the registry name, index origin, and download
/// origin (`kvist/cargo-registry/v1\0` + length-prefixed `name`, `index_origin`,
/// `download_origin`), never to the registry name alone.
pub fn registry_identity(name: &str, index_origin: &str, download_origin: &str) -> String {
    source_identity(
        b"kvist/cargo-registry/v1\0",
        &[
            name.as_bytes(),
            index_origin.as_bytes(),
            download_origin.as_bytes(),
        ],
    )
}

/// Independently derives the canonical immutable-Git identity used by the maerg.
pub fn git_identity(repository: &str, revision: &str) -> String {
    source_identity(
        b"kvist/cargo-git/v1\0",
        &[repository.as_bytes(), revision.as_bytes()],
    )
}

fn source_identity(domain: &[u8], fields: &[&[u8]]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(domain);
    for field in fields {
        hasher.update((field.len() as u64).to_be_bytes());
        hasher.update(field);
    }
    format!("sha256:{}", hex::encode(hasher.finalize()))
}

fn is_safe_registry_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

fn is_immutable_git_revision(value: &str) -> bool {
    value.len() == 40
        && value
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}

fn bounded(value: &str, label: &str) -> Result<(), ProtocolError> {
    if value.len() > MAX_VALUE_BYTES {
        return Err(invalid(format!(
            "{label} exceeds the {MAX_VALUE_BYTES}-byte limit"
        )));
    }
    Ok(())
}

fn validate_absolute(value: &str, label: &str) -> Result<(), ProtocolError> {
    bounded(value, label)?;
    if !value.starts_with('/') || value.contains('\0') {
        return Err(invalid(format!(
            "{label} must be an absolute path without NUL"
        )));
    }
    if value != "/" && value.ends_with('/') {
        return Err(invalid(format!("{label} must not have a trailing slash")));
    }
    for component in value.split('/').skip(1) {
        if component.is_empty() || component == "." || component == ".." {
            return Err(invalid(format!(
                "{label} must be canonical without duplicate separators, `.` or `..`"
            )));
        }
    }
    Ok(())
}

fn validate_digest(value: &str, label: &str) -> Result<(), ProtocolError> {
    let Some(hex) = value.strip_prefix("sha256:") else {
        return Err(invalid(format!("{label} must be a sha256 digest")));
    };
    if hex.len() != 64
        || !hex
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    {
        return Err(invalid(format!(
            "{label} must be sha256: followed by 64 lower-case hexadecimal digits"
        )));
    }
    Ok(())
}

fn path_contains(ancestor: &str, descendant: &str) -> bool {
    ancestor == descendant
        || ancestor == "/"
        || descendant
            .strip_prefix(ancestor)
            .is_some_and(|suffix| suffix.starts_with('/'))
}

#[cfg(test)]
mod identity_binding_tests {
    use super::*;
    use std::collections::BTreeMap;

    fn identity_digest(bytes: &[u8]) -> String {
        format!("sha256:{}", hex::encode(Sha256::digest(bytes)))
    }

    fn encode_request(value: &serde_json::Value) -> Vec<u8> {
        serde_json::to_vec(value).expect("encode request")
    }

    /// Builds a `<cargo> fetch --locked` acquisition request whose single allowed
    /// source is `source`. The source is supplied as a full JSON object so a
    /// test can substitute the identity, name, or origins to probe the binding.
    fn acquisition_request_with_source(source: &serde_json::Value) -> SandboxRequest {
        let network = serde_json::json!({
            "mode": "package-sources",
            "allowed_sources": [source]
        });
        let resources = serde_json::json!({
            "wall_time_ms": 5000,
            "max_output_bytes": 65536,
            "max_processes": 16,
            "max_files": 256,
            "max_file_bytes": 1048576,
            "max_stack_bytes": 1048576,
            "max_scratch_bytes": 1048576,
            "max_cache_bytes": 1048576
        });
        let identities = serde_json::json!({
            "runner": identity_digest(b"runner"),
            "backend": {
                "kind": "bubblewrap",
                "path": "/usr/bin/bwrap",
                "digest": identity_digest(b"backend")
            },
            "policy": identity_digest(b"policy"),
            "toolchain": identity_digest(b"cargo"),
            "command": identity_digest(b"command"),
            "mount_plan": identity_digest(b"mount-plan")
        });
        let grants = serde_json::json!([
            {
                "source": "/host/toolchain",
                "destination": "/workspace/toolchain",
                "access": "read-only",
                "purpose": "toolchain",
                "identity": identity_digest(b"cargo")
            },
            {
                "source": "/host/attempt/cargo-home",
                "destination": "/workspace/cargo-home",
                "access": "read-write",
                "purpose": "dependency-cache",
                "identity": identity_digest(b"attempt-cargo-home")
            },
            {
                "source": "/host/attempt/scratch",
                "destination": "/workspace/scratch",
                "access": "read-write",
                "purpose": "scratch",
                "identity": identity_digest(b"acquisition-scratch")
            },
            {
                "source": "/host/attempt/lockfile",
                "destination": "/workspace/lockfile",
                "access": "read-write",
                "purpose": "lockfile",
                "identity": identity_digest(b"lockfile-before")
            }
        ]);
        let toolchain = serde_json::json!({
            "kind": "cargo",
            "identity": identity_digest(b"cargo"),
            "root": "/workspace/toolchain",
            "cargo": "/workspace/toolchain/cargo"
        });
        let cache = serde_json::json!({
            "cargo_home": "/workspace/cargo-home",
            "registry": "/workspace/cargo-home/registry",
            "git": "/workspace/cargo-home/git",
            "writable": {
                "destination": "/workspace/cargo-home",
                "identity": identity_digest(b"attempt-cargo-home")
            },
            "lockfile": {
                "destination": "/workspace/lockfile",
                "before_identity": identity_digest(b"lockfile-before")
            },
            "promotion": {
                "enabled": true,
                "source": "/workspace/cargo-home"
            }
        });
        let scratch = serde_json::json!({
            "destination": "/workspace/scratch",
            "identity": identity_digest(b"acquisition-scratch")
        });
        let environment: BTreeMap<String, String> = [
            ("HOME".to_owned(), "/workspace/scratch/home".to_owned()),
            ("PATH".to_owned(), "/usr/bin".to_owned()),
            ("CARGO_HOME".to_owned(), "/workspace/cargo-home".to_owned()),
            (
                "CARGO_TARGET_DIR".to_owned(),
                "/workspace/scratch/target".to_owned(),
            ),
            (
                "CARGO_NET_GIT_FETCH_WITH_CLI".to_owned(),
                "false".to_owned(),
            ),
        ]
        .into_iter()
        .collect();
        let bytes = serde_json::json!({
            "protocol": "kvist-sandbox-request-v1",
            "protocol_version": 1,
            "phase": "dependency-acquisition",
            "argv": ["/workspace/toolchain/cargo", "fetch", "--locked"],
            "working_directory": "/workspace/lockfile",
            "environment": environment,
            "network": network,
            "resources": resources,
            "identities": identities,
            "grants": grants,
            "toolchain": toolchain,
            "cache": cache,
            "scratch": scratch
        });
        parse_request(&encode_request(&bytes)).expect("acquisition request must parse")
    }

    /// The registry identity MUST be bound to the index and download origins,
    /// not to the registry name alone. A name-only SHA-256 is not a valid
    /// identity: it would let any registry reuse another's identity under a
    /// different name, or claim a different origin under the same name.
    #[test]
    fn registry_identity_is_bound_to_origins_not_name() {
        let index = "https://registry.example.invalid/index/";
        let download = "https://registry.example.invalid/crates/";
        let derived = registry_identity("private", index, download);

        // The name-only digest is a different value than the origin-bound one.
        let name_only = format!("sha256:{}", hex::encode(Sha256::digest(b"private")));
        assert_ne!(
            name_only, derived,
            "name-only digest must not equal the origin-bound identity"
        );

        // Changing either origin changes the derived identity.
        let different_index =
            registry_identity("private", "https://mirror.invalid/index/", download);
        let different_download =
            registry_identity("private", index, "https://mirror.invalid/crates/");
        assert_ne!(
            derived, different_index,
            "a different index origin must change the identity"
        );
        assert_ne!(
            derived, different_download,
            "a different download origin must change the identity"
        );

        // Changing any bound field (name, index_origin, or download_origin) changes the identity.
        let different_name = registry_identity("other", index, download);
        assert_ne!(
            derived, different_name,
            "changing the bound registry name also changes the identity"
        );
    }

    /// A request that supplies a name-only identity for a registry MUST be
    /// rejected: the identity must equal the independently derived, origin-bound
    /// value, never the SHA-256 of the name alone.
    #[test]
    fn request_rejects_name_only_registry_identity() {
        let index = "https://registry.example.invalid/index/";
        let download = "https://registry.example.invalid/crates/";
        let source = serde_json::json!({
            "kind": "cargo-registry",
            "name": "private",
            "index_origin": index,
            "download_origin": download,
            "identity": format!(
                "sha256:{}",
                hex::encode(Sha256::digest(b"private"))
            )
        });
        let request = acquisition_request_with_source(&source);
        let bytes = serde_json::to_value(&request).expect("reserialize");
        let error = parse_and_validate(&encode_request(&bytes))
            .expect_err("a name-only registry identity must be rejected");
        assert!(
            error
                .to_string()
                .contains("independently derived registry identity"),
            "rejection must name the origin-bound identity requirement: {error}"
        );
    }

    /// An identity derived from a different set of origins than the ones
    /// submitted must be rejected: the identity must be the one independently
    /// derived from the submitted index and download origins, not from any
    /// other origin pair.
    #[test]
    fn request_rejects_origin_identity_mismatch() {
        // The identity is the correct origin-bound value for a *different* set
        // of origins than the ones submitted. It must be rejected because the
        // identity is not the one independently derived from the submitted
        // index and download origins.
        let source = serde_json::json!({
            "kind": "cargo-registry",
            "name": "private",
            "index_origin": "https://registry.example.invalid/index/",
            "download_origin": "https://registry.example.invalid/crates/",
            "identity": registry_identity(
                "private",
                "https://mirror.invalid/index/",
                "https://mirror.invalid/crates/"
            )
        });
        let request = acquisition_request_with_source(&source);
        let bytes = serde_json::to_value(&request).expect("reserialize");
        let error = parse_and_validate(&encode_request(&bytes))
            .expect_err("an identity bound to different origins must be rejected");
        assert!(
            error
                .to_string()
                .contains("independently derived registry identity"),
            "rejection must name the origin-bound identity requirement: {error}"
        );
    }
}
