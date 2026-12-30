//! Lightweight locked Rust readiness and explicitly authorized acquisition.
//!
//! No application configuration is read. Host Cargo inherits operator policy;
//! `--offline` constrains Cargo, not the operating system.

/// Native Cargo cache selectors, catalogue, admission, and provisioning.
pub mod cache;

use crate::{
    Error, ProcessFailure, Result,
    fs::{Dir, Identity, absolute, io_error},
    integrity::{self, LockedGraph, control},
    publication::{Publication, RECOVERY},
    resolver, unavailable,
    vendoring::{
        DEFAULT_VENDORED_DIRNAME, SANDBOX_CARGO_CONFIG_DIRNAME, VENDOR_MANIFEST_FILENAME,
        VENDOR_SANDBOX_MOUNT, VENDOR_SCHEMA_VERSION, VendorManifest, VendoringReport,
    },
};
use sav::{CancellationToken, CommandSpec, SupervisionPolicy, run_supervised_observed};
use std::{
    fs::File,
    io::Write,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    time::Duration,
};

const OPERATION_LOCK: &str = "vendor-operation.lock";

/// Explicit host acquisition controls. There are deliberately no defaults.
///
/// Every field is operator-selected; no default acquisition authority is
/// inferred from configuration or receipts.
#[derive(Debug, Clone)]
pub struct ProvisionOptions {
    /// Absolute executable outside the project, selected by the operator.
    pub cargo: PathBuf,
    /// Ask Cargo for offline acquisition, not OS network confinement.
    pub offline: bool,
    /// Explicit export destination; native [`cache::provision`] requires None.
    /// The directory export [`provision`] uses `.kvist/vendored` for None.
    pub vendored_dir: Option<PathBuf>,
    /// Positive wall-clock and idle bound, capped by shared project policy.
    pub timeout: Duration,
    /// Explicitly rebuild otherwise reusable material.
    pub force: bool,
}

/// Owned shared vendor-directory lock; released automatically on drop.
#[derive(Debug)]
pub struct ReadLease {
    directory: Dir,
}

impl ReadLease {
    /// Confirm the opened directory still occupies its original non-link path.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Cancelled`] on cancellation and
    /// [`Error::VendoringUnavailable`] or [`Error::Io`] when the directory
    /// identity changed or the path became unsafe.
    pub fn check(&self, cancellation: &CancellationToken) -> Result<()> {
        control(cancellation)?;
        self.directory.still_at_path()
    }
}

/// Hold shared read ownership through mount preparation and tool completion.
///
/// Opens `vendor` as a non-link directory and holds a shared advisory lock
/// until the returned [`ReadLease`] drops. Publication takes an exclusive
/// lock before replacement, so readers retain the read owner through mount
/// preparation and subprocess completion. Idle sessions must not hold a
/// lease.
///
/// # Errors
///
/// Returns [`Error::Cancelled`] on cancellation, [`Error::InUse`] when a
/// publisher holds the directory, and [`Error::VendoringUnavailable`] or
/// [`Error::Io`] for a missing, linked, or unsafe vendor directory.
pub fn read_lease(vendor: &Path, cancellation: &CancellationToken) -> Result<ReadLease> {
    control(cancellation)?;
    let directory = Dir::open(vendor)?;
    // A publisher holds the exclusive lock only for the duration of
    // one publication, which is bounded. Wait briefly for it to
    // finish instead of failing a read that would succeed a moment
    // later; a genuinely stuck publisher still reports `InUse`.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    loop {
        match directory.lock(true) {
            Ok(()) => break,
            Err(Error::InUse { .. }) if std::time::Instant::now() < deadline => {
                control(cancellation)?;
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
            Err(error) => return Err(error),
        }
    }
    control(cancellation)?;
    Ok(ReadLease { directory })
}

fn state_clear(state: &Dir) -> Result<()> {
    if state.exists(RECOVERY)? {
        return Err(unavailable(
            &state.display,
            "interrupted vendor publication requires explicit inspection and reconciliation",
        ));
    }
    Ok(())
}

struct ControlObservation {
    state: Option<Dir>,
    resolver: Option<String>,
    manifest_identity: Option<Identity>,
    resolver_identity: Option<Identity>,
}

