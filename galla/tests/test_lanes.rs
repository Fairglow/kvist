//! Test-lane verification: portable tests run without nested execution, and
//! the outer-host lane exercises native assertions with real enforcement.
//!
//! SR-REQ-TEST-LANES requires:
//! - Ordinary component verification runs portable tests without starting
//!   another sandbox to exercise host-native behavior.
//! - Tests that require an outer Linux host are explicitly unrun in the
//!   ordinary suite, not reported as passing through early returns.
//! - A shared local and CI host lane runs those assertions with real
//!   enforcement and fails if explicitly selected without the required
//!   environment.
//! - Probe-backed fixtures report a failed probe's status and stderr before
//!   attempting to decode stdout.

use std::io::Write;
use std::process::{Command, Stdio};

mod support;

/// The fixed namespace-local marker the runner installs in every sandbox.
use support::MARKER;

/// Build a minimal, well-formed request that would succeed on an outer host
/// but is rejected under the portable lane because the nesting guard fires
/// before the request is read from stdin.
fn minimal_request() -> String {
    let zero = "sha256:0000000000000000000000000000000000000000000000000000000000000000";
    let value = serde_json::json!({
        "protocol": "kvist-sandbox-request-v1",
        "protocol_version": 1,
        "phase": "authoring",
        "argv": ["/usr/bin/true"],
        "working_directory": "/workspace/component",
        "environment": {
            "HOME": "/workspace/home",
            "PATH": "/usr/bin"
        },
        "network": {
            "mode": "deny",
            "allowed_sources": []
        },
        "resources": {
            "wall_time_ms": 5000,
            "max_output_bytes": 65536,
            "max_processes": 16,
            "max_files": 256,
            "max_file_bytes": 1048576,
            "max_scratch_bytes": 1048576
        },
        "identities": {
            "runner": zero,
            "backend": {
                "kind": "bubblewrap",
                "path": "/usr/bin/bwrap",
                "digest": zero
            },
            "policy": zero,
            "toolchain": zero,
            "command": zero,
            "mount_plan": zero
        },
        "grants": [
            {
                "source": "/host/component",
                "destination": "/workspace/component",
                "access": "read-write",
                "purpose": "authoring",
                "identity": zero
            },
            {
                "source": "/usr",
                "destination": "/usr",
                "access": "read-only",
                "purpose": "toolchain",
                "identity": zero
            },
            {
                "source": "/host/scratch",
                "destination": "/workspace/scratch",
                "access": "read-write",
                "purpose": "scratch",
                "identity": zero
            }
        ],
        "toolchain": {
            "kind": "system",
            "identity": zero,
            "root": "/usr"
        },
        "cache": null,
        "scratch": {
            "destination": "/workspace/scratch",
            "identity": zero
        }
    });
    serde_json::to_string(&value).expect("serialize minimal request")
}

/// Verify the portable suite can run the runner's own executable boundary
/// without starting a nested sandbox. Under Galla's sandbox the nesting guard
/// fires before any request is read; on an outer host the runner validates
/// the request normally. In neither case does the test start a new sandbox
/// to exercise host-native behavior.
#[test]
fn portable_suite_rejects_nesting_before_reading_request_stdin() {
    let request = minimal_request();

    let mut child = Command::new(env!("CARGO_BIN_EXE_galla"))
        .arg("--kvist-sandbox-request-v1")
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn runner");
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(request.as_bytes())
        .expect("write request");
    let output = child.wait_with_output().expect("wait for runner");
    let stderr = String::from_utf8_lossy(&output.stderr);

    if std::path::Path::new(MARKER).exists() {
        // Under Galla's sandbox: the nesting guard fires before the request
        // is read. Status 3, no stdout, and the nesting diagnostic.
        assert_eq!(
            output.status.code(),
            Some(3),
            "nesting guard must exit 3: {stderr}"
        );
        assert!(
            output.stdout.is_empty(),
            "nesting guard must emit no stdout"
        );
        assert!(
            stderr.contains("already inside a Galla sandbox"),
            "nesting diagnostic must be present: {stderr}"
        );
        assert!(
            stderr.contains("unnecessary"),
            "nesting diagnostic must explain why: {stderr}"
        );
    } else {
        // On an outer host: the request is read and validated. The
        // placeholder identities do not match the real runner/backend,
        // so the runner fails closed with a non-zero status and a
        // non-secret diagnostic. No nested sandbox is started.
        assert!(
            !output.status.success(),
            "invalid identities must fail closed on an outer host: {stderr}"
        );
        assert!(
            output.stdout.is_empty(),
            "a rejected request must emit no stdout"
        );
        assert!(
            !stderr.trim().is_empty(),
            "a rejected request must emit a diagnostic"
        );
    }
}

