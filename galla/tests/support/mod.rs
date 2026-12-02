//! Shared test-lane support for portable and outer-host evidence.
//!
//! SR-REQ-TEST-LANES requires that current-source portable and outer-host
//! evidence be recorded separately, that both results identify the tested
//! source and test revisions, and that stale results never count. This module
//! provides the lane-selection, revision-scoping, and fail-closed helpers the
//! fixtures use to produce that evidence.

use std::path::Path;
use std::process::Command;

use sha2::{Digest, Sha256};

/// The fixed namespace-local marker the runner installs in every sandbox.
pub const MARKER: &str = "/.galla-sandbox";

/// The environment variable that explicitly selects the outer-host lane.
///
/// The outer-host lane runs assertions that genuinely need a fresh sandbox
/// (real enforcement, real Bubblewrap, real namespace isolation). The
/// portable lane never sets this variable; it runs assertions that hold
/// without nested execution. A missing prerequisite in the outer-host lane is
/// a failure of that lane, not a test pass.
#[allow(dead_code)]
pub const OUTER_HOST_LANES: &str = "KVIST_GALLA_OUTER_HOST";

/// Compute the SHA-256 digest of a byte slice, formatted as `sha256:<hex>`.
///
/// This is the shared identity encoding used to tie evidence to the tested
/// source revision. Both the portable lane and the outer-host lane compute
/// this digest from the same runner binary, so a stale result (from a
/// previous revision) produces a different digest and is detectable.
#[allow(dead_code)]
pub fn digest(bytes: &[u8]) -> String {
    format!("sha256:{}", hex::encode(Sha256::digest(bytes)))
}

/// The digest of the running `galla` runner binary, matching what the runner
/// computes from `/proc/self/exe`. This identifies the tested source
/// revision for both lanes.
#[allow(dead_code)]
pub fn runner_digest() -> String {
    digest(&std::fs::read(env!("CARGO_BIN_EXE_galla")).expect("read galla binary"))
}

/// The digest of the test binary itself, identifying the tested test
/// revision. Portable and outer-host evidence must both name the same test
/// revision so that stale results (from a previous test revision) are
/// detectable.
#[allow(dead_code)]
pub fn test_revision() -> String {
    let executable = std::env::current_exe().expect("resolve the test binary");
    galla::probe::file_sha256(&executable).expect("hash the test binary")
}

/// Fail closed when a native trial is explicitly selected but the outer Linux
/// host is absent. SR-REQ-TEST-LANES requires that a missing native
/// prerequisite is a failure of the host lane, not a test pass. This is
/// distinct from a portable assertion that legitimately passes inside Galla's
/// sandbox: the portable suite never calls this helper.
#[allow(dead_code)]
pub fn require_outer_host() {
    assert!(
        !Path::new(MARKER).exists(),
        "native trial requires an outer Linux host; the portable suite runs \
         without nested execution. Select this test with --ignored from an \
         outer host that has the required prerequisites."
    );
}

/// The outcome of a probe attempt, with the status and stderr reported
/// before any attempt to decode stdout.
pub struct ProbeOutcome {
    /// The process exit status.
    pub status: std::process::ExitStatus,
    /// The raw stdout bytes (empty on failure).
    pub stdout: Vec<u8>,
    /// The raw stderr bytes.
    pub stderr: Vec<u8>,
}

impl ProbeOutcome {
    /// Decode stdout as JSON, but only when the probe succeeded. A failed
    /// probe's status and stderr are reported first; stdout is never decoded
    /// as JSON when the probe failed.
    pub fn decode(self) -> serde_json::Value {
        assert!(
            self.status.success(),
            "Galla probe failed ({}): {}",
            self.status,
            String::from_utf8_lossy(&self.stderr)
        );
        serde_json::from_slice(&self.stdout).expect("successful Galla probe must emit JSON")
    }
}

/// Run the probe and return the outcome with status and stderr reported
/// before any attempt to decode stdout. This is the fixture that SR-REQ-TEST-LANES
/// requires: a failed probe's status and stderr are reported before the
/// stdout is decoded.
#[allow(dead_code)]
pub fn probe_outcome() -> ProbeOutcome {
    let output = Command::new(env!("CARGO_BIN_EXE_galla"))
        .arg("--kvist-sandbox-probe-v1")
        .env_clear()
        .output()
        .expect("run Galla probe");
    ProbeOutcome {
        status: output.status,
        stdout: output.stdout,
        stderr: output.stderr,
    }
}

/// Run the probe and decode the successful JSON response. Panics with the
/// status and stderr when the probe fails.
#[allow(dead_code)]
pub fn probe() -> serde_json::Value {
    probe_outcome().decode()
}

/// The current-source portable lane evidence: the runner digest, the test
/// revision, and the lane identifier. This is recorded separately from the
/// outer-host evidence and ties the result to the tested source and test
/// revisions so that stale results do not count.
#[allow(dead_code)]
pub struct PortableEvidence {
    /// The digest of the tested runner binary.
    pub runner_digest: String,
    /// The digest of the tested test binary.
    pub test_revision: String,
    /// The lane identifier: `"portable"`.
    pub lane: &'static str,
}