fn inspect_controls(
    project: &Dir,
    graph: &LockedGraph,
    refuse_writer: bool,
    allow_legacy: bool,
) -> Result<ControlObservation> {
    let unmanaged = |state| -> Result<ControlObservation> {
        if allow_legacy {
            // The built-in crates.io resolver is the only implicit source policy.
            resolver::bind(
                &resolver::parse(
                    &crate::vendoring::offline_cargo_config(VENDOR_SANDBOX_MOUNT),
                    &graph.limits,
                )?,
                graph,
                true,
            )?;
        } else if graph.external() {
            return Err(unavailable(&project.display, "vendoring state absent"));
        }
        Ok(ControlObservation {
            state,
            resolver: None,
            manifest_identity: None,
            resolver_identity: None,
        })
    };
    if !project.exists(".kvist")? {
        return unmanaged(None);
    }
    let state = project.child(".kvist")?;
    state_clear(&state)?;
    if refuse_writer && state.exists(OPERATION_LOCK)? {
        return Err(Error::OperationLocked {
            path: state.display.join(OPERATION_LOCK),
        });
    }
    if !state.exists(VENDOR_MANIFEST_FILENAME)?
        && !state.exists(SANDBOX_CARGO_CONFIG_DIRNAME)?
        && (allow_legacy || !state.exists(DEFAULT_VENDORED_DIRNAME)?)
    {
        return unmanaged(Some(state));
    }
    let manifest_identity = validate_manifest(project, graph, &state)?;
    let cargo = state.child(SANDBOX_CARGO_CONFIG_DIRNAME)?;
    let (bytes, resolver_identity) = cargo.read("config.toml", graph.limits.max_metadata_bytes)?;
    let text = std::str::from_utf8(&bytes)
        .map_err(|_| unavailable(&cargo.display, "resolver is not UTF-8"))?;
    let config = resolver::parse(text, &graph.limits)?;
    resolver::bind(&config, graph, true)?;
    let config = toml::to_string(&config)
        .map_err(|_| unavailable(&cargo.display, "cannot serialize source configuration"))?;
    Ok(ControlObservation {
        state: Some(state),
        resolver: Some(config),
        manifest_identity: Some(manifest_identity),
        resolver_identity: Some(resolver_identity),
    })
}

fn validate_manifest(project: &Dir, graph: &LockedGraph, state: &Dir) -> Result<Identity> {
    let (bytes, identity) =
        state.read(VENDOR_MANIFEST_FILENAME, graph.limits.max_metadata_bytes)?;
    let manifest: VendorManifest = serde_json::from_slice(&bytes)
        .map_err(|_| unavailable(&project.display, "malformed vendoring manifest"))?;
    if manifest.schema_version != VENDOR_SCHEMA_VERSION
        || !manifest
            .lockfile_digest
            .strip_prefix("sha256:")
            .is_some_and(integrity::digest_shape)
    {
        return Err(unavailable(&project.display, "invalid vendoring receipt"));
    }
    if manifest.lockfile_digest != graph.digest {
        return Err(Error::VendoringStale {
            path: project.display.to_string_lossy().into_owned(),
            current: graph.digest.clone(),
            expected: manifest.lockfile_digest,
        });
    }
    Ok(identity)
}

fn confirm_controls(
    project: &Dir,
    graph: &LockedGraph,
    observed: &ControlObservation,
    refuse_writer: bool,
    allow_legacy: bool,
) -> Result<()> {
    if let Some(state) = &observed.state {
        state.still_at_path()?;
    }
    let current = inspect_controls(project, graph, refuse_writer, allow_legacy)?;
    if current.state.is_some() != observed.state.is_some()
        || current.manifest_identity != observed.manifest_identity
        || current.resolver_identity != observed.resolver_identity
    {
        return Err(unavailable(
            &project.display,
            "vendoring control state changed during validation",
        ));
    }
    Ok(())
}

fn check_at(
    project: &Dir,
    graph: &LockedGraph,
    vendor: &Path,
    token: &CancellationToken,
    refuse_writer: bool,
) -> Result<VendoringReport> {
    control(token)?;
    let observed = inspect_controls(project, graph, refuse_writer, false)?;
    if observed.resolver.is_none() {
        graph.unchanged(project, token)?;
        confirm_controls(project, graph, &observed, refuse_writer, false)?;
        return Ok(graph.report(vendor));
    }
    let lease = read_lease(vendor, token)?;
    let report = integrity::catalogue(graph, &lease.directory, token)?;
    graph.unchanged(project, token)?;
    confirm_controls(project, graph, &observed, refuse_writer, false)?;
    Ok(report)
}

