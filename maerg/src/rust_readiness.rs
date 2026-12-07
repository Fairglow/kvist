use std::path::Path;

use crate::{
    KvistError, Result,
    config::SandboxConfig,
    language_vendoring::{self, VendoringEnforcement},
    sandbox::ResolvedCargoToolchain,
    toolchain,
    vendor_command::ProtectedCargoAdmission,
};

pub(crate) enum Readiness {
    NotRequired,
    Ready,
    NeedsOfflineAdmission,
}

pub(crate) fn applies(project: &Path) -> bool {
    project.join("Cargo.lock").is_file()
}

/// Recheck the shared readiness prerequisites immediately before dispatching
/// protected work: the selected Cargo identity, the executable Rust tools, and
/// the root lockfile a locked build is enforced against.
///
/// [`inspect`] reports the same prerequisites for project inspection, so a
/// shared blocker is diagnosed before inference instead of after authoring. A
/// readiness loss that happens later is still classified as
/// [`KvistError::RustVerificationNotReady`] so completed authoring can be
/// retained and verified without inference.
pub(crate) fn require_inputs(project: &Path) -> Result<()> {
    inspect(project)?;
    require_lockfile(project)
}

pub(crate) fn require_lockfile(project: &Path) -> Result<()> {
    if !applies(project) {
        return Err(blocked(KvistError::VendoringUnavailable {
            path: project.to_string_lossy().into_owned(),
            reason: "the required root Cargo.lock is missing or not a file; restore the workspace lockfile before retrying".into(),
        }));
    }
    Ok(())
}

pub(crate) fn inspect(project: &Path) -> Result<Readiness> {
    if !applies(project) {
        return Ok(Readiness::NotRequired);
    }
    quality_toolchain(project)?;
    if language_vendoring::inspect_rust_dependencies(project)
        .map_err(|source| dependency_error(project, source))?
    {
        Ok(Readiness::Ready)
    } else {
        Ok(Readiness::NeedsOfflineAdmission)
    }
}

pub(crate) fn blocked(source: KvistError) -> KvistError {
    KvistError::RustVerificationNotReady {
        source: Box::new(source),
    }
}

fn quality_toolchain(project: &Path) -> Result<ResolvedCargoToolchain> {
    toolchain::resolve_quality_toolchain(project).map_err(blocked)
}

fn dependency_error(project: &Path, source: KvistError) -> KvistError {
    if matches!(source, KvistError::Sav(sav::Error::Cancelled)) {
        return source;
    }
    blocked(KvistError::VendoringUnavailable {
        path: project.to_string_lossy().into_owned(),
        reason: format!(
            "{source}; inspect or provision the locked dependencies with `kvist vendor .`"
        ),
    })
}

pub(crate) fn offline_dependencies(
    project: &Path,
    sandbox: &SandboxConfig,
    scope: ProtectedCargoAdmission<'_>,
    cancellation: &sav::CancellationToken,
) -> Result<VendoringEnforcement> {
    require_lockfile(project)?;
    language_vendoring::enforce_protected_rust(project, sandbox, scope, cancellation)
        .map_err(|source| dependency_error(project, source))
}

pub(crate) fn verification_inputs(
    project: &Path,
    sandbox: &SandboxConfig,
    scope: ProtectedCargoAdmission<'_>,
    cancellation: &sav::CancellationToken,
) -> Result<(ResolvedCargoToolchain, VendoringEnforcement)> {
    require_lockfile(project)?;
    Ok((
        quality_toolchain(project)?,
        offline_dependencies(project, sandbox, scope, cancellation)?,
    ))
}
