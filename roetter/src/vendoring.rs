//! Extracted maerg catalogue/report/manifest API.
//!
//! Name/version observations deliberately retain their cheap legacy semantics.
//! Use [`crate::rust`] for coherent locked metadata readiness.

use crate::{
    Error, Result, VendorLimits,
    fs::{Dir, segment},
    unavailable,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

/// Vendoring manifest schema version.
pub const VENDOR_SCHEMA_VERSION: u32 = 1;
/// Lockfile name enforced by Rust vendoring.
pub const CARGO_LOCK_FILENAME: &str = "Cargo.lock";
/// Manifest name under `.kvist`.
pub const VENDOR_MANIFEST_FILENAME: &str = "vendor.json";
/// Default registry directory under `.kvist`.
pub const DEFAULT_VENDORED_DIRNAME: &str = "vendored";
/// Directory containing generated sandbox Cargo configuration.
pub const SANDBOX_CARGO_CONFIG_DIRNAME: &str = "sandbox-cargo";
/// Fixed maerg sandbox registry destination.
pub const VENDOR_SANDBOX_MOUNT: &str = "/workspace/vendored";
/// Fixed maerg sandbox Cargo configuration destination.
pub const SANDBOX_CARGO_CONFIG_MOUNT: &str = "/workspace/.cargo";

/// The origin of a locked package.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LockSource {
    /// Registry dependency.
    Registry,
    /// Immutable Git dependency.
    Git,
    /// Project path or workspace dependency.
    Path,
}
impl LockSource {
    /// Whether this source requires durable external material.
    pub fn needs_durable_source(&self) -> bool {
        matches!(self, Self::Registry | Self::Git)
    }
    fn parse(raw: Option<&str>) -> Self {
        match raw {
            Some(value) if value.starts_with("git+") => Self::Git,
            Some(_) => Self::Registry,
            None => Self::Path,
        }
    }
}

/// A name/version catalogue entry from Cargo.lock.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LockPackage {
    /// Package name.
    pub name: String,
    /// Locked version.
    pub version: String,
    /// Package origin class, not exact provenance.
    pub source: LockSource,
}
#[derive(Deserialize)]
struct CargoLockFile {
    #[serde(default)]
    package: Vec<RawLockPackage>,
}
#[derive(Deserialize)]
struct RawLockPackage {
    name: String,
    version: String,
    source: Option<String>,
}

/// Parse the cheap catalogue; unknown keys and absent packages retain legacy semantics.
/// Parse diagnostics never include untrusted TOML snippets.
///
/// This is a name/version observation only: it does not validate checksums,
/// source identities, or package contents. Use [`crate::rust`] for coherent
/// locked metadata readiness.
///
/// # Errors
///
/// Returns a bounded diagnostic string when the input exceeds the default
/// size or package limits, is not valid TOML, or contains unsafe package
/// identities.
pub fn parse_cargo_lock(contents: &str) -> std::result::Result<Vec<LockPackage>, String> {
    parse_lock(contents, &VendorLimits::default())
}

fn parse_lock(
    contents: &str,
    limits: &VendorLimits,
) -> std::result::Result<Vec<LockPackage>, String> {
    if contents.len() as u64 > limits.max_lockfile_bytes {
        return Err("Cargo.lock exceeds size limit".into());
    }
    let lock: CargoLockFile = toml::from_str(contents).map_err(|_| "cannot parse Cargo.lock")?;
    if lock.package.len() > limits.max_packages {
        return Err("Cargo.lock exceeds package limit".into());
    }
    lock.package
        .into_iter()
        .map(|raw| {
            if !segment(&raw.name) || !segment(&raw.version) {
                return Err("unsafe package identity in Cargo.lock".into());
            }
            Ok(LockPackage {
                name: raw.name,
                version: raw.version,
                source: LockSource::parse(raw.source.as_deref()),
            })
        })
        .collect()
}