/// Process-free, write-free metadata coherence and required package presence.
///
/// Returns a lightweight coherent Rust readiness report without reading
/// application configuration or starting subprocesses. Checks project
/// control state (publication fences, manifest/lock binding, resolver
/// binding) and the default `.kvist/vendored` catalogue, refusing a
/// present operation lock. A report with missing entries is not ready;
/// call [`VendoringReport::enforce`] to turn that into an error.
///
/// # Errors
///
/// Returns [`Error::Cancelled`] on cancellation,
/// [`Error::OperationLocked`] when a vendor operation is held,
/// [`Error::VendoringStale`] on lock drift, [`Error::VendoringIncomplete`]
/// for missing locked packages, and [`Error::VendoringUnavailable`] or
/// [`Error::Io`] for unsafe, malformed, or unreadable state.
///
/// [`VendoringReport::enforce`]: crate::vendoring::VendoringReport::enforce
pub fn check(project: &Path, cancellation: &CancellationToken) -> Result<VendoringReport> {
    control(cancellation)?;
    let project = Dir::open(project)?;
    let graph = LockedGraph::read(&project, cancellation)?;
    let vendor = project
        .display
        .join(".kvist")
        .join(DEFAULT_VENDORED_DIRNAME);
    check_at(&project, &graph, &vendor, cancellation, true)
}

/// Validate locked package identities and native metadata presence.
/// This catalogue-only check needs no application manifest or generated resolver.
/// Git locks must name immutable revisions; source replacement binding is checked
/// separately by project readiness and resolver validation.
///
/// Holds a shared [`read_lease`] on `vendor` while inspecting the package
/// catalogue, so publication cannot replace the tree mid-check. The report
/// is enforced: missing locked packages are an error, not a partial result.
///
/// # Errors
///
/// Returns [`Error::Cancelled`] on cancellation, [`Error::InUse`] when the
/// vendor directory is held by a publisher, [`Error::VendoringStale`] on
/// lock drift, [`Error::VendoringIncomplete`] for missing locked packages,
/// and [`Error::VendoringUnavailable`] or [`Error::Io`] for unsafe,
/// malformed, or unreadable state.
pub fn check_catalogue(
    project: &Path,
    vendor: &Path,
    cancellation: &CancellationToken,
) -> Result<VendoringReport> {
    control(cancellation)?;
    let project = Dir::open(project)?;
    let graph = LockedGraph::read(&project, cancellation)?;
    let lease = read_lease(vendor, cancellation)?;
    let report = integrity::catalogue(&graph, &lease.directory, cancellation)?;
    graph.unchanged(&project, cancellation)?;
    Ok(report)
}

/// Lightweight readiness against a read-only shared view and project controls.
///
/// Managed fences, manifest/lock binding and source replacement are checked without
/// inspecting the original vendor tree. The optional resolver is structurally
/// sanitized and retains the managed `/workspace/vendored` destination.
/// Unmanaged legacy catalogues may omit it only for crates.io/local locked graphs.
/// Partial managed state and missing locks always fail; nothing is written or run.
///
/// Holds a shared [`read_lease`] on `vendor` while the caller-owned view
/// is inspected, then returns the enforced catalogue report together with
/// the optional sanitized resolver configuration.
///
/// # Errors
///
/// Returns [`Error::Cancelled`] on cancellation,
/// [`Error::OperationLocked`] when a vendor operation is held,
/// [`Error::InUse`] when the vendor directory is held by a publisher,
/// [`Error::VendoringStale`] on lock drift,
/// [`Error::VendoringIncomplete`] for missing locked packages, and
/// [`Error::VendoringUnavailable`] or [`Error::Io`] for unsafe, malformed,
/// or unreadable state.
pub fn check_view(
    project: &Path,
    vendor: &Path,
    cancellation: &CancellationToken,
) -> Result<(VendoringReport, Option<String>)> {
    control(cancellation)?;
    let project = Dir::open(project)?;
    let graph = LockedGraph::read(&project, cancellation)?;
    let observed = inspect_controls(&project, &graph, true, true)?;
    let lease = read_lease(vendor, cancellation)?;
    let report = integrity::catalogue(&graph, &lease.directory, cancellation)?;
    graph.unchanged(&project, cancellation)?;
    confirm_controls(&project, &graph, &observed, true, true)?;
    control(cancellation)?;
    Ok((report, observed.resolver))
}

