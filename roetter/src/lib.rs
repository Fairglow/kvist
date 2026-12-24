//! Locked dependency mechanics for Rust projects. Acquisition authority
//! belongs to the caller: this library never grants sandbox access, and a
//! catalogue observation or receipt never substitutes for an operator-selected
//! cache root or a current readiness check.
//!
//! Typical workflow:
//!
//! 1. Select operator-authorized locations first: [`state_root`] for Kvist
//!    state, [`rust::cache::home`] for the native Cargo home.
//! 2. Observe or admit readiness without acquiring: [`rust::cache::view`],
//!    [`rust::cache::sources`], [`rust::cache::admit`], or the directory-export
//!    [`rust::check`] family.
//! 3. Request provisioning separately when locked material is missing:
//!    [`rust::cache::provision`] or [`rust::provision`].
//!
//! A catalogue result does not itself grant sandbox access; sandbox authority
//! remains with Galla.
//!
//! ```
//! use std::path::Path;
//! let scope = roetter::state_root(Some(Path::new("/work/project"))).unwrap();
//! assert_eq!(scope.cache, Path::new("/work/project/.kvist"));
//! assert_eq!(scope.state, Path::new("/work/project/.kvist"));
//! ```
#![forbid(unsafe_code)]
#![deny(missing_docs)]

use std::{io, path::PathBuf};

mod fs;
mod integrity;
mod limits;
mod publication;
mod resolver;
/// Advisory document review evidence bound to exact document digests.
pub mod review;
/// Locked Rust readiness checks and explicitly authorized acquisition.
pub mod rust;
/// Cheap catalogue, report, and manifest API for vendored dependencies.
pub mod vendoring;

pub use fs::{StateScope, state_root};
pub use limits::VendorLimits;
pub use rust::cache::{cache_operation_lock, cache_receipt};

/// Shared dependency failure domains, without captured subprocess payloads.
///
/// Distinguishes absent, unsafe, stale, or unsupported dependency state
/// ([`Error::VendoringUnavailable`], [`Error::VendoringIncomplete`],
/// [`Error::VendoringStale`], [`Error::UnsupportedCacheSource`]) from
/// sanitized native Cargo failures ([`Error::NativeCargo`],
/// [`Error::Process`]), cooperative cancellation ([`Error::Cancelled`]),
/// occupied operation locks ([`Error::OperationLocked`],
/// [`Error::InUse`]), and interrupted multi-file publication
/// ([`Error::Publication`]). Unknown exits, timeouts, I/O errors, and lock
/// failures are never reclassified as missing sources.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// Dependency state is absent, unsafe, malformed or unsupported.
    #[error("vendoring unavailable for `{path}`: {reason}")]
    VendoringUnavailable {
        /// Path whose state was rejected.
        path: String,
        /// Bounded, payload-free explanation of the rejection.
        reason: String,
    },
    /// Required packages are absent.
    #[error("vendoring incomplete for `{path}`: {count} missing ({missing})")]
    VendoringIncomplete {
        /// Path whose locked material is incomplete.
        path: String,
        /// Number of missing locked packages.
        count: usize,
        /// Comma-separated `name-version` entries for the missing packages.
        missing: String,
    },
    /// The observed lock no longer matches.
    #[error("vendoring stale for `{path}`: {current}, expected {expected}")]
    VendoringStale {
        /// Path whose lockfile changed during the operation.
        path: String,
        /// Digest of the lockfile currently on disk.
        current: String,
        /// Digest the operation started from.
        expected: String,
    },
    /// Native source identity needs Cargo validation rather than catalogue inference.
    #[error("native Cargo cache source mapping unsupported at `{path}`: {reason}")]
    UnsupportedCacheSource {
        /// Path whose source identity could not be established cheaply.
        path: PathBuf,
        /// Bounded, payload-free explanation of the fallback requirement.
        reason: &'static str,
    },
    /// Sanitized native Cargo failure with actionable, payload-free guidance.
    #[error("native Cargo {operation} failed ({failure:?}): {diagnostic}")]
    NativeCargo {
        /// Native operation that failed, such as `"offline source validation"`.
        operation: &'static str,
        /// Sanitized process outcome, without captured payload.
        failure: ProcessFailure,
        /// Bounded, payload-free guidance for the operator.
        diagnostic: &'static str,
        /// Safe process status, including signal termination when available.
        status: Option<std::process::ExitStatus>,
        /// Independently reported payload exit code when raw status is unavailable.
        exit_code: Option<i32>,
        /// Underlying operating-system I/O cause, without captured payload.
        #[source]
        source: Option<io::Error>,
    },
    /// A filesystem operation failed.
    #[error("cannot {operation} `{path}`: {source}")]
    Io {
        /// Filesystem operation that failed.
        operation: &'static str,
        /// Path the operation targeted.
        path: PathBuf,
        /// Underlying operating-system I/O cause.
        #[source]
        source: io::Error,
    },
    /// Cooperative cancellation stopped the operation.
    #[error("dependency operation cancelled")]
    Cancelled,
    /// Another operation owns the project lock; stale locks are never stolen.
    #[error("dependency operation lock occupied at `{path}`; inspect before reconciliation")]
    OperationLocked {
        /// Occupied project operation lock.
        path: PathBuf,
    },
    /// A cooperating reader or publisher owns the vendor directory.
    #[error("vendor directory in use at `{path}`; retry after active tools or publication finish")]
    InUse {
        /// Vendor directory held by a reader or publisher.
        path: PathBuf,
    },
    /// A bounded Cargo process failed. No diagnostic payload is retained.
    #[error("Cargo acquisition failed: {failure:?}")]
    Process {
        /// Sanitized process outcome, without captured payload.
        failure: ProcessFailure,
    },
    /// Multi-file publication failed, and retained material requires inspection.
    #[error(
        "dependency publication interrupted (published={published}); inspect `{recovery}`: {source}"
    )]
    Publication {
        /// Whether the new vendor directory was published before the failure.
        published: bool,
        /// Recovery fence retaining prior material for inspection.
        recovery: PathBuf,
        /// Underlying failure that interrupted publication.
        #[source]
        source: Box<Error>,
    },
}

/// Sanitized process outcomes preserved for frontend adaptation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcessFailure {
    /// The program could not start or its streams failed.
    Io,
    /// Unsuccessful exit.
    Exit,
    /// Wall-clock or idle deadline expired.
    Timeout,
    /// Combined output exceeded its hard limit.
    OutputLimit,
    /// Descendants retained output streams.
    RetainedStreams,
    /// Unexpected supervisor failure.
    Supervision,
}

/// Shared result type.
pub type Result<T> = std::result::Result<T, Error>;

fn unavailable(path: &std::path::Path, reason: &'static str) -> Error {
    Error::VendoringUnavailable {
        path: path.to_string_lossy().into_owned(),
        reason: reason.into(),
    }
}