/// The current-source outer-host lane evidence: the runner digest, the test
/// revision, the lane identifier, and the probe response (which includes the
/// backend digest). This is recorded separately from the portable evidence
/// and ties the result to the tested source and test revisions so that stale
/// results do not count.
#[allow(dead_code)]
pub struct OuterHostEvidence {
    /// The digest of the tested runner binary.
    pub runner_digest: String,
    /// The digest of the tested test binary.
    pub test_revision: String,
    /// The lane identifier: `"outer-host"`.
    pub lane: &'static str,
    /// The probe response, which includes the backend digest.
    pub probe: serde_json::Value,
}

/// Record the current-source portable lane evidence. This is called by
/// portable tests (running inside Galla's sandbox or on an outer host) to
/// produce evidence that identifies the tested source and test revisions.
/// The portable lane does not require a real probe; it records the runner
/// digest and test revision so that stale results are detectable.
#[allow(dead_code)]
pub fn record_portable_evidence() -> PortableEvidence {
    PortableEvidence {
        runner_digest: runner_digest(),
        test_revision: test_revision(),
        lane: "portable",
    }
}

/// Record the current-source outer-host lane evidence. This is called by
/// outer-host tests (explicitly selected with `--ignored` from an outer Linux
/// host) to produce evidence that identifies the tested source and test
/// revisions and the enforcement backend. The outer-host lane requires a
/// successful probe; a failed probe is a failure of the lane, not a test
/// pass.
#[allow(dead_code)]
pub fn record_outer_host_evidence() -> OuterHostEvidence {
    let probe = probe();
    OuterHostEvidence {
        runner_digest: runner_digest(),
        test_revision: test_revision(),
        lane: "outer-host",
        probe,
    }
}

/// Verify that two evidence records identify the same tested source and test
/// revisions. Stale results (from a previous revision) produce a different
/// digest and are rejected.
#[allow(dead_code)]
pub fn verify_same_revision(portable: &PortableEvidence, outer: &OuterHostEvidence) {
    assert_eq!(
        portable.runner_digest, outer.runner_digest,
        "portable and outer-host evidence must identify the same runner revision"
    );
    assert_eq!(
        portable.test_revision, outer.test_revision,
        "portable and outer-host evidence must identify the same test revision"
    );
}

/// The current-source portable session lane evidence: the runner digest, the
/// test revision, and the lane identifier. This is recorded separately from
/// the enforcement evidence and ties the result to the tested source and test
/// revisions so that stale results do not count. Session findings are reported
/// separately from enforcement findings.
#[allow(dead_code)]
pub struct SessionPortableEvidence {
    /// The digest of the tested runner binary.
    pub runner_digest: String,
    /// The digest of the tested test binary.
    pub test_revision: String,
    /// The lane identifier: `"portable-session"`.
    pub lane: &'static str,
}

/// The current-source outer-host session lane evidence: the runner digest,
/// the test revision, the lane identifier, and the probe response. This is
/// recorded separately from the enforcement evidence and ties the result to
/// the tested source and test revisions so that stale results do not count.
/// Session findings are reported separately from enforcement findings.
#[allow(dead_code)]
pub struct SessionOuterHostEvidence {
    /// The digest of the tested runner binary.
    pub runner_digest: String,
    /// The digest of the tested test binary.
    pub test_revision: String,
    /// The lane identifier: `"outer-host-session"`.
    pub lane: &'static str,
    /// The probe response, which includes the backend digest.
    pub probe: serde_json::Value,
}

/// Record the current-source portable session lane evidence. This is called
/// by portable session tests (running inside Galla's sandbox or on an outer
/// host) to produce evidence that identifies the tested source and test
/// revisions. The portable session lane does not require a real probe; it
/// records the runner digest and test revision so that stale results are
/// detectable. Session findings are reported separately from enforcement
/// findings.
#[allow(dead_code)]
pub fn record_portable_session_evidence() -> SessionPortableEvidence {
    SessionPortableEvidence {
        runner_digest: runner_digest(),
        test_revision: test_revision(),
        lane: "portable-session",
    }
}

/// Record the current-source outer-host session lane evidence. This is called
/// by outer-host session tests (explicitly selected with `--ignored` from an
/// outer Linux host) to produce evidence that identifies the tested source
/// and test revisions and the enforcement backend. The outer-host session
/// lane requires a successful probe; a failed probe is a failure of the lane,
/// not a test pass. Session findings are reported separately from enforcement
/// findings.
#[allow(dead_code)]
pub fn record_outer_host_session_evidence() -> SessionOuterHostEvidence {
    let probe = probe();
    SessionOuterHostEvidence {
        runner_digest: runner_digest(),
        test_revision: test_revision(),
        lane: "outer-host-session",
        probe,
    }
}

/// Verify that two session evidence records identify the same tested source
/// and test revisions. Stale results (from a previous revision) produce a
/// different digest and are rejected. Session findings are reported
/// separately from enforcement findings.
#[allow(dead_code)]
pub fn verify_same_session_revision(
    portable: &SessionPortableEvidence,
    outer: &SessionOuterHostEvidence,
) {
    assert_eq!(
        portable.runner_digest, outer.runner_digest,
        "portable-session and outer-host-session evidence must identify the same runner revision"
    );
    assert_eq!(
        portable.test_revision, outer.test_revision,
        "portable-session and outer-host-session evidence must identify the same test revision"
    );
}