/// Parse closed Cargo-vendor source tables, retargeting directory sources only.
/// Build/env/alias/credential keys, replacement cycles, and unsafe destinations fail.
///
/// Convenience wrapper over [`resolver_config_with_limits`] using the
/// default [`VendorLimits`]. Only directory sources are retargeted; every
/// other source-table key is rejected.
///
/// # Errors
///
/// Returns [`Error::VendoringUnavailable`] for an unsafe destination,
/// malformed or unsupported source tables, or invalid limits.
pub fn resolver_config(config: &str, destination: &str) -> Result<String> {
    resolver_config_with_limits(config, destination, &crate::VendorLimits::default())
}

/// Retarget safe source tables using an explicitly loaded project policy.
///
/// # Errors
///
/// Returns [`Error::VendoringUnavailable`] for an unsafe destination,
/// malformed or unsupported source tables, or invalid limits.
pub fn resolver_config_with_limits(
    config: &str,
    destination: &str,
    limits: &crate::VendorLimits,
) -> Result<String> {
    limits.validate(Path::new("resolver"))?;
    resolver::retarget(config, destination, limits)
}

fn host_cargo(project: &Path, options: &ProvisionOptions) -> Result<PathBuf> {
    if options.timeout < Duration::from_secs(1) || !options.cargo.is_absolute() {
        return Err(unavailable(
            project,
            "Cargo must be absolute; timeout must be at least one second",
        ));
    }
    absolute(&options.cargo)?;
    // Executable symlinks are explicit host authority, unlike untrusted vendor data.
    let cargo = std::fs::canonicalize(&options.cargo)
        .map_err(|e| io_error("resolve host Cargo executable", &options.cargo, e))?;
    absolute(&cargo)?;
    let metadata = std::fs::metadata(&cargo)
        .map_err(|e| io_error("inspect host Cargo executable", &cargo, e))?;
    if cargo.starts_with(project)
        || !metadata.is_file()
        || metadata.permissions().mode() & 0o111 == 0
    {
        return Err(unavailable(
            project,
            "Cargo must be an executable regular host file outside the project",
        ));
    }
    // Preserve the selected executable's argv[0] (notably rustup's Cargo proxy).
    Ok(options.cargo.clone())
}

fn process_error(error: sav::Error) -> Error {
    let failure = match error {
        sav::Error::Cancelled => return Error::Cancelled,
        sav::Error::ProcessFailed { .. } => ProcessFailure::Exit,
        sav::Error::AttemptTimedOut { .. } | sav::Error::SupervisionExhausted { .. } => {
            ProcessFailure::Timeout
        }
        sav::Error::OutputLimitExceeded { .. } => ProcessFailure::OutputLimit,
        sav::Error::OutputStreamsRetained => ProcessFailure::RetainedStreams,
        sav::Error::Io { .. } => ProcessFailure::Io,
        _ => ProcessFailure::Supervision,
    };
    Error::Process { failure }
}