/// SHA-256 identity of exact lock bytes, with a readable prefix.
///
/// ```
/// let digest = roetter::vendoring::lockfile_digest(b"version = 4\n");
/// assert!(digest.starts_with("sha256:"));
/// assert_eq!(digest.len(), "sha256:".len() + 64);
/// ```
pub fn lockfile_digest(contents: &[u8]) -> String {
    format!("sha256:{}", hex::encode(Sha256::digest(contents)))
}

fn lock(project: &Path, limits: &VendorLimits) -> Result<Vec<u8>> {
    Dir::open(project)?
        .read(CARGO_LOCK_FILENAME, limits.max_lockfile_bytes)
        .map(|(bytes, _)| bytes)
}

fn packages(project: &Path, bytes: &[u8], limits: &VendorLimits) -> Result<Vec<LockPackage>> {
    let text =
        std::str::from_utf8(bytes).map_err(|_| unavailable(project, "Cargo.lock is not UTF-8"))?;
    parse_lock(text, limits).map_err(|reason| Error::VendoringUnavailable {
        path: project.to_string_lossy().into_owned(),
        reason,
    })
}

fn package_fields(
    directory: &Dir,
    limits: &VendorLimits,
) -> Result<(Option<String>, Option<String>)> {
    let name = if directory.exists("Cargo.toml")? {
        "Cargo.toml"
    } else if directory.exists("Cargo.toml.orig")? {
        "Cargo.toml.orig"
    } else {
        return Ok((None, None));
    };
    let (bytes, _) = directory.read(name, limits.max_metadata_bytes)?;
    let text = std::str::from_utf8(&bytes)
        .map_err(|_| unavailable(&directory.display, "package manifest is not UTF-8"))?;
    let field = |key| {
        let prefix = format!("{key} = \"");
        text.lines().find_map(|line| {
            let line = line.trim();
            line.strip_prefix(&prefix)
                .map(|value| value.trim_end_matches('"').to_owned())
        })
    };
    Ok((field("name"), field("version")))
}

fn durable_source_present(
    vendor: Option<&Dir>,
    pkg: &LockPackage,
    limits: &VendorLimits,
) -> Result<bool> {
    let Some(vendor) = vendor else {
        return Ok(false);
    };
    if vendor.exists(&pkg.name)? {
        let flat = vendor.child(&pkg.name)?;
        if package_fields(&flat, limits)?.1.as_deref() == Some(pkg.version.as_str()) {
            return Ok(true);
        }
    }
    let numbered = format!("{}-{}", pkg.name, pkg.version);
    if vendor.exists(&numbered)? {
        vendor.child(&numbered)?;
        return Ok(true);
    }
    Ok(false)
}

/// Cheap catalogue report. `ready` does not imply full file integrity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VendoringReport {
    /// Project directory observed.
    pub project_root: String,
    /// Lock path observed.
    pub lockfile_path: String,
    /// Digest of exact lock bytes.
    pub lockfile_digest: String,
    /// Registry directory observed.
    pub vendored_dir: String,
    /// Registry dependency count.
    pub registry_dependencies: usize,
    /// Git dependency count.
    pub git_dependencies: usize,
    /// Local dependency count.
    pub path_dependencies: usize,
    /// Missing entries, formatted as name-version.
    pub missing_dependencies: Vec<String>,
}
impl std::fmt::Display for VendoringReport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        writeln!(f, "offline vendoring ready for {}", self.project_root)?;
        writeln!(f, "  registry dependencies: {}", self.registry_dependencies)?;
        writeln!(f, "  git dependencies: {}", self.git_dependencies)?;
        writeln!(f, "  path dependencies: {}", self.path_dependencies)?;
        writeln!(f, "  vendored registry: {}", self.vendored_dir)
    }
}
impl VendoringReport {
    /// Whether every required catalogue entry was observed.
    ///
    /// Presence alone: a ready report is not content integrity, immutable
    /// readiness, or source provenance attestation.
    pub fn ready(&self) -> bool {
        self.missing_dependencies.is_empty()
    }
    /// Non-secret missing-name summary.
    pub fn missing_human_readable(&self) -> String {
        self.missing_dependencies.join(", ")
    }
    /// Refuse an incomplete catalogue.
    ///
    /// # Errors
    ///
    /// Returns [`Error::VendoringIncomplete`] when
    /// [`VendoringReport::missing_dependencies`] is non-empty.
    pub fn enforce(&self) -> Result<()> {
        if self.ready() {
            return Ok(());
        }
        Err(Error::VendoringIncomplete {
            path: self.project_root.clone(),
            count: self.missing_dependencies.len(),
            missing: self.missing_human_readable(),
        })
    }
}