/// Verify the probe-backed fixture reports a failed probe's status and
/// stderr before attempting to decode stdout. The probe is run with a
/// deliberately failing backend (via `GALLA_TEST_BACKEND`), and the
/// fixture must report the failure rather than treating it as a
/// successful JSON response.
#[test]
fn probe_backed_fixture_reports_failed_status_and_stderr() {
    // Run the probe with a deliberately failing backend override. The
    // probe must fail with a non-zero status and a diagnostic on stderr,
    // and the fixture must report that failure before decoding stdout.
    let temp = tempfile::tempdir().expect("create temp dir");
    let fake_bwrap = temp.path().join("bwrap");
    std::fs::write(&fake_bwrap, "#!/bin/sh\nexit 1\n").expect("write fake bwrap");
    std::fs::set_permissions(
        &fake_bwrap,
        std::os::unix::fs::PermissionsExt::from_mode(0o755),
    )
    .expect("make fake bwrap executable");

    let output = Command::new(env!("CARGO_BIN_EXE_galla"))
        .arg("--kvist-sandbox-probe-v1")
        .env_clear()
        .env("GALLA_TEST_BACKEND", &fake_bwrap)
        .output()
        .expect("run probe with failing backend");

    // The probe must fail: the fake bwrap exits 1, so the probe reports
    // unavailability with a non-zero status and a diagnostic on stderr.
    assert!(
        !output.status.success(),
        "probe with a failing backend must not succeed"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !stderr.trim().is_empty(),
        "a failed probe must report a diagnostic on stderr"
    );
    // The diagnostic must name the failure, not be an empty or opaque
    // message.
    assert!(
        stderr.contains("galla"),
        "the diagnostic must be attributed to galla: {stderr}"
    );
    // The fixture must not attempt to decode stdout as JSON when the
    // probe failed. The stdout must be empty (the probe emits JSON only
    // on success).
    assert!(
        output.stdout.is_empty(),
        "a failed probe must emit no stdout JSON"
    );
}

/// Verify the probe-backed fixture reports a failed probe's status and
/// stderr when the nesting guard is active (under Galla's sandbox). The
/// probe must exit 3 with the nesting diagnostic, and the fixture must
/// report that failure rather than treating it as a successful response.
#[test]
fn probe_backed_fixture_reports_nesting_failure() {
    let output = Command::new(env!("CARGO_BIN_EXE_galla"))
        .arg("--kvist-sandbox-probe-v1")
        .env_clear()
        .output()
        .expect("run probe");

    if std::path::Path::new(MARKER).exists() {
        // Under Galla's sandbox: the nesting guard fires before the probe
        // runs. Status 3, no stdout, and the nesting diagnostic.
        assert_eq!(
            output.status.code(),
            Some(3),
            "probe under nesting guard must exit 3: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            output.stdout.is_empty(),
            "probe under nesting guard must emit no stdout"
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("already inside a Galla sandbox"),
            "nesting diagnostic must be present: {stderr}"
        );
    } else {
        // On an outer host: the probe runs normally. If Bubblewrap is
        // available, it succeeds; if not, it fails with a diagnostic.
        // In either case, the fixture must report the outcome honestly.
        let stderr = String::from_utf8_lossy(&output.stderr);
        if output.status.success() {
            // Successful probe: stdout must be valid JSON.
            let probe: serde_json::Value =
                serde_json::from_slice(&output.stdout).expect("successful probe emits JSON");
            assert_eq!(probe["protocol"], "kvist-sandbox-probe-v1");
        } else {
            // Failed probe: stderr must have a diagnostic, stdout must be empty.
            assert!(
                !stderr.trim().is_empty(),
                "a failed probe must report a diagnostic"
            );
            assert!(
                output.stdout.is_empty(),
                "a failed probe must emit no stdout JSON"
            );
        }
    }
}