/// Perform one bounded, literal host Cargo-vendor acquisition into caller-owned staging.
///
/// `cargo_home` is an explicit cache capability, never read from an application
/// manifest. A fixed `/usr/bin/env` applies that one assignment without a shell.
/// This helper does not publish. Use inside [`provision_with`] for transactions.
///
/// Runs `cargo vendor --locked` (adding `--offline` when selected) with
/// bounded supervision and output, then binds the returned source tables to
/// the locked graph. An empty external graph yields the standard
/// crates.io-only configuration instead of Cargo's empty output.
///
/// # Errors
///
/// Returns [`Error::Cancelled`] on cancellation, [`Error::Process`] for
/// bounded process failures, [`Error::VendoringStale`] on lock drift, and
/// [`Error::VendoringUnavailable`] or [`Error::Io`] for an unsafe
/// executable, destination, or source table.
pub fn populate(
    project: &Path,
    destination: &Path,
    options: &ProvisionOptions,
    cargo_home: Option<&Path>,
    cancellation: &CancellationToken,
) -> Result<String> {
    control(cancellation)?;
    let project = Dir::open(project)?;
    let graph = LockedGraph::read(&project, cancellation)?;
    let cargo = host_cargo(&project.display, options)?;
    let destination = absolute(destination)?;
    let parent = destination
        .parent()
        .ok_or_else(|| unavailable(&destination, "vendor destination has no parent"))?;
    let parent = Dir::open(parent)?;
    let name = destination
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| unavailable(&destination, "unsafe vendor destination"))?;
    if parent.exists(name)? {
        parent.child(name)?;
    }
    let mut arguments = vec!["vendor".into(), "--locked".into()];
    if options.offline {
        arguments.push("--offline".into());
    }
    arguments.push(destination.to_string_lossy().into_owned());
    let command = if let Some(home) = cargo_home {
        let home = Dir::open(home)?.display;
        let mut with_env = vec![
            format!("CARGO_HOME={}", home.display()),
            cargo.to_string_lossy().into_owned(),
        ];
        with_env.extend(arguments);
        CommandSpec::new("/usr/bin/env", with_env)
    } else {
        CommandSpec::new(cargo.to_string_lossy(), arguments)
    }
    .in_directory(&project.display);
    let policy = SupervisionPolicy {
        idle_timeout: options
            .timeout
            .min(Duration::from_secs(graph.limits.timeout_secs)),
        attempt_timeout: Some(
            options
                .timeout
                .min(Duration::from_secs(graph.limits.timeout_secs)),
        ),
        detect_loops: false,
        max_retries: 0,
        max_output_bytes: graph.limits.max_output_bytes,
    };
    let output = run_supervised_observed(&policy, &command, cancellation, &mut |_, _| Ok(()))
        .map_err(process_error)?;
    control(cancellation)?;
    graph.unchanged(&project, cancellation)?;
    let text = String::from_utf8(output.stdout)
        .map_err(|_| unavailable(&project.display, "Cargo-vendor stdout is not UTF-8"))?;
    // Cargo emits no source tables when the locked graph has no external packages.
    let text = if !graph.external() && text.trim().is_empty() {
        crate::vendoring::offline_cargo_config(&destination.to_string_lossy())
    } else {
        text
    };
    resolver::bind(&resolver::parse(&text, &graph.limits)?, &graph, false)?;
    Ok(text)
}

/// Explicit host Cargo provisioning, with no retry or offline/online fallback.
///
/// Directory-export transaction entry point: acquires via
/// [`populate`] into private staging, validates the candidate against the
/// locked graph, rechecks the lock, and publishes under
/// `<project>/.kvist/vendor-operation.lock` to `.kvist/vendored` (or
/// `options.vendored_dir`). Complete matching material is reused without
/// acquisition. For native cache preparation use
/// [`cache::provision`] instead.
///
/// # Errors
///
/// Returns [`Error::Cancelled`] on cancellation,
/// [`Error::OperationLocked`] when a vendor operation is held,
/// [`Error::VendoringStale`] on lock drift,
/// [`Error::VendoringIncomplete`] for a candidate that fails catalogue
/// validation, [`Error::Publication`] when multi-file publication is
/// interrupted, and [`Error::VendoringUnavailable`], [`Error::Process`], or
/// [`Error::Io`] for unsafe or unreadable state.
pub fn provision(
    project: &Path,
    options: ProvisionOptions,
    cancellation: &CancellationToken,
) -> Result<VendoringReport> {
    control(cancellation)?;
    let project = absolute(project)?;
    host_cargo(&project, &options)?;
    provision_with(
        &project,
        options.vendored_dir.as_deref(),
        cancellation,
        options.force,
        |stage| populate(&project, stage, &options, None, cancellation),
    )
}