/// Observe exact name/version presence with the legacy flat/numbered layouts.
/// This helper is not full integrity validation.
///
/// Reads project vendor policy, parses the bounded `Cargo.lock`, and
/// reports which durable (registry/Git) packages are present under
/// `vendored_dir`. An absent registry is an incomplete catalogue, not a
/// success.
///
/// # Errors
///
/// Returns [`Error::VendoringUnavailable`] or [`Error::Io`] for unsafe,
/// malformed, or unreadable lock, policy, or vendor state.
pub fn enforce_offline_readiness(
    project_root: &Path,
    vendored_dir: &Path,
) -> Result<VendoringReport> {
    let limits = VendorLimits::load(project_root)?;
    let contents = lock(project_root, &limits)?;
    let packages = packages(project_root, &contents, &limits)?;
    let parent = vendored_dir
        .parent()
        .ok_or_else(|| unavailable(vendored_dir, "registry has no parent"))?;
    let vendor = match std::fs::symlink_metadata(vendored_dir) {
        Ok(_) => Some(Dir::open(vendored_dir)?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            // No material is an incomplete catalogue, not a parse or I/O success.
            let _ = parent;
            None
        }
        Err(e) => return Err(crate::fs::io_error("inspect catalogue", vendored_dir, e)),
    };
    let mut report = VendoringReport {
        project_root: project_root.to_string_lossy().into_owned(),
        lockfile_path: project_root
            .join(CARGO_LOCK_FILENAME)
            .to_string_lossy()
            .into_owned(),
        lockfile_digest: lockfile_digest(&contents),
        vendored_dir: vendored_dir.to_string_lossy().into_owned(),
        registry_dependencies: 0,
        git_dependencies: 0,
        path_dependencies: 0,
        missing_dependencies: vec![],
    };
    for package in packages {
        match package.source {
            LockSource::Registry => report.registry_dependencies += 1,
            LockSource::Git => report.git_dependencies += 1,
            LockSource::Path => report.path_dependencies += 1,
        }
        if package.source.needs_durable_source()
            && !durable_source_present(vendor.as_ref(), &package, &limits)?
        {
            report
                .missing_dependencies
                .push(format!("{}-{}", package.name, package.version));
        }
    }
    Ok(report)
}