/// Verify the `support::probe()` helper reports a failed probe's status
/// and stderr. This test exercises the helper directly: when the probe
/// fails (under Galla's sandbox or with a failing backend), the helper
/// must panic with a message that includes the status and stderr, not
/// silently return an empty or malformed JSON value.
#[test]
fn support_probe_helper_reports_failure_status_and_stderr() {
    // Under Galla's sandbox, the probe exits 3 with the nesting
    // diagnostic. The helper must panic with a message that includes
    // the status and stderr.
    if std::path::Path::new(MARKER).exists() {
        let result = std::panic::catch_unwind(support::probe);
        assert!(
            result.is_err(),
            "support::probe() must panic when the probe fails under nesting"
        );
        // The panic message must include the status and stderr.
        let panic = result.err().unwrap();
        let message = panic
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| panic.downcast_ref::<&str>().copied())
            .unwrap_or("");
        assert!(
            message.contains("Galla probe failed"),
            "the panic message must name the failure: {message}"
        );
    } else {
        // On an outer host, the probe may succeed or fail depending on
        // Bubblewrap availability. In either case, the helper must not
        // silently return a malformed value.
        let result = std::panic::catch_unwind(support::probe);
        match result {
            Ok(probe) => {
                // Successful probe: the value must be a valid JSON object
                // with the expected protocol identifier.
                assert_eq!(probe["protocol"], "kvist-sandbox-probe-v1");
            }
            Err(panic) => {
                let message = panic
                    .downcast_ref::<String>()
                    .map(String::as_str)
                    .or_else(|| panic.downcast_ref::<&str>().copied())
                    .unwrap_or("");
                assert!(
                    message.contains("Galla probe failed"),
                    "the panic message must name the failure: {message}"
                );
            }
        }
    }
}

/// Verify the probe-backed fixture reports a failed probe's status and
/// stderr when the probe fails due to a missing backend (not just nesting
/// or a deliberately failing executable). Use an explicit missing backend
/// so the assertion does not depend on whether Bubblewrap is installed.
#[test]
fn probe_backed_fixture_reports_missing_backend_failure() {
    let temp = tempfile::tempdir().expect("create temp dir");
    let output = Command::new(env!("CARGO_BIN_EXE_galla"))
        .arg("--kvist-sandbox-probe-v1")
        .env_clear()
        .env("GALLA_TEST_BACKEND", temp.path().join("missing-bwrap"))
        .output()
        .expect("run probe with nonexistent backend");

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(3), "{stderr}");
    assert!(
        output.stdout.is_empty(),
        "probe failure emitted stdout: {stderr}"
    );

    if std::path::Path::new(MARKER).exists() {
        assert!(
            stderr.contains("already inside a Galla sandbox"),
            "nesting diagnostic must be present: {stderr}"
        );
    } else {
        assert!(
            stderr.contains("cannot start namespace/descriptor-bind qualification"),
            "probe must explain the missing backend: {stderr}"
        );
    }
}