struct Operation<'a> {
    state: &'a Dir,
    file: File,
    identity: Identity,
}
impl<'a> Operation<'a> {
    fn acquire(state: &'a Dir) -> Result<Self> {
        let mut file = state.exclusive(OPERATION_LOCK)?;
        file.write_all(b"exclusive vendor operation; never steal a stale lock\n")
            .map_err(|e| {
                io_error(
                    "write operation lock",
                    &state.display.join(OPERATION_LOCK),
                    e,
                )
            })?;
        file.sync_all().map_err(|e| {
            io_error(
                "synchronize operation lock",
                &state.display.join(OPERATION_LOCK),
                e,
            )
        })?;
        state.sync()?;
        let identity = Identity::of(&file, &state.display.join(OPERATION_LOCK))?;
        Ok(Self {
            state,
            file,
            identity,
        })
    }
    fn intact(&self) -> Result<()> {
        self.state.still_at_path()?;
        let file = self.state.regular(OPERATION_LOCK, u64::MAX)?;
        if Identity::of(&file, &self.state.display.join(OPERATION_LOCK))? != self.identity
            || Identity::of(&self.file, &self.state.display.join(OPERATION_LOCK))? != self.identity
        {
            return Err(unavailable(
                &self.state.display,
                "operation lock changed during acquisition",
            ));
        }
        Ok(())
    }
}
impl Drop for Operation<'_> {
    fn drop(&mut self) {
        if self.intact().is_ok() {
            let _ = std::fs::remove_file(self.state.path().join(OPERATION_LOCK));
            let _ = self.state.sync();
        }
    }
}