/// Find stale name/version catalogue directories, retaining legacy observation semantics.
///
/// # Errors
///
/// Returns [`Error::VendoringUnavailable`] or [`Error::Io`] for unsafe,
/// malformed, or unreadable lock, policy, or vendor state, including a
/// catalogue entry that is a symbolic link.
pub fn find_stale_vendored_packages(
    project_root: &Path,
    vendored_dir: &Path,
) -> Result<Vec<String>> {
    let limits = VendorLimits::load(project_root)?;
    let contents = lock(project_root, &limits)?;
    let expected: std::collections::HashSet<_> = packages(project_root, &contents, &limits)?
        .into_iter()
        .filter(|pkg| pkg.source.needs_durable_source())
        .map(|pkg| (pkg.name, pkg.version))
        .collect();
    let vendor = Dir::open(vendored_dir)?;
    let mut stale = Vec::new();
    for name in vendor.entries(limits.max_packages)? {
        let metadata = std::fs::symlink_metadata(vendor.path().join(&name)).map_err(|e| {
            crate::fs::io_error("inspect catalogue entry", &vendor.display.join(&name), e)
        })?;
        if metadata.file_type().is_symlink() {
            return Err(unavailable(vendored_dir, "catalogue contains link"));
        }
        if !metadata.is_dir() {
            continue;
        }
        let entry = vendor.child(&name)?;
        let fallback = name
            .rsplit_once('-')
            .filter(|(_, version)| version.chars().next().is_some_and(|c| c.is_ascii_digit()));
        let (pkg_name, version) = package_fields(&entry, &limits)?;
        if let Some(version) = version {
            let pkg_name = pkg_name
                .unwrap_or_else(|| fallback.map(|(pkg, _)| pkg).unwrap_or(&name).to_owned());
            if !expected.contains(&(pkg_name, version)) {
                stale.push(name);
            }
        } else if let Some((pkg_name, version)) = fallback
            && !expected.contains(&(pkg_name.to_owned(), version.to_owned()))
        {
            stale.push(name);
        }
    }
    Ok(stale)
}

/// Explicitly remove named stale catalogue directories; traversal and links are refused.
///
/// Holds an exclusive lock on `vendored_dir` while validating each named
/// entry against `limits` before removal. Returns the number of directories
/// actually removed.
///
/// # Errors
///
/// Returns [`Error::InUse`] when the vendor directory is held,
/// [`Error::VendoringUnavailable`] for an unsafe package name or tree, and
/// [`Error::Io`] for filesystem failures.
pub fn remove_stale_vendored_packages(
    vendored_dir: &Path,
    stale_packages: &[String],
    limits: &VendorLimits,
) -> Result<usize> {
    let vendor = Dir::open(vendored_dir)?;
    vendor.lock(false)?;
    let mut removed = 0;
    for package in stale_packages {
        if !segment(package) {
            return Err(unavailable(vendored_dir, "unsafe stale package name"));
        }
        if vendor.exists(package)? {
            let entry = vendor.child(package)?;
            crate::integrity::validate_tree(&entry, limits, &sav::CancellationToken::new(), false)?;
            std::fs::remove_dir_all(vendor.path().join(package)).map_err(|e| {
                crate::fs::io_error(
                    "remove stale vendored package",
                    &vendor.display.join(package),
                    e,
                )
            })?;
            removed += 1;
        }
    }
    vendor.sync()?;
    Ok(removed)
}