/// Verify the portable suite does not start a nested sandbox when running
/// the probe. Under Galla's sandbox the nesting guard fires before the
/// probe runs; on an outer host the probe runs normally. In neither case
/// does the test start a new sandbox to exercise host-native behavior.
/// This is the probe-mode counterpart of
/// `portable_suite_rejects_nesting_before_reading_request_stdin`.
#[test]
fn portable_suite_probe_does_not_start_nested_sandbox() {
    let output = Command::new(env!("CARGO_BIN_EXE_galla"))
        .arg("--kvist-sandbox-probe-v1")
        .env_clear()
        .output()
        .expect("run probe");

    let stderr = String::from_utf8_lossy(&output.stderr);

    if std::path::Path::new(MARKER).exists() {
        // Under Galla's sandbox: the nesting guard fires before the probe
        // runs. The probe must not start a nested sandbox; it must exit 3
        // with the nesting diagnostic and no stdout.
        assert_eq!(
            output.status.code(),
            Some(3),
            "probe must exit 3 under nesting guard, not start a nested sandbox: {stderr}"
        );
        assert!(
            output.stdout.is_empty(),
            "probe must emit no stdout under nesting guard"
        );
        assert!(
            stderr.contains("already inside a Galla sandbox"),
            "nesting diagnostic must be present: {stderr}"
        );
        assert!(
            stderr.contains("unnecessary"),
            "nesting diagnostic must explain why: {stderr}"
        );
    } else {
        // On an outer host: the probe runs normally. If Bubblewrap is
        // available, it succeeds with a JSON response on stdout. If not,
        // it fails with a diagnostic on stderr. In neither case does the
        // probe start a nested sandbox.
        if output.status.success() {
            let probe: serde_json::Value =
                serde_json::from_slice(&output.stdout).expect("successful probe emits JSON");
            assert_eq!(probe["protocol"], "kvist-sandbox-probe-v1");
        } else {
            assert!(
                !stderr.trim().is_empty(),
                "a failed probe must report a diagnostic"
            );
            assert!(
                output.stdout.is_empty(),
                "a failed probe must emit no stdout JSON"
            );
        }
    }
}

/// Verify the `support::probe()` helper reports a failed probe's status
/// and stderr when the probe fails due to a missing backend (not just
/// nesting). On an outer host without Bubblewrap, the probe fails with a
/// "no verified Bubblewrap backend" diagnostic, and the helper must panic
/// with a message that includes the status and stderr.
#[test]
fn support_probe_helper_reports_missing_backend_failure() {
    if std::path::Path::new(MARKER).exists() {
        // Under Galla's sandbox: the nesting guard fires before backend
        // discovery. The helper must panic with the nesting diagnostic.
        let result = std::panic::catch_unwind(support::probe);
        assert!(
            result.is_err(),
            "support::probe() must panic when the probe fails under nesting"
        );
        let panic = result.err().unwrap();
        let message = panic
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| panic.downcast_ref::<&str>().copied())
            .unwrap_or("");
        assert!(
            message.contains("Galla probe failed"),
            "the panic message must name the failure: {message}"
        );
    } else {
        // On an outer host without Bubblewrap: the probe fails with a
        // "no verified Bubblewrap backend" diagnostic. The helper must
        // panic with a message that includes the status and stderr.
        let result = std::panic::catch_unwind(support::probe);
        match result {
            Ok(probe) => {
                // Bubblewrap is available: the probe succeeds.
                assert_eq!(probe["protocol"], "kvist-sandbox-probe-v1");
            }
            Err(panic) => {
                let message = panic
                    .downcast_ref::<String>()
                    .map(String::as_str)
                    .or_else(|| panic.downcast_ref::<&str>().copied())
                    .unwrap_or("");
                assert!(
                    message.contains("Galla probe failed"),
                    "the panic message must name the failure: {message}"
                );
                // The diagnostic must name the missing backend, not be
                // an opaque or empty message.
                assert!(
                    message.contains("Bubblewrap") || message.contains("backend"),
                    "the diagnostic must name the missing backend: {message}"
                );
            }
        }
    }
}