/// Transaction around a caller-owned once-only acquisition backend.
///
/// Complete matching material is reused without writes or callback invocation.
/// Empty external graphs publish standard empty state without acquisition.
/// Partial publication retains
/// an explicit `.kvist/vendor-publication` fence and owned old/new material.
///
/// The `populate` callback receives only the private staged vendor path and
/// returns Cargo's source-replacement TOML. Concurrent writers are excluded
/// by `<project>/.kvist/vendor-operation.lock`; publication is not a
/// multi-file atomic transaction, so intermediate states fail readiness
/// rather than appearing complete.
///
/// # Errors
///
/// Returns [`Error::Cancelled`] on cancellation,
/// [`Error::OperationLocked`] when a vendor operation is held,
/// [`Error::VendoringStale`] on lock drift,
/// [`Error::VendoringIncomplete`] for a candidate that fails catalogue
/// validation, [`Error::Publication`] when multi-file publication is
/// interrupted, and [`Error::VendoringUnavailable`] or [`Error::Io`] for
/// unsafe or unreadable state. Callback failures propagate unchanged.
pub fn provision_with(
    project: &Path,
    destination: Option<&Path>,
    cancellation: &CancellationToken,
    force: bool,
    populate: impl FnOnce(&Path) -> Result<String>,
) -> Result<VendoringReport> {
    control(cancellation)?;
    let project = Dir::open(project)?;
    let graph = LockedGraph::read(&project, cancellation)?;
    let default = project
        .display
        .join(".kvist")
        .join(DEFAULT_VENDORED_DIRNAME);
    let vendor = match destination {
        Some(path) => absolute(path)?,
        None => default.clone(),
    };
    if vendor == project.display
        || project.display.starts_with(&vendor)
        || vendor == project.display.join(".kvist")
        || (vendor.starts_with(project.display.join(".kvist")) && vendor != default)
    {
        return Err(unavailable(
            &vendor,
            "vendor destination must not replace the project or state directory",
        ));
    }
    let mut has_manifest = false;
    if project.exists(".kvist")? {
        let state = project.child(".kvist")?;
        state_clear(&state)?;
        if state.exists(OPERATION_LOCK)? {
            return Err(Error::OperationLocked {
                path: state.display.join(OPERATION_LOCK),
            });
        }
        has_manifest = state.exists(VENDOR_MANIFEST_FILENAME)?;
    }
    if has_manifest && !force {
        match check_at(&project, &graph, &vendor, cancellation, true) {
            Ok(report) => return Ok(report),
            Err(Error::Cancelled) => return Err(Error::Cancelled),
            Err(Error::OperationLocked { path }) => return Err(Error::OperationLocked { path }),
            Err(Error::Io {
                operation,
                path,
                source,
            }) if source.kind() != std::io::ErrorKind::NotFound => {
                return Err(Error::Io {
                    operation,
                    path,
                    source,
                });
            }
            Err(_) => (),
        }
    }
    let state = project.ensure_child(".kvist")?;
    state_clear(&state)?;
    let operation = Operation::acquire(&state)?;
    graph.unchanged(&project, cancellation)?;
    if !force
        && state.exists(VENDOR_MANIFEST_FILENAME)?
        && let Ok(report) = check_at(&project, &graph, &vendor, cancellation, false)
    {
        return Ok(report);
    }
    let parent_path = vendor
        .parent()
        .ok_or_else(|| unavailable(&vendor, "vendor destination has no parent"))?;
    let parent = Dir::open(parent_path)?;
    let name = vendor
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| unavailable(&vendor, "invalid vendor name"))?;
    let previous = if parent.exists(name)? {
        let directory = parent.child(name)?;
        directory.lock(false)?;
        Some(directory)
    } else {
        None
    };
    let staging = tempfile::Builder::new()
        .prefix(".vendor-stage-")
        .tempdir_in(parent.path())
        .map_err(|e| io_error("create private vendoring stage", &parent.display, e))?;
    let stage_name = staging
        .path()
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| unavailable(&parent.display, "invalid private stage name"))?;
    let stage = parent.child(stage_name)?;
    let target = stage.display.join("vendor");
    let source_config = if graph.external() {
        populate(&target)?
    } else {
        std::fs::create_dir(stage.path().join("vendor"))
            .map_err(|e| io_error("create empty vendor stage", &target, e))?;
        crate::vendoring::offline_cargo_config(VENDOR_SANDBOX_MOUNT)
    };
    control(cancellation)?;
    if stage.entries(1)? != ["vendor"] {
        return Err(unavailable(
            &stage.display,
            "acquisition wrote outside its vendor target",
        ));
    }
    let config = resolver::retarget(&source_config, VENDOR_SANDBOX_MOUNT, &graph.limits)?;
    resolver::bind(&resolver::parse(&config, &graph.limits)?, &graph, true)?;
    let candidate = stage.child("vendor")?;
    candidate.lock(false)?;
    integrity::catalogue(&graph, &candidate, cancellation)?;
    graph.unchanged(&project, cancellation)?;
    operation.intact()?;
    // Preflight safe destinations before the first published byte changes.
    let cargo = state.ensure_child(SANDBOX_CARGO_CONFIG_DIRNAME)?;
    if cargo.exists("config.toml")? {
        cargo.regular("config.toml", graph.limits.max_metadata_bytes)?;
    }
    if state.exists(VENDOR_MANIFEST_FILENAME)? {
        state.regular(VENDOR_MANIFEST_FILENAME, graph.limits.max_metadata_bytes)?;
    }
    let manifest = VendorManifest {
        schema_version: VENDOR_SCHEMA_VERSION,
        lockfile_digest: graph.digest.clone(),
    };
    let manifest = serde_json::to_vec_pretty(&manifest)
        .map_err(|_| unavailable(&project.display, "cannot serialize vendoring manifest"))?;
    // Synchronize every staged file and directory before publishing renames.
    if manifest.len() as u64 > graph.limits.max_metadata_bytes
        || config.len() as u64 > graph.limits.max_metadata_bytes
    {
        return Err(unavailable(
            &project.display,
            "generated vendor metadata exceeds configured limit",
        ));
    }
    integrity::validate_tree(&candidate, &graph.limits, cancellation, true)?;
    control(cancellation)?;
    graph.unchanged(&project, cancellation)?;
    let published = std::cell::Cell::new(false);
    let result = Publication {
        stage: &stage,
        parent: &parent,
        name,
        state: &state,
        cancellation,
        limits: &graph.limits,
    }
    .commit(
        || {
            graph.unchanged(&project, cancellation)?;
            if !published.get()
                && let Some(previous) = &previous
            {
                previous.still_at_path()?;
            }
            operation.intact()
        },
        || {
            published.set(true);
            graph.unchanged(&project, cancellation)?;
            cargo.atomic("config.toml", config.as_bytes())?;
            control(cancellation)?;
            graph.unchanged(&project, cancellation)?;
            state.atomic(VENDOR_MANIFEST_FILENAME, &manifest)?;
            control(cancellation)?;
            graph.unchanged(&project, cancellation)?;
            operation.intact()?;
            Ok(())
        },
    );
    if let Err(error) = result {
        if matches!(error, Error::Publication { .. }) {
            let _ = staging.keep();
        }
        return Err(error);
    }
    let mut report = graph.report(&vendor);
    report.vendored_dir = vendor.to_string_lossy().into_owned();
    Ok(report)
}