/// Minimal versioned publication receipt, not a package-file inventory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VendorManifest {
    /// Independent schema version.
    pub schema_version: u32,
    /// Exact locked graph digest.
    pub lockfile_digest: String,
}
impl VendorManifest {
    /// Default project manifest path.
    pub fn path_in(project_dir: &Path) -> PathBuf {
        project_dir.join(".kvist").join(VENDOR_MANIFEST_FILENAME)
    }
    /// Load a bounded regular manifest, or return None when absent.
    ///
    /// # Errors
    ///
    /// Returns [`Error::VendoringUnavailable`] or [`Error::Io`] for a
    /// malformed manifest, invalid project policy, or unreadable state.
    pub fn load(project_dir: &Path) -> Result<Option<Self>> {
        let project = Dir::open(project_dir)?;
        if !project.exists(".kvist")? {
            return Ok(None);
        }
        let state = project.child(".kvist")?;
        if !state.exists(VENDOR_MANIFEST_FILENAME)? {
            return Ok(None);
        }
        let (bytes, _) = state.read(
            VENDOR_MANIFEST_FILENAME,
            VendorLimits::load(project_dir)?.max_metadata_bytes,
        )?;
        serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|_| unavailable(project_dir, "cannot parse vendoring manifest"))
    }
    /// Atomically persist this manifest with file/directory synchronization.
    ///
    /// # Errors
    ///
    /// Returns [`Error::VendoringUnavailable`] when the serialized receipt
    /// exceeds the configured metadata limit, and [`Error::Io`] for
    /// filesystem failures.
    pub fn save(&self, project_dir: &Path) -> Result<()> {
        let state = Dir::open(project_dir)?.ensure_child(".kvist")?;
        let bytes = serde_json::to_vec_pretty(self)
            .map_err(|_| unavailable(project_dir, "cannot serialize vendoring manifest"))?;
        if bytes.len() as u64 > VendorLimits::load(project_dir)?.max_metadata_bytes {
            return Err(unavailable(
                project_dir,
                "vendor receipt exceeds configured metadata limit",
            ));
        }
        state.atomic(VENDOR_MANIFEST_FILENAME, &bytes)
    }
    /// Digest of current bounded regular lock bytes.
    ///
    /// # Errors
    ///
    /// Returns [`Error::VendoringUnavailable`] or [`Error::Io`] when the
    /// lockfile is absent, unsafe, or exceeds the configured size limit.
    pub fn current_digest(project_dir: &Path) -> Result<String> {
        Ok(lockfile_digest(&lock(
            project_dir,
            &VendorLimits::load(project_dir)?,
        )?))
    }
    /// Default registry derived from this checkout, never the recorded producer path.
    pub fn vendored_registry(&self, project_dir: &Path) -> PathBuf {
        project_dir.join(".kvist").join(DEFAULT_VENDORED_DIRNAME)
    }
    /// Default resolver directory derived from this checkout.
    pub fn sandbox_cargo_dir(&self, project_dir: &Path) -> PathBuf {
        project_dir
            .join(".kvist")
            .join(SANDBOX_CARGO_CONFIG_DIRNAME)
    }
    /// Recompute the cheap catalogue report.
    ///
    /// # Errors
    ///
    /// Propagates the errors of [`enforce_offline_readiness`].
    pub fn report(&self, project_dir: &Path) -> Result<VendoringReport> {
        enforce_offline_readiness(project_dir, &self.vendored_registry(project_dir))
    }
    /// Enforce the expected lock binding and coherent current managed readiness.
    ///
    /// Recomputes the lock digest, requires it to match this manifest, then
    /// runs [`crate::rust::check`] and enforces its report.
    ///
    /// # Errors
    ///
    /// Returns [`Error::VendoringStale`] when the current lock digest
    /// differs, [`Error::VendoringIncomplete`] for missing locked packages,
    /// and propagates [`crate::rust::check`] errors.
    pub fn assert_ready(&self, project_dir: &Path) -> Result<VendoringReport> {
        let current = Self::current_digest(project_dir)?;
        if current != self.lockfile_digest {
            return Err(Error::VendoringStale {
                path: project_dir.to_string_lossy().into_owned(),
                current,
                expected: self.lockfile_digest.clone(),
            });
        }
        let report = crate::rust::check(project_dir, &sav::CancellationToken::new())?;
        report.enforce()?;
        Ok(report)
    }
}

/// Legacy crates.io-only resolver renderer. Full consumers must gate it structurally.
///
/// Renders a `[source.crates-io]` replacement pointing at `directory`.
/// The caller is responsible for validating that the directory is a safe,
/// bounded destination; use [`crate::rust::resolver_config`] for validated
/// retargeting of generated source tables.
///
/// ```
/// let config = roetter::vendoring::offline_cargo_config("/workspace/vendored");
/// assert!(config.contains("[source.crates-io]"));
/// assert!(config.contains("directory = \"/workspace/vendored\""));
/// ```
pub fn offline_cargo_config(directory: &str) -> String {
    format!(
        "# Managed by `kvist vendor` (ADR-0011). Do not edit by hand.\n\
        [source.crates-io]\nreplace-with = \"vendored-sources\"\n\n\
        [source.vendored-sources]\ndirectory = \"{directory}\"\n"
    )
}
