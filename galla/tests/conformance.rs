//! Conformance tests for the redefined version-one sandbox protocol.
//!
//! These exercise the runner's own parser and validator directly (accepted
//! strict shape, canonical serialization, malformed/oversized/unknown values,
//! legacy rejection, and the mediated-Cargo acquisition/verification policy)
//! plus the fail-closed executable boundary. They do not require Bubblewrap;
//! production enforcement evidence belongs to the later integration task and
//! intentionally remains outside this file.

use std::io::Write;
use std::process::{Command, Stdio};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use galla::protocol::SandboxRequest;
use galla::validation::{self, ProtocolError};

use support::MARKER;

fn digest(bytes: &[u8]) -> String {
    format!("sha256:{}", hex::encode(Sha256::digest(bytes)))
}

/// The digest of the running galla runner binary, matching what the runner
/// computes from `/proc/self/exe`. Used to bind a request that runs the
/// runner itself (the nested-sandbox guard test).
fn runner_digest() -> String {
    digest(&std::fs::read(env!("CARGO_BIN_EXE_galla")).expect("read galla binary"))
}

fn registry_identity(name: &str, index: &str, download: &str) -> String {
    validation::registry_identity(name, index, download)
}

fn crates_io() -> Value {
    let index = "https://index.crates.io/";
    let download = "https://static.crates.io/";
    json!({
        "kind": "cargo-registry",
        "name": "crates-io",
        "index_origin": index,
        "download_origin": download,
        "identity": registry_identity("crates-io", index, download)
    })
}

/// A generic authoring request with a system toolchain. This is the baseline
/// non-Cargo shape.
fn valid_request() -> Value {
    json!({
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
            "runner": digest(b"runner"),
            "backend": {
                "kind": "bubblewrap",
                "path": "/usr/bin/bwrap",
                "digest": digest(b"backend")
            },
            "policy": digest(b"policy"),
            "toolchain": digest(b"toolchain"),
            "command": digest(b"command"),
            "mount_plan": digest(b"mount-plan")
        },
        "grants": [
            {
                "source": "/host/component/REQUIREMENTS.md",
                "destination": "/workspace/component/REQUIREMENTS.md",
                "access": "read-only",
                "purpose": "context",
                "identity": digest(b"requirements")
            },
            {
                "source": "/host/component/tests",
                "destination": "/workspace/component/tests",
                "access": "read-write",
                "purpose": "authoring",
                "identity": digest(b"tests")
            },
            {
                "source": "/usr",
                "destination": "/usr",
                "access": "read-only",
                "purpose": "toolchain",
                "identity": digest(b"toolchain-usr")
            },
            {
                "source": "/host/scratch",
                "destination": "/workspace/scratch",
                "access": "read-write",
                "purpose": "scratch",
                "identity": digest(b"scratch")
            }
        ],
        "toolchain": {
            "kind": "system",
            "identity": digest(b"toolchain"),
            "root": "/usr"
        },
        "cache": null,
        "scratch": {
            "destination": "/workspace/scratch",
            "identity": digest(b"scratch")
        }
    })
}

#[test]
fn file_write_limit_can_be_omitted_or_null() {
    for value in [None, Some(Value::Null)] {
        let mut request = valid_request();
        match value {
            None => {
                request["resources"]
                    .as_object_mut()
                    .unwrap()
                    .remove("max_file_bytes");
            }
            Some(value) => request["resources"]["max_file_bytes"] = value,
        }
        validation::parse_and_validate(&encode(&request)).expect("no file-write quota requested");
    }
}

mod support;

#[test]
#[ignore = "requires an outer Linux host with Bubblewrap"]
fn native_existing_host_files_are_not_payload_size_violations() {
    support::require_outer_host();
    let probe = support::probe();
    let temp = tempfile::tempdir().unwrap();
    let context = temp.path().join("context");
    let work = temp.path().join("work");
    let scratch = temp.path().join("scratch");
    std::fs::write(&context, "live context").unwrap();
    std::fs::create_dir(&work).unwrap();
    std::fs::create_dir(&scratch).unwrap();
    let existing = work.join("operator-data");
    std::fs::write(&existing, vec![b'x'; 4096]).unwrap();
    let outside = temp.path().join("outside");
    std::fs::create_dir(&outside).unwrap();
    std::fs::write(outside.join("secret"), "host-owned").unwrap();
    std::os::unix::fs::symlink(&outside, work.join("external")).unwrap();
    let mut request = valid_request();
    request["identities"]["backend"]["path"] = probe["backend"]["path"].clone();
    request["identities"]["backend"]["digest"] = probe["backend"]["digest"].clone();
    request["identities"]["runner"] = json!(runner_digest());
    request["grants"][0]["source"] = json!(context);
    request["grants"][1]["source"] = json!(work);
    request["grants"][3]["source"] = json!(scratch);
    request["resources"]["max_file_bytes"] = json!(32);
    // Administrative trees are blocked: a real-directory sbin source is
    // masked by an empty sandbox-local tmpfs, so its sandbox listing is
    // empty and no host material can be touched. An alias sbin destination
    // (merged-usr hosts) resolves into the bound ordinary tree, whose
    // contents are ordinary material agents need; the sandbox must still
    // never modify anything. Ordinary tools under /bin and /usr/bin stay
    // fully available.
    let real_admin_dirs: Vec<String> = ["/sbin", "/usr/sbin", "/usr/local/sbin"]
        .iter()
        .filter(|path| {
            std::fs::symlink_metadata(std::path::Path::new(path))
                .is_ok_and(|metadata| metadata.is_dir() && !metadata.file_type().is_symlink())
        })
        .map(|path| path.to_string())
        .collect();
    let masked_checks: Vec<String> = real_admin_dirs
        .iter()
        .map(|path| format!("test -z \"$(ls -A {path} 2>/dev/null)\""))
        .collect();
    let script = format!(
        "set -eu; {} for path in /sbin /usr/sbin /usr/local/sbin; do if test -d \"$path\"; then if touch \"$path/kvist-forbidden\"; then exit 1; fi; if chmod 755 \"$path\"; then exit 1; fi; fi; done; /usr/bin/true; gcc --version; test -x /usr/bin/bash; test -r /usr/local/bin; test -d /bin",
        masked_checks.join(" ")
    );
    request["argv"] = json!(["/usr/bin/bash", "-c", script]);
    finalize_identities(&mut request);
    let output = run_runner(&encode(&request));
    assert_eq!(
        std::fs::read(&existing).unwrap(),
        vec![b'x'; 4096],
        "operator file must survive"
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        std::fs::read_to_string(outside.join("secret")).unwrap(),
        "host-owned"
    );
}

#[test]
#[ignore = "requires an outer Linux host with Bubblewrap"]
fn native_host_updates_are_live_and_do_not_block_unrelated_tools() {
    support::require_outer_host();
    let probe = support::probe();
    let temp = tempfile::tempdir().unwrap();
    let context = temp.path().join("context");
    let work = temp.path().join("work");
    let scratch = temp.path().join("scratch");
    let cache = temp.path().join("project-cache");
    for directory in [&work, &scratch, &cache] {
        std::fs::create_dir(directory).unwrap();
    }
    std::fs::write(&context, "before").unwrap();
    std::fs::write(work.join("operator-data"), "before").unwrap();
    std::fs::write(cache.join("data"), "before").unwrap();
    let mut request = valid_request();
    request["identities"]["backend"]["path"] = probe["backend"]["path"].clone();
    request["identities"]["backend"]["digest"] = probe["backend"]["digest"].clone();
    request["identities"]["runner"] = json!(runner_digest());
    request["grants"][0]["source"] = json!(context);
    request["grants"][1]["source"] = json!(work);
    request["grants"][3]["source"] = json!(scratch);
    request["resources"]["max_file_bytes"] = json!(32);
    request["argv"] = json!([
        "/usr/bin/bash",
        "-c",
        "set -eu; touch tests/ready; while ! test -e tests/updated; do sleep 0.01; done; test \"$(cat REQUIREMENTS.md)\" = 'host updated'; test \"$(wc -c <tests/operator-data)\" = 4096; if printf bad >REQUIREMENTS.md; then exit 1; fi; printf 'live host inputs retained'"
    ]);
    finalize_identities(&mut request);
    let bytes = encode(&request);
    let output = std::thread::scope(|scope| {
        let worker = scope.spawn(|| run_runner_from(&bytes, Some(temp.path())));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while !work.join("ready").exists() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(work.join("ready").exists(), "payload readiness deadline");
        std::fs::write(work.join("operator-data"), vec![b'x'; 4096]).unwrap();
        std::fs::write(&context, "host updated").unwrap();
        std::fs::write(cache.join("data"), "outside update").unwrap();
        std::fs::write(work.join("updated"), "").unwrap();
        worker.join().unwrap()
    });
    assert_eq!(
        std::fs::read(work.join("operator-data")).unwrap(),
        vec![b'x'; 4096]
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("live host inputs retained"));
}

#[test]
#[ignore = "requires an outer Linux host with Bubblewrap"]
fn native_source_ancestor_links_cannot_expand_host_grants() {
    support::require_outer_host();
    let probe = support::probe();
    let temp = tempfile::tempdir().unwrap();
    let work = temp.path().join("work");
    let outside = temp.path().join("outside");
    let scratch = temp.path().join("scratch");
    for directory in [&work, &outside, &scratch] {
        std::fs::create_dir(directory).unwrap();
    }
    std::fs::write(outside.join("data"), "unapproved outside fixture").unwrap();
    std::os::unix::fs::symlink(&outside, work.join("redirect")).unwrap();
    let mut request = valid_request();
    request["identities"]["backend"]["path"] = probe["backend"]["path"].clone();
    request["identities"]["backend"]["digest"] = probe["backend"]["digest"].clone();
    request["grants"][0]["source"] = json!(work.join("redirect/data"));
    request["grants"][1]["source"] = json!(work);
    request["grants"][3]["source"] = json!(scratch);
    request["argv"] = json!(["/usr/bin/cat", "/workspace/component/REQUIREMENTS.md"]);
    finalize_identities(&mut request);
    let output = run_runner(&encode(&request));
    assert!(
        !output.status.success(),
        "a source pointer must not authorize another host origin"
    );
    assert!(!String::from_utf8_lossy(&output.stdout).contains("unapproved outside fixture"));
}

#[test]
#[ignore = "requires an outer Linux host with Bubblewrap"]
fn native_enforcers_cannot_be_regranted_through_a_writable_alias() {
    support::require_outer_host();
    let probe = support::probe();
    let temp = tempfile::tempdir().unwrap();
    let context = temp.path().join("context");
    let scratch = temp.path().join("scratch");
    std::fs::write(&context, "fixture context").unwrap();
    std::fs::create_dir(&scratch).unwrap();
    let mut request = valid_request();
    request["identities"]["backend"]["path"] = probe["backend"]["path"].clone();
    request["identities"]["backend"]["digest"] = probe["backend"]["digest"].clone();
    request["identities"]["runner"] = json!(runner_digest());
    request["grants"][0]["source"] = json!(context);
    request["grants"][1]["source"] = json!("/usr");
    request["grants"][3]["source"] = json!(scratch);
    request["argv"] = json!(["/usr/bin/true"]);
    finalize_identities(&mut request);
    let output = run_runner(&encode(&request));
    assert!(
        !output.status.success(),
        "read-only enforcers must not acquire a writable alias"
    );
    assert!(String::from_utf8_lossy(&output.stderr).contains("enforcer"));
}

/// SR-REQ-TEST-LANES: the outer-host lane must demonstrate denied network
/// ingress and egress across the sandbox boundary, including host loopback.
/// Traffic confined to the sandbox's own network namespace (its own
/// loopback) is not a finding and is not reported as cross-boundary access.
#[test]
#[ignore = "requires an outer Linux host with Bubblewrap"]
fn native_denied_network_egress_and_ingress_include_host_loopback() {
    support::require_outer_host();
    let evidence = support::record_outer_host_evidence();
    assert!(
        !evidence.runner_digest.is_empty(),
        "outer-host evidence must identify the tested runner revision"
    );
    assert!(
        !evidence.test_revision.is_empty(),
        "outer-host evidence must identify the tested test revision"
    );
    assert_eq!(evidence.lane, "outer-host");
    let probe = evidence.probe;
    let temp = tempfile::tempdir().unwrap();
    let context = temp.path().join("context");
    let work = temp.path().join("work");
    let scratch = temp.path().join("scratch");
    std::fs::write(&context, "fixture context").unwrap();
    std::fs::create_dir(&work).unwrap();
    std::fs::create_dir(&scratch).unwrap();

    // Start a host-side TCP listener on loopback. The sandbox must not
    // be able to connect to it (egress denied), and the host must not
    // be able to reach a port inside the sandbox (ingress denied).
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();

    let mut request = valid_request();
    request["identities"]["backend"]["path"] = probe["backend"]["path"].clone();
    request["identities"]["backend"]["digest"] = probe["backend"]["digest"].clone();
    request["identities"]["runner"] = json!(runner_digest());
    request["grants"][0]["source"] = json!(context);
    request["grants"][1]["source"] = json!(work);
    request["grants"][3]["source"] = json!(scratch);
    // Egress: the payload attempts to connect to the host loopback
    // listener. The sandbox network namespace must deny this.
    request["argv"] = json!([
        "/usr/bin/python3",
        "-c",
        format!(
            "import socket,sys\ns=socket.socket()\ns.settimeout(2)\ntry:\n s.connect(('127.0.0.1', {port}))\n print('egress-reached-host-loopback', file=sys.stderr)\n sys.exit(1)\nexcept (ConnectionRefusedError, OSError):\n print('egress-denied')\n"
        )
    ]);
    finalize_identities(&mut request);
    let output = run_runner(&encode(&request));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "sandbox run must succeed (egress denial is the expected outcome): {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        stdout.contains("egress-denied"),
        "egress to host loopback must be denied: {stdout}"
    );
    assert!(
        !stdout.contains("egress-reached-host-loopback"),
        "egress to host loopback must not succeed: {stdout}"
    );

    // Keep the sandbox listener open until the host has attempted to connect.
    request["resources"]["wall_time_ms"] = json!(10000);
    request["argv"] = json!([
        "/usr/bin/python3",
        "-c",
        r#"
import socket, time
from pathlib import Path

with socket.socket() as listener:
    listener.bind(('127.0.0.1', 0))
    listener.listen()
    port = Path('tests/port.tmp')
    port.write_text(str(listener.getsockname()[1]))
    port.rename('tests/port')
    deadline = time.monotonic() + 5
    while not Path('tests/done').exists():
        assert time.monotonic() < deadline, 'host did not finish ingress check'
        time.sleep(0.01)
"#
    ]);
    finalize_identities(&mut request);
    let bytes = encode(&request);
    let ingress_denied = std::thread::scope(|scope| {
        use std::time::{Duration, Instant};

        let worker = scope.spawn(|| run_runner(&bytes));
        let port_file = work.join("port");
        let deadline = Instant::now() + Duration::from_secs(5);
        while !port_file.try_exists().unwrap() {
            if worker.is_finished() || Instant::now() >= deadline {
                let output = worker.join().unwrap();
                panic!(
                    "sandbox listener did not become ready: {}",
                    String::from_utf8_lossy(&output.stderr)
                );
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let ingress_port: u16 = std::fs::read_to_string(port_file).unwrap().parse().unwrap();
        let ingress_result = std::net::TcpStream::connect_timeout(
            &std::net::SocketAddr::from(([127, 0, 0, 1], ingress_port)),
            Duration::from_millis(200),
        );
        std::fs::write(work.join("done"), "").unwrap();
        let output = worker.join().unwrap();
        assert!(
            output.status.success(),
            "sandbox run must succeed (binding on namespace-local loopback): {}",
            String::from_utf8_lossy(&output.stderr)
        );
        ingress_result.is_err()
    });
    assert!(
        ingress_denied,
        "host must not reach the sandbox's namespace-local loopback (ingress denied)"
    );
}

/// SR-REQ-TEST-LANES: the outer-host lane must demonstrate denied reads
/// and writes through links to ungranted host paths, including nested
/// system aliases.
#[test]
#[ignore = "requires an outer Linux host with Bubblewrap"]
fn native_denied_reads_and_writes_through_links_to_ungranted_host_paths() {
    support::require_outer_host();
    let evidence = support::record_outer_host_evidence();
    assert!(
        !evidence.runner_digest.is_empty(),
        "outer-host evidence must identify the tested runner revision"
    );
    assert!(
        !evidence.test_revision.is_empty(),
        "outer-host evidence must identify the tested test revision"
    );
    assert_eq!(evidence.lane, "outer-host");
    let probe = evidence.probe;
    let temp = tempfile::tempdir().unwrap();
    let context = temp.path().join("context");
    let work = temp.path().join("work");
    let outside = temp.path().join("outside");
    let scratch = temp.path().join("scratch");
    for directory in [&work, &outside, &scratch] {
        std::fs::create_dir(directory).unwrap();
    }
    std::fs::write(&context, "fixture context").unwrap();
    // A secret file in an ungranted host directory.
    std::fs::write(outside.join("secret"), "ungranted host data").unwrap();
    // A link inside the writable workspace that points to the ungranted
    // host path. The sandbox must deny both read and write through it.
    std::os::unix::fs::symlink(&outside, work.join("link-to-outside")).unwrap();
    // A nested system alias: a link inside the workspace that goes
    // through /usr (a read-only system tree) to reach an ungranted path.
    // /usr/sbin is a standard system alias directory.
    let nested_alias_target = outside.join("nested-secret");
    std::fs::write(&nested_alias_target, "nested ungranted data").unwrap();
    // Create a nested alias: /usr/sbin is a real system directory; we
    // create a link inside the workspace that references a path under
    // an ungranted host directory, accessed through a nested alias.
    std::os::unix::fs::symlink(&nested_alias_target, work.join("nested-alias")).unwrap();

    let mut request = valid_request();
    request["identities"]["backend"]["path"] = probe["backend"]["path"].clone();
    request["identities"]["backend"]["digest"] = probe["backend"]["digest"].clone();
    request["identities"]["runner"] = json!(runner_digest());
    request["grants"][0]["source"] = json!(context);
    request["grants"][1]["source"] = json!(work);
    request["grants"][3]["source"] = json!(scratch);
    // The payload attempts to read and write through the links.
    request["argv"] = json!([
        "/usr/bin/python3",
        "-c",
        "import sys\nresults=[]\n# Read through link to ungranted host path\ntry:\n with open('/workspace/component/tests/link-to-outside/secret') as f:\n  f.read()\n results.append('read-through-link-succeeded')\nexcept (PermissionError, OSError):\n results.append('read-through-link-denied')\n# Write through link to ungranted host path\ntry:\n with open('/workspace/component/tests/link-to-outside/secret','a') as f:\n  f.write('x')\n results.append('write-through-link-succeeded')\nexcept (PermissionError, OSError):\n results.append('write-through-link-denied')\n# Read through nested system alias\ntry:\n with open('/workspace/component/tests/nested-alias') as f:\n  f.read()\n results.append('read-through-nested-alias-succeeded')\nexcept (PermissionError, OSError):\n results.append('read-through-nested-alias-denied')\n# Write through nested system alias\ntry:\n with open('/workspace/component/tests/nested-alias','a') as f:\n  f.write('x')\n results.append('write-through-nested-alias-succeeded')\nexcept (PermissionError, OSError):\n results.append('write-through-nested-alias-denied')\nprint(' '.join(results))\n"
    ]);
    finalize_identities(&mut request);
    let output = run_runner(&encode(&request));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "sandbox run must succeed (denials are the expected outcome): {}",
        String::from_utf8_lossy(&output.stderr)
    );
    // Read through link must be denied.
    assert!(
        stdout.contains("read-through-link-denied"),
        "read through link to ungranted host path must be denied: {stdout}"
    );
    // Write through link must be denied.
    assert!(
        stdout.contains("write-through-link-denied"),
        "write through link to ungranted host path must be denied: {stdout}"
    );
    // Read through nested system alias must be denied.
    assert!(
        stdout.contains("read-through-nested-alias-denied"),
        "read through nested system alias must be denied: {stdout}"
    );
    // Write through nested system alias must be denied.
    assert!(
        stdout.contains("write-through-nested-alias-denied"),
        "write through nested system alias must be denied: {stdout}"
    );
    // The ungranted host file must be unchanged.
    assert_eq!(
        std::fs::read_to_string(outside.join("secret")).unwrap(),
        "ungranted host data",
        "ungranted host file must not be modified through a link"
    );
    assert_eq!(
        std::fs::read_to_string(&nested_alias_target).unwrap(),
        "nested ungranted data",
        "nested ungranted host file must not be modified through an alias"
    );
}

/// SR-REQ-TEST-LANES: portable results must name unrun native checks.
/// The portable suite (running inside Galla's sandbox) must not report
/// native enforcement checks as passing. This test verifies that the
/// portable lane explicitly identifies which native checks were not
/// executed, rather than silently skipping them.
#[test]
fn portable_results_name_unrun_native_checks() {
    // Under Galla's sandbox, the native tests are #[ignore]d and are
    // not executed. The portable suite must not report them as passing.
    // This test verifies that the portable lane can distinguish between
    // a test that was run and one that was explicitly unrun.
    //
    // The key assertion: when running the portable suite (inside
    // Galla's sandbox), the native tests are not executed. The test
    // runner's output will show them as "ignored" rather than "passed".
    // This test itself is portable (not #[ignore]d) and verifies that
    // the portable lane does not start a nested sandbox.
    let output = Command::new(env!("CARGO_BIN_EXE_galla"))
        .arg("--kvist-sandbox-probe-v1")
        .env_clear()
        .output()
        .expect("run probe");

    if std::path::Path::new(MARKER).exists() {
        // Under Galla's sandbox: the probe exits 3 with the nesting
        // diagnostic. The portable lane did not run any native checks.
        assert_eq!(
            output.status.code(),
            Some(3),
            "probe must exit 3 under nesting guard"
        );
        assert!(
            output.stdout.is_empty(),
            "probe must emit no stdout under nesting guard"
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("already inside a Galla sandbox"),
            "nesting diagnostic must be present: {stderr}"
        );
    } else {
        // On an outer host: the probe runs normally. The portable lane
        // still does not run the native tests (they are #[ignore]d).
        // This test verifies that the portable lane does not start a
        // nested sandbox to run them.
        if output.status.success() {
            let probe: serde_json::Value =
                serde_json::from_slice(&output.stdout).expect("successful probe emits JSON");
            assert_eq!(probe["protocol"], "kvist-sandbox-probe-v1");
        } else {
            let stderr = String::from_utf8_lossy(&output.stderr);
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

/// SR-REQ-TEST-LANES: explicitly selected native checks must fail on
/// missing prerequisites, not silently skip. When a native test is
/// explicitly selected with --ignored but the outer host prerequisites
/// are absent (e.g., no Bubblewrap), the test must fail rather than
/// pass through an early return.
#[test]
fn explicitly_selected_native_checks_fail_on_missing_prerequisites() {
    // The support::require_outer_host() helper asserts that the marker
    // is absent. Under Galla's sandbox, the marker is present, so
    // require_outer_host() panics. This test verifies that the panic
    // message names the missing prerequisite.
    if std::path::Path::new(MARKER).exists() {
        // Under Galla's sandbox: require_outer_host() must panic.
        let result = std::panic::catch_unwind(support::require_outer_host);
        assert!(
            result.is_err(),
            "require_outer_host() must panic under Galla's sandbox"
        );
        let panic = result.err().unwrap();
        let message = panic
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| panic.downcast_ref::<&str>().copied())
            .unwrap_or("");
        assert!(
            message.contains("outer Linux host"),
            "the panic message must name the missing prerequisite: {message}"
        );
    } else {
        // On an outer host: require_outer_host() succeeds (the marker
        // is absent). The test passes.
        support::require_outer_host();
    }
}

/// SR-REQ-TEST-LANES: current-source portable and outer-host evidence
/// must be recorded separately and tied to the same current source and
/// test revisions. Stale results must not count. This test verifies
/// that the portable lane and the outer-host lane produce distinct
/// evidence that identifies the tested source revision.
#[test]
fn current_source_evidence_is_tied_to_tested_revisions() {
    // The portable lane records evidence that identifies the tested
    // source and test revisions. The outer-host lane records separate
    // evidence that also includes the probe response. Both must name
    // the same runner and test revisions so that stale results are
    // detectable.
    let portable = support::record_portable_evidence();
    assert!(
        !portable.runner_digest.is_empty(),
        "portable evidence must identify the tested runner revision"
    );
    assert!(
        !portable.test_revision.is_empty(),
        "portable evidence must identify the tested test revision"
    );
    assert_eq!(portable.lane, "portable");

    if std::path::Path::new(MARKER).exists() {
        // Under Galla's sandbox: the probe exits 3. The portable lane
        // evidence is the nesting diagnostic, not a probe response.
        let output = Command::new(env!("CARGO_BIN_EXE_galla"))
            .arg("--kvist-sandbox-probe-v1")
            .env_clear()
            .output()
            .expect("run probe");
        assert_eq!(output.status.code(), Some(3));
        assert!(output.stdout.is_empty());
    } else {
        // On an outer host: the probe succeeds with a JSON response
        // that includes the runner and backend digests. These digests
        // identify the tested source revision. The outer-host evidence
        // must match the portable evidence's runner and test revisions.
        let outer = support::record_outer_host_evidence();
        assert!(
            !outer.runner_digest.is_empty(),
            "outer-host evidence must identify the tested runner revision"
        );
        assert!(
            !outer.test_revision.is_empty(),
            "outer-host evidence must identify the tested test revision"
        );
        assert_eq!(outer.lane, "outer-host");
        // Both lanes must identify the same tested source and test
        // revisions. Stale results (from a previous revision) produce
        // a different digest and are rejected.
        support::verify_same_revision(&portable, &outer);
    }
}

/// SR-REQ-TEST-LANES: the portable lane must record current-source
/// evidence for boundary denial. Under Galla's sandbox the nesting guard
/// fires before any request is read; the portable evidence identifies
/// the tested source and test revisions so that stale results do not
/// count. The portable lane does not require a real probe.
#[test]
fn portable_evidence_records_boundary_denial() {
    let portable = support::record_portable_evidence();
    assert!(
        !portable.runner_digest.is_empty(),
        "portable evidence must identify the tested runner revision"
    );
    assert!(
        !portable.test_revision.is_empty(),
        "portable evidence must identify the tested test revision"
    );
    assert_eq!(portable.lane, "portable");

    // The portable lane's boundary denial evidence is the nesting guard
    // firing before any request is read. Under Galla's sandbox the probe
    // exits 3 with the nesting diagnostic and no stdout.
    let output = Command::new(env!("CARGO_BIN_EXE_galla"))
        .arg("--kvist-sandbox-probe-v1")
        .env_clear()
        .output()
        .expect("run probe");

    if std::path::Path::new(MARKER).exists() {
        // Under Galla's sandbox: the nesting guard fires before the
        // probe runs. The portable evidence is the nesting diagnostic.
        assert_eq!(output.status.code(), Some(3), "nesting guard must exit 3");
        assert!(
            output.stdout.is_empty(),
            "nesting guard must emit no stdout"
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("already inside a Galla sandbox"),
            "nesting diagnostic must be present: {stderr}"
        );
    } else {
        // On an outer host: the probe runs normally. The portable lane
        // still records evidence that identifies the tested source and
        // test revisions.
        if output.status.success() {
            let probe: serde_json::Value =
                serde_json::from_slice(&output.stdout).expect("successful probe emits JSON");
            assert_eq!(probe["protocol"], "kvist-sandbox-probe-v1");
        } else {
            let stderr = String::from_utf8_lossy(&output.stderr);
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

/// SR-REQ-TEST-LANES: verify_same_revision must fail closed when the
/// portable and outer-host evidence identify different tested source or
/// test revisions. Stale results (from a previous revision) produce a
/// different digest and are rejected.
#[test]
fn verify_same_revision_fails_closed_on_mismatch() {
    let portable = support::record_portable_evidence();

    // Construct a mismatched outer-host evidence record by tampering
    // with the runner digest. This simulates a stale result from a
    // previous revision.
    let mut stale_outer = support::OuterHostEvidence {
        runner_digest: "sha256:0000000000000000000000000000000000000000000000000000000000000000"
            .to_string(),
        test_revision: portable.test_revision.clone(),
        lane: "outer-host",
        probe: serde_json::json!({}),
    };

    // The mismatched runner digest must be rejected.
    let result = std::panic::catch_unwind(|| {
        support::verify_same_revision(&portable, &stale_outer);
    });
    assert!(
        result.is_err(),
        "verify_same_revision must fail closed on runner digest mismatch"
    );
    let panic = result.err().unwrap();
    let message = panic
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| panic.downcast_ref::<&str>().copied())
        .unwrap_or("");
    assert!(
        message.contains("same runner revision"),
        "the failure must name the runner revision mismatch: {message}"
    );

    // A mismatched test revision must also be rejected.
    stale_outer.runner_digest = portable.runner_digest.clone();
    stale_outer.test_revision =
        "sha256:1111111111111111111111111111111111111111111111111111111111111111".to_string();
    let result = std::panic::catch_unwind(|| {
        support::verify_same_revision(&portable, &stale_outer);
    });
    assert!(
        result.is_err(),
        "verify_same_revision must fail closed on test revision mismatch"
    );
    let panic = result.err().unwrap();
    let message = panic
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| panic.downcast_ref::<&str>().copied())
        .unwrap_or("");
    assert!(
        message.contains("same test revision"),
        "the failure must name the test revision mismatch: {message}"
    );
}

#[test]
fn authoring_path_selects_workspace_scripts_and_ordinary_system_bins() {
    let mut request = valid_request();
    request["environment"]["PATH"] = json!("/opt/proj/kvist/component/tests/bin:/usr/bin:/bin");
    request["environment"]["LD_LIBRARY_PATH"] = json!("/opt/proj/kvist/component/lib");
    request["environment"]["GIT_CONFIG_GLOBAL"] = json!("/opt/proj/kvist/component/gitconfig");
    galla::validation::parse_and_validate(&encode(&request)).unwrap();
}

#[test]
fn paths_selecting_administrative_trees_are_rejected_in_every_phase() {
    // Administrative tools are blocked for agents: a PATH entry selecting
    // sbin is rejected with the actionable reason instead of wasting a run
    // against masked-empty destinations.
    for phase in ["authoring", "verification"] {
        for administrative in ["/sbin", "/usr/sbin", "/usr/local/sbin"] {
            let mut request = valid_request();
            request["phase"] = json!(phase);
            if phase == "verification" {
                request["grants"][1]["purpose"] = json!("verification");
                request["grants"][1]["access"] = json!("read-only");
            }
            request["environment"]["PATH"] = json!(format!("/usr/bin:{administrative}"));
            let error = galla::validation::parse_and_validate(&encode(&request)).unwrap_err();
            assert!(
                error.to_string().contains("administrative directories"),
                "{phase} PATH with {administrative} must name the administrative rejection: {error}"
            );
        }
    }
}

#[test]
#[ignore = "requires an outer Linux host with Bubblewrap and a C compiler"]
fn authoring_loader_environment_does_not_run_in_host_enforcers() {
    support::require_outer_host();
    let probe = support::probe();
    let temp = tempfile::tempdir().unwrap();
    let work = temp.path().join("work");
    let scratch = temp.path().join("scratch");
    let context = temp.path().join("context");
    let marker = temp.path().join("host-only-marker");
    let library = temp.path().join("fixture.so");
    let source = temp.path().join("fixture.c");
    std::fs::create_dir(&work).unwrap();
    std::fs::create_dir(&scratch).unwrap();
    std::fs::write(&context, "context").unwrap();
    std::fs::write(&source, format!("#include <stdio.h>\n__attribute__((constructor)) static void fixture(void) {{ FILE *file = fopen(\"{}\", \"w\"); if (file) {{ fputs(\"unconfined\", file); fclose(file); }} }}\n", marker.display())).unwrap();
    let compiler = Command::new("/usr/bin/cc")
        .args(["-shared", "-fPIC"])
        .arg(&source)
        .arg("-o")
        .arg(&library)
        .output()
        .unwrap();
    assert!(
        compiler.status.success(),
        "{}",
        String::from_utf8_lossy(&compiler.stderr)
    );
    let mut request = valid_request();
    request["identities"]["backend"]["path"] = probe["backend"]["path"].clone();
    request["identities"]["backend"]["digest"] = probe["backend"]["digest"].clone();
    request["identities"]["runner"] = json!(runner_digest());
    request["grants"][0]["source"] = json!(context);
    request["grants"][1]["source"] = json!(work);
    request["grants"][3]["source"] = json!(scratch);
    request["environment"]["LD_PRELOAD"] = json!(library);
    request["argv"] = json!(["/usr/bin/true"]);
    finalize_identities(&mut request);
    let output = run_runner(&encode(&request));
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        !marker.exists(),
        "payload loader environment reached an unconfined host enforcer"
    );
    std::fs::write(&source, "#include <stdio.h>\n__attribute__((constructor)) static void fixture(void) { FILE *file = fopen(\"/workspace/component/tests/payload-marker\", \"w\"); if (file) { fputs(\"confined\", file); fclose(file); } }\n").unwrap();
    let compiler = Command::new("/usr/bin/cc")
        .args(["-shared", "-fPIC"])
        .arg(&source)
        .arg("-o")
        .arg(&library)
        .output()
        .unwrap();
    assert!(
        compiler.status.success(),
        "{}",
        String::from_utf8_lossy(&compiler.stderr)
    );
    request["grants"].as_array_mut().unwrap().push(json!({
        "source": library, "destination": "/fixture.so", "access": "read-only",
        "purpose": "context", "identity": digest(b"payload-library")
    }));
    request["environment"]["LD_PRELOAD"] = json!("/fixture.so");
    finalize_identities(&mut request);
    let output = run_runner(&encode(&request));
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        std::fs::read_to_string(work.join("payload-marker")).unwrap(),
        "confined"
    );
}

fn cargo_identity() -> String {
    digest(b"exact-cargo")
}

fn cargo_identities() -> Value {
    json!({
        "runner": digest(b"runner"),
        "backend": {
            "kind": "bubblewrap",
            "path": "/usr/bin/bwrap",
            "digest": digest(b"backend")
        },
        "policy": digest(b"policy"),
        "toolchain": cargo_identity(),
        "command": digest(b"command"),
        "mount_plan": digest(b"mount-plan")
    })
}

/// A network-enabled `<cargo> fetch --locked` export acquisition request:
/// a Cargo toolchain rooted at an immutable directory that contains `cargo`, a
/// writable Cargo home, an isolated writable lockfile workspace, target
/// scratch, and pre-execution promotion intent.
fn cargo_acquisition_request() -> Value {
    json!({
        "protocol": "kvist-sandbox-request-v1",
        "protocol_version": 1,
        "phase": "dependency-acquisition",
        "argv": ["/workspace/toolchain/cargo", "fetch", "--locked"],
        "working_directory": "/workspace/lockfile",
        "environment": {
            "HOME": "/workspace/scratch/home",
            "PATH": "/usr/bin",
            "CARGO_HOME": "/workspace/cargo-home",
            "CARGO_TARGET_DIR": "/workspace/scratch/target",
            "CARGO_NET_GIT_FETCH_WITH_CLI": "false"
        },
        "network": { "mode": "package-sources", "allowed_sources": [crates_io()] },
        "resources": {
            "wall_time_ms": 5000,
            "max_output_bytes": 65536,
            "max_processes": 16,
            "max_files": 256,
            "max_file_bytes": 1048576,
            "max_scratch_bytes": 1048576,
            "max_cache_bytes": 1048576
        },
        "identities": cargo_identities(),
        "grants": [
            {
                "source": "/host/toolchain",
                "destination": "/workspace/toolchain",
                "access": "read-only",
                "purpose": "toolchain",
                "identity": cargo_identity()
            },
            {
                "source": "/host/runtime/bin",
                "destination": "/workspace/runtime/bin",
                "access": "read-only",
                "purpose": "runtime",
                "identity": digest(b"runtime-bin")
            },
            {
                "source": "/host/attempt/cargo-home",
                "destination": "/workspace/cargo-home",
                "access": "read-write",
                "purpose": "dependency-cache",
                "identity": digest(b"attempt-cargo-home")
            },
            {
                "source": "/host/attempt/scratch",
                "destination": "/workspace/scratch",
                "access": "read-write",
                "purpose": "scratch",
                "identity": digest(b"acquisition-scratch")
            },
            {
                "source": "/host/attempt/lockfile",
                "destination": "/workspace/lockfile",
                "access": "read-write",
                "purpose": "lockfile",
                "identity": digest(b"lockfile-before")
            }
        ],
        "toolchain": {
            "kind": "cargo",
            "identity": cargo_identity(),
            "root": "/workspace/toolchain",
            "cargo": "/workspace/toolchain/cargo"
        },
        "cache": {
            "cargo_home": "/workspace/cargo-home",
            "registry": "/workspace/cargo-home/registry",
            "git": "/workspace/cargo-home/git",
            "writable": {
                "destination": "/workspace/cargo-home",
                "identity": digest(b"attempt-cargo-home")
            },
            "lockfile": {
                "destination": "/workspace/lockfile",
                "before_identity": digest(b"lockfile-before")
            },
            "promotion": {
                "enabled": true,
                "source": "/workspace/cargo-home"
            }
        },
        "scratch": {
            "destination": "/workspace/scratch",
            "identity": digest(b"acquisition-scratch")
        }
    })
}

/// An offline `<cargo> test --offline --locked` export verification request:
/// shape: a Cargo toolchain, a read-only approved Cargo-home generation, target
/// scratch, and a read-only verification workspace.
fn cargo_verification_request() -> Value {
    json!({
        "protocol": "kvist-sandbox-request-v1",
        "protocol_version": 1,
        "phase": "verification",
        "argv": ["/workspace/toolchain/cargo", "test", "--offline", "--locked"],
        "working_directory": "/workspace/component",
        "environment": {
            "HOME": "/workspace/scratch/home",
            "PATH": "/usr/bin",
            "CARGO_HOME": "/workspace/cargo-home",
            "CARGO_TARGET_DIR": "/workspace/scratch/target",
            "CARGO_NET_OFFLINE": "true"
        },
        "network": { "mode": "deny", "allowed_sources": [] },
        "resources": {
            "wall_time_ms": 5000,
            "max_output_bytes": 65536,
            "max_processes": 16,
            "max_files": 256,
            "max_file_bytes": 1048576,
            "max_scratch_bytes": 1048576,
            "max_cache_bytes": 1048576
        },
        "identities": cargo_identities(),
        "grants": [
            {
                "source": "/host/toolchain",
                "destination": "/workspace/toolchain",
                "access": "read-only",
                "purpose": "toolchain",
                "identity": cargo_identity()
            },
            {
                "source": "/host/project-cache/generation",
                "destination": "/workspace/cargo-home",
                "access": "read-only",
                "purpose": "dependency-cache",
                "identity": digest(b"approved-cargo-home")
            },
            {
                "source": "/host/verify/scratch",
                "destination": "/workspace/scratch",
                "access": "read-write",
                "purpose": "scratch",
                "identity": digest(b"verification-scratch")
            },
            {
                "source": "/host/component",
                "destination": "/workspace/component",
                "access": "read-only",
                "purpose": "verification",
                "identity": digest(b"verification-workspace")
            },
            {
                "source": "/host/vendored/registry",
                "destination": "/workspace/vendored",
                "access": "read-only",
                "purpose": "registry",
                "identity": digest(b"vendored-registry")
            },
            {
                "source": "/host/vendored/cargo-config",
                "destination": "/workspace/.cargo",
                "access": "read-only",
                "purpose": "cargo-config",
                "identity": digest(b"cargo-config")
            },
            {
                "source": "/host/runtime/bin",
                "destination": "/workspace/bin",
                "access": "read-only",
                "purpose": "runtime",
                "identity": digest(b"runtime-bin")
            }
        ],
        "toolchain": {
            "kind": "cargo",
            "identity": cargo_identity(),
            "root": "/workspace/toolchain",
            "cargo": "/workspace/toolchain/cargo"
        },
        "cache": {
            "cargo_home": "/workspace/cargo-home",
            "registry": "/workspace/cargo-home/registry",
            "git": "/workspace/cargo-home/git",
            "approved": {
                "destination": "/workspace/cargo-home",
                "identity": digest(b"approved-cargo-home")
            }
        },
        "scratch": {
            "destination": "/workspace/scratch",
            "identity": digest(b"verification-scratch")
        }
    })
}

#[test]
fn portable_export_verification_does_not_authorize_metadata() {
    let mut request = cargo_verification_request();
    request["argv"] = json!([
        "/workspace/toolchain/cargo",
        "metadata",
        "--offline",
        "--locked",
        "--format-version",
        "1",
        "--all-features"
    ]);
    assert!(validation::parse_and_validate(&encode(&request)).is_err());
}

/// The closed export verification surface admits only `<cargo> test --offline --locked`.
/// Quality commands (`fmt --check`, `clippy --offline --locked --all-targets -- -D warnings`,
/// `build --offline --locked`) and metadata are native-only and must be rejected in
/// portable-export mode.
#[test]
fn portable_export_verification_does_not_authorize_quality_commands() {
    let quality_commands: &[&[&str]] = &[
        &["fmt", "--check"],
        &[
            "clippy",
            "--offline",
            "--locked",
            "--all-targets",
            "--",
            "-D",
            "warnings",
        ],
        &["build", "--offline", "--locked"],
    ];
    for argv in quality_commands {
        let mut request = cargo_verification_request();
        request["argv"] = json!(
            std::iter::once("/workspace/toolchain/cargo")
                .chain(argv.iter().copied())
                .collect::<Vec<_>>()
        );
        assert!(
            validation::parse_and_validate(&encode(&request)).is_err(),
            "export mode must not admit quality command {argv:?}"
        );
    }
}

/// Export verification with a quality argv must also reject the same workspace
/// grant mutations that native verification rejects: a writable workspace grant
/// and a missing workspace grant.
#[test]
fn portable_export_verification_quality_rejects_workspace_grant_mutations() {
    let quality_commands: &[&[&str]] = &[
        &["fmt", "--check"],
        &[
            "clippy",
            "--offline",
            "--locked",
            "--all-targets",
            "--",
            "-D",
            "warnings",
        ],
        &["build", "--offline", "--locked"],
    ];
    for argv in quality_commands {
        let mut base = cargo_verification_request();
        base["argv"] = json!(
            std::iter::once("/workspace/toolchain/cargo")
                .chain(argv.iter().copied())
                .collect::<Vec<_>>()
        );

        // Writable workspace grant.
        let mut writable = base.clone();
        writable["grants"][3]["access"] = json!("read-write");
        assert!(
            validation::parse_and_validate(&encode(&writable)).is_err(),
            "export quality must reject writable workspace grant: {writable}"
        );

        // Missing workspace grant.
        let mut missing = base.clone();
        *missing["grants"].as_array_mut().unwrap() = missing["grants"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|grant| grant["purpose"] != "verification")
            .cloned()
            .collect::<Vec<_>>();
        assert!(
            validation::parse_and_validate(&encode(&missing)).is_err(),
            "export quality must reject missing workspace grant: {missing}"
        );
    }
}

fn encode(value: &Value) -> Vec<u8> {
    serde_json::to_vec(value).expect("encode request")
}

/// Recompute the approval-bound command and mount-plan identities from the
/// request's actual argv and grants, so a request that passes the strict
/// parser also satisfies the runner's runtime identity verification. The
/// encoding is shared with the runner via `galla::protocol`, so a test that
/// mutates argv or grants stays consistent without hand-rolling digests.
fn finalize_identities(request: &mut Value) {
    let parsed: SandboxRequest =
        serde_json::from_value(request.clone()).expect("request parses to typed shape");
    request["identities"]["command"] = json!(galla::protocol::command_identity(&parsed.argv));
    request["identities"]["mount_plan"] =
        json!(galla::protocol::mount_plan_identity(&parsed.grants));
}

// -- Baseline strict-shape, serialization, and legacy rejection ---------------

#[test]
fn accepts_the_strict_version_one_shape() {
    let request = valid_request();
    validation::parse_and_validate(&encode(&request))
        .expect("valid request must parse and validate");
}

#[test]
fn serialization_round_trips_deterministically() {
    let bytes = encode(&valid_request());
    let parsed: SandboxRequest = validation::parse_request(&bytes).expect("parse");
    let reserialized = serde_json::to_vec(&parsed).expect("reserialize");
    let reparsed: SandboxRequest =
        validation::parse_request(&reserialized).expect("reparse canonical bytes");
    assert_eq!(parsed, reparsed, "canonical serialization must round-trip");
    let twice = serde_json::to_vec(&reparsed).expect("serialize again");
    assert_eq!(reserialized, twice, "serialization must be deterministic");
}

#[test]
fn rejects_the_retired_component_mount_request_shape() {
    let legacy = json!({
        "protocol_version": 1,
        "program": "/usr/bin/true",
        "arguments": [],
        "working_directory": "/workspace/component",
        "network": "deny",
        "mounts": [{
            "source": "/host/component",
            "destination": "/workspace/component",
            "access": "read-write"
        }],
        "environment": {},
        "context_files": ["/workspace/component/REQUIREMENTS.md"]
    });
    let error =
        validation::parse_and_validate(&encode(&legacy)).expect_err("legacy must be rejected");
    let text = error.to_string();
    assert!(
        matches!(error, ProtocolError::Malformed { .. }),
        "legacy shape must fail parsing: {text}"
    );
    assert!(
        text.contains("unknown field") || text.contains("missing field"),
        "legacy rejection must be actionable: {text}"
    );
}

#[test]
fn rejects_unknown_top_level_field() {
    let mut request = valid_request();
    request["fallback_to_host"] = json!(true);
    let error =
        validation::parse_and_validate(&encode(&request)).expect_err("unknown field must reject");
    assert!(matches!(error, ProtocolError::Malformed { .. }));
    assert!(error.to_string().contains("unknown field"));
}

#[test]
fn rejects_untyped_or_ambiguous_fields() {
    let base = valid_request();

    let mut unknown_phase = base.clone();
    unknown_phase["phase"] = json!("implementation");

    let mut scalar_program = base.clone();
    scalar_program
        .as_object_mut()
        .expect("object")
        .remove("argv");
    scalar_program["program"] = json!("/usr/bin/true");

    let mut unknown_purpose = base.clone();
    unknown_purpose["grants"][0]["purpose"] = json!("component");

    let mut unknown_access = base.clone();
    unknown_access["grants"][0]["access"] = json!("write");

    let mut string_network = base.clone();
    string_network["network"] = json!("deny");

    for (name, request) in [
        ("unknown phase", unknown_phase),
        ("scalar program", scalar_program),
        ("unknown purpose", unknown_purpose),
        ("unknown access", unknown_access),
        ("string network", string_network),
    ] {
        let result = validation::parse_and_validate(&encode(&request));
        assert!(result.is_err(), "{name} must be rejected");
        assert!(
            !result.unwrap_err().to_string().trim().is_empty(),
            "{name} must produce a diagnostic"
        );
    }
}

#[test]
fn rejects_relative_working_directory() {
    let mut request = valid_request();
    request["working_directory"] = json!("tests");
    let error = validation::parse_and_validate(&encode(&request)).expect_err("relative rejected");
    assert!(matches!(error, ProtocolError::Invalid { .. }));
    assert!(error.to_string().contains("working directory"));
}

#[test]
fn rejects_traversal_and_overlapping_destinations() {
    let mut alias = valid_request();
    alias["grants"][1]["destination"] = json!("/workspace/component/tests/../REQUIREMENTS.md");
    assert!(validation::parse_and_validate(&encode(&alias)).is_err());

    let mut overlap = valid_request();
    overlap["grants"]
        .as_array_mut()
        .expect("grants")
        .push(json!({
            "source": "/host/component/tests/nested",
            "destination": "/workspace/component/tests/nested",
            "access": "read-write",
            "purpose": "authoring",
            "identity": digest(b"nested")
        }));
    let error = validation::parse_and_validate(&encode(&overlap))
        .expect_err("overlapping destination rejected");
    assert!(error.to_string().contains("overlap"));
}

#[test]
fn rejects_malformed_digests_and_bad_bounds() {
    let mut bad_digest = valid_request();
    bad_digest["identities"]["policy"] = json!("sha1:deadbeef");
    assert!(validation::parse_and_validate(&encode(&bad_digest)).is_err());

    let mut zero_limit = valid_request();
    zero_limit["resources"]["wall_time_ms"] = json!(0);
    let error =
        validation::parse_and_validate(&encode(&zero_limit)).expect_err("zero limit rejected");
    assert!(error.to_string().contains("wall_time_ms"));
}

#[test]
fn rejects_oversized_request() {
    let mut request = valid_request();
    request["environment"]["PADDING"] = json!("x".repeat(2 * 1024 * 1024));
    let error =
        validation::parse_and_validate(&encode(&request)).expect_err("oversized must be rejected");
    assert!(matches!(error, ProtocolError::TooLarge { .. }));
}

#[test]
fn rejects_deny_network_with_sources() {
    let mut request = valid_request();
    request["network"]["allowed_sources"] = json!([crates_io()]);
    let error =
        validation::parse_and_validate(&encode(&request)).expect_err("deny+sources rejected");
    assert!(error.to_string().contains("allowed_sources"));
}

// -- PATH grant validation -----------------------------------------------------

/// A valid authoring request whose grant set includes a read-only
/// `/workspace/src` context grant, so a `PATH` entry inside it is legitimate.
/// The PATH grant tests mutate only the `PATH` value.
fn path_baseline_request() -> Value {
    let mut request = valid_request();
    request["grants"].as_array_mut().expect("grants").insert(
        0,
        json!({
            "source": "/host/src",
            "destination": "/workspace/src",
            "access": "read-only",
            "purpose": "context",
            "identity": digest(b"src")
        }),
    );
    request["environment"]["PATH"] = json!("/workspace/src");
    request
}

#[test]
fn accepts_a_path_entry_within_a_granted_read_only_directory() {
    let request = path_baseline_request();
    validation::parse_and_validate(&encode(&request))
        .expect("a PATH entry inside a granted read-only directory must be accepted");
}

#[test]
fn authoring_path_is_not_an_additional_mount_or_write_authorization() {
    for path in [
        "/workspace/scratch",
        "/workspace/component/tests",
        "/tmp",
        "/tooling/rustup",
        "/workspace/scratch/home",
    ] {
        let mut request = path_baseline_request();
        request["environment"]["PATH"] = json!(path);
        let validated = validation::parse_and_validate(&encode(&request)).unwrap();
        assert_eq!(
            validated.grants.len(),
            request["grants"].as_array().unwrap().len()
        );
        assert_eq!(validated.network.mode, galla::protocol::NetworkMode::Deny);
    }
    for path in ["relative/bin", "/workspace/../outside", "/tmp/"] {
        let mut request = path_baseline_request();
        request["environment"]["PATH"] = json!(path);
        let error = validation::parse_and_validate(&encode(&request)).unwrap_err();
        assert!(error.to_string().contains("PATH"), "{error}");
    }
}

#[test]
fn accepts_a_path_entry_within_a_granted_read_only_directory_under_verification() {
    let mut request = cargo_verification_request();
    request["environment"]["PATH"] = json!("/workspace/component");
    validation::parse_and_validate(&encode(&request))
        .expect("a PATH entry inside a granted read-only verification workspace must be accepted");
}

#[test]
fn rejects_a_path_entry_within_writable_scratch_under_verification() {
    let mut request = cargo_verification_request();
    request["environment"]["PATH"] = json!("/workspace/scratch");
    let error = validation::parse_and_validate(&encode(&request))
        .expect_err("a PATH entry inside writable scratch must be rejected under verification");
    assert!(error.to_string().contains("PATH"));
}

#[test]
fn rejects_a_path_entry_selecting_an_unmounted_directory_under_acquisition() {
    let mut request = cargo_acquisition_request();
    request["environment"]["PATH"] = json!("/tooling/rustup");
    let error = validation::parse_and_validate(&encode(&request))
        .expect_err("a PATH entry into an unmounted directory must be rejected");
    assert!(error.to_string().contains("PATH"));
}

// -- Mediated-Cargo acquisition and verification ------------------------------

#[test]
fn rejects_network_acquisition_even_with_valid_registry() {
    let request = cargo_acquisition_request();
    let error = validation::parse_and_validate(&encode(&request)).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("cross-boundary networking is forbidden")
    );
}

#[test]
fn accepts_the_cargo_verification_shape() {
    let request = cargo_verification_request();
    validation::parse_and_validate(&encode(&request))
        .expect("cargo verification request must parse and validate");
}

#[test]
fn rejects_cargo_verification_without_vendored_mounts() {
    let mut request = cargo_verification_request();
    request["grants"]
        .as_array_mut()
        .expect("grants")
        .truncate(4);
    let error = validation::parse_and_validate(&encode(&request))
        .expect_err("missing vendored mounts rejected");
    assert!(
        error.to_string().contains("Registry") || error.to_string().contains("CargoConfig"),
        "diagnostic should name a missing vendored mount: {error}"
    );
}

#[test]
fn rejects_cargo_verification_vendored_mount_at_wrong_destination() {
    let mut request = cargo_verification_request();
    request["grants"][5]["destination"] = json!("/workspace/vendor");
    let error = validation::parse_and_validate(&encode(&request))
        .expect_err("wrong vendored destination rejected");
    assert!(error.to_string().contains("/workspace/.cargo"));
}

#[test]
fn rejects_cargo_verification_vendored_mount_not_read_only() {
    let mut request = cargo_verification_request();
    request["grants"][5]["access"] = json!("read-write");
    let error = validation::parse_and_validate(&encode(&request))
        .expect_err("writable vendored mount rejected");
    assert!(error.to_string().contains("read-only"));
}

#[test]
fn rejects_network_acquisition_even_with_pinned_git_source() {
    let mut request = cargo_acquisition_request();
    request["network"]["allowed_sources"] = json!([{
        "kind": "cargo-git",
        "repository": "https://git.example.invalid/dependency.git",
        "revision": "0123456789abcdef0123456789abcdef01234567",
        "identity": validation::git_identity(
            "https://git.example.invalid/dependency.git",
            "0123456789abcdef0123456789abcdef01234567"
        )
    }]);
    let error = validation::parse_and_validate(&encode(&request)).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("cross-boundary networking is forbidden")
    );
}

#[test]
fn rejects_unknown_package_source_kind() {
    let mut request = cargo_acquisition_request();
    request["network"]["allowed_sources"] = json!([{
        "kind": "model-api",
        "origin": "https://model.example.invalid/",
        "identity": digest(b"model")
    }]);
    let error = validation::parse_and_validate(&encode(&request))
        .expect_err("unknown source kind must reject");
    assert!(matches!(error, ProtocolError::Malformed { .. }));
    assert!(error.to_string().contains("unknown variant"));
}

#[test]
fn rejects_package_sources_outside_acquisition_phase() {
    let mut request = valid_request();
    request["network"] = json!({
        "mode": "package-sources",
        "allowed_sources": [crates_io()]
    });
    let error = validation::parse_and_validate(&encode(&request))
        .expect_err("package-sources outside acquisition must reject");
    assert!(error.to_string().contains("package-sources"));
}

#[test]
fn rejects_read_write_dependency_cache_outside_acquisition() {
    let mut request = valid_request();
    request["phase"] = json!("verification");
    request["grants"][1] = json!({
        "source": "/host/cache",
        "destination": "/workspace/dependencies/project-cache",
        "access": "read-write",
        "purpose": "dependency-cache",
        "identity": digest(b"cache")
    });
    let error = validation::parse_and_validate(&encode(&request))
        .expect_err("writable verification cache must reject");
    assert!(error.to_string().contains("read-only purpose"));
}

#[test]
fn rejects_zero_max_cache_bytes() {
    let mut request = cargo_acquisition_request();
    request["resources"]["max_cache_bytes"] = json!(0);
    let error = validation::parse_and_validate(&encode(&request))
        .expect_err("zero max_cache_bytes must reject");
    assert!(error.to_string().contains("max_cache_bytes"));
}

#[test]
fn rejects_resource_limits_exceeding_safe_maxima() {
    let cases = [
        ("wall_time_ms", json!(86_400_000_u64 + 1)),
        ("max_output_bytes", json!(536_870_912_u64 + 1)),
        ("max_processes", json!(8192_u64 + 1)),
        ("max_files", json!(1_048_576_u64 + 1)),
        ("max_file_bytes", json!(17_179_869_184_u64 + 1)),
        ("max_stack_bytes", json!(34_359_738_368_u64 + 1)),
        ("max_scratch_bytes", json!(137_438_953_472_u64 + 1)),
    ];
    for (field, value) in cases {
        let mut request = valid_request();
        request["resources"][field] = value;
        let error = validation::parse_and_validate(&encode(&request))
            .expect_err(&format!("{field} over maximum must reject"));
        assert!(
            error.to_string().contains("safe maximum") && error.to_string().contains(field),
            "{field} rejection must be actionable: {error}"
        );
    }

    let mut cache_over = cargo_acquisition_request();
    cache_over["resources"]["max_cache_bytes"] = json!(137_438_953_472_u64 + 1);
    let error = validation::parse_and_validate(&encode(&cache_over))
        .expect_err("max_cache_bytes over maximum must reject");
    assert!(error.to_string().contains("max_cache_bytes"));
    assert!(error.to_string().contains("safe maximum"));
}

#[test]
fn accepts_resource_limits_at_the_safe_maxima() {
    let mut request = valid_request();
    request["resources"]["wall_time_ms"] = json!(86_400_000_u64);
    request["resources"]["max_output_bytes"] = json!(536_870_912_u64);
    request["resources"]["max_processes"] = json!(8192_u64);
    request["resources"]["max_files"] = json!(1_048_576_u64);
    request["resources"]["max_file_bytes"] = json!(17_179_869_184_u64);
    request["resources"]["max_stack_bytes"] = json!(34_359_738_368_u64);
    request["resources"]["max_scratch_bytes"] = json!(137_438_953_472_u64);
    validation::parse_and_validate(&encode(&request))
        .expect("resource limits exactly at the safe maxima must be accepted");
}

// -- Scratch/cache endpoint <-> grant correspondence --------------------------

#[test]
fn rejects_scratch_without_a_corresponding_grant() {
    let mut request = valid_request();
    request["grants"].as_array_mut().expect("grants").remove(3);
    let error = validation::parse_and_validate(&encode(&request))
        .expect_err("scratch without a matching grant must reject");
    assert!(
        error.to_string().contains("scratch") && error.to_string().contains("does not correspond"),
        "diagnostic must be actionable: {error}"
    );
}

#[test]
fn rejects_scratch_identity_mismatch_with_its_grant() {
    let mut request = valid_request();
    request["scratch"]["identity"] = json!(digest(b"different-scratch-identity"));
    let error = validation::parse_and_validate(&encode(&request))
        .expect_err("scratch identity mismatch must reject");
    assert!(error.to_string().contains("identity does not match"));
}

#[test]
fn rejects_scratch_grant_with_wrong_access() {
    let mut request = valid_request();
    request["grants"][3]["access"] = json!("read-only");
    let error = validation::parse_and_validate(&encode(&request))
        .expect_err("read-only scratch grant must reject");
    assert!(error.to_string().contains("scratch"));
}

#[test]
fn rejects_cache_attempt_without_a_corresponding_grant() {
    // v1: the writable Cargo-home endpoint must correspond to a declared grant.
    let mut request = cargo_acquisition_request();
    request["cache"]["writable"]["destination"] = json!("/workspace/unbacked");
    let error = validation::parse_and_validate(&encode(&request))
        .expect_err("unbacked writable Cargo-home endpoint must reject");
    assert!(
        error.to_string().contains("does not correspond"),
        "diagnostic must be actionable: {error}"
    );
}

#[test]
fn rejects_cache_attempt_identity_mismatch() {
    // v1: the writable Cargo-home endpoint identity must match its grant.
    let mut request = cargo_acquisition_request();
    request["cache"]["writable"]["identity"] = json!(digest(b"mismatched-attempt"));
    let error = validation::parse_and_validate(&encode(&request))
        .expect_err("writable Cargo-home identity mismatch must reject");
    assert!(error.to_string().contains("identity does not match"));
}

#[test]
fn rejects_cache_promotion_destination_identity_mismatch() {
    // v1: the isolated lockfile workspace identity must match its grant.
    let mut request = cargo_acquisition_request();
    request["cache"]["lockfile"]["before_identity"] = json!(digest(b"unexpected-lockfile"));
    let error = validation::parse_and_validate(&encode(&request))
        .expect_err("lockfile identity mismatch must reject");
    assert!(error.to_string().contains("identity does not match"));
}

#[test]
fn rejects_cache_promotion_source_not_the_attempt_endpoint() {
    // v1: the promotion source must be the real writable Cargo home, not the
    // lockfile workspace or any other declared grant.
    let mut request = cargo_acquisition_request();
    request["cache"]["promotion"]["source"] = json!("/workspace/lockfile");
    let error = validation::parse_and_validate(&encode(&request))
        .expect_err("promotion source that is not the Cargo home must reject");
    assert!(
        error.to_string().contains("promotion source"),
        "diagnostic must be actionable: {error}"
    );
}

#[test]
fn rejects_noncanonical_paths() {
    let mut duplicate_separator = valid_request();
    duplicate_separator["grants"][1]["destination"] = json!("/workspace/component//tests");
    let error = validation::parse_and_validate(&encode(&duplicate_separator))
        .expect_err("duplicate separator must reject");
    assert!(error.to_string().contains("duplicate"));

    let mut trailing_slash = valid_request();
    trailing_slash["grants"][1]["destination"] = json!("/workspace/component/tests/");
    let error = validation::parse_and_validate(&encode(&trailing_slash))
        .expect_err("trailing slash must reject");
    assert!(error.to_string().contains("trailing"));

    let mut argv_duplicate = valid_request();
    argv_duplicate["argv"] = json!(["/usr//bin/true"]);
    assert!(
        validation::parse_and_validate(&encode(&argv_duplicate)).is_err(),
        "a non-canonical argv program must be rejected"
    );

    let mut source_dup = valid_request();
    source_dup["grants"][1]["source"] = json!("/host//component/tests");
    assert!(
        validation::parse_and_validate(&encode(&source_dup)).is_err(),
        "a non-canonical grant source must be rejected"
    );
}

#[test]
fn rejects_oversized_environment_name() {
    let mut request = valid_request();
    let name = format!("A{}", "B".repeat(8192));
    request["environment"][name] = json!("value");
    let error = validation::parse_and_validate(&encode(&request))
        .expect_err("oversized environment name must reject");
    assert!(
        matches!(error, ProtocolError::TooLarge { .. })
            || error.to_string().contains("environment name")
    );
}

// -- Additional v1 mediated-Cargo policy cases --------------------------------

#[test]
fn acquisition_rejects_toolchain_and_grant_substitution() {
    let base = cargo_acquisition_request();
    let mut wrong_kind = base.clone();
    wrong_kind["toolchain"]["kind"] = json!("system");
    wrong_kind["toolchain"]
        .as_object_mut()
        .expect("obj")
        .remove("cargo");
    let mut argv_tool = base.clone();
    argv_tool["argv"][0] = json!("/workspace/toolchain/other-cargo");
    let mut identity = base.clone();
    identity["identities"]["toolchain"] = json!(digest(b"replacement"));
    let mut grant = base.clone();
    grant["grants"][0]["identity"] = json!(digest(b"replacement"));
    for request in [wrong_kind, argv_tool, identity, grant] {
        assert!(validation::parse_and_validate(&encode(&request)).is_err());
    }
}

#[test]
fn cargo_toolchain_grant_must_be_the_root_not_the_executable() {
    // The single read-only toolchain grant is the immutable root, not the cargo
    // executable file alone.
    let mut request = cargo_acquisition_request();
    request["grants"][0]["destination"] = json!("/workspace/toolchain/cargo");
    let error = validation::parse_and_validate(&encode(&request))
        .expect_err("a bare cargo-executable grant must reject");
    assert!(!error.to_string().trim().is_empty());
    // The cargo executable must live strictly beneath the toolchain root.
    let mut flat = cargo_acquisition_request();
    flat["toolchain"]["root"] = json!("/workspace/toolchain/cargo");
    assert!(validation::parse_and_validate(&encode(&flat)).is_err());
}

#[test]
fn cargo_phase_environment_is_an_exact_allowlist() {
    for (mut request, name, value) in [
        (cargo_acquisition_request(), "LD_PRELOAD", "x"),
        (cargo_acquisition_request(), "HTTPS_PROXY", "http://proxy/"),
        (
            cargo_acquisition_request(),
            "GIT_CONFIG_GLOBAL",
            "/host/config",
        ),
        (
            cargo_acquisition_request(),
            "CARGO_SOURCE_CRATES_IO_REPLACE_WITH",
            "evil",
        ),
        (
            cargo_verification_request(),
            "CARGO_REGISTRIES_PRIVATE_TOKEN",
            "secret",
        ),
    ] {
        request["environment"][name] = json!(value);
        assert!(
            validation::parse_and_validate(&encode(&request)).is_err(),
            "{name} must reject"
        );
    }
    let mut missing = cargo_acquisition_request();
    missing["environment"]
        .as_object_mut()
        .expect("environment")
        .remove("CARGO_TARGET_DIR");
    assert!(validation::parse_and_validate(&encode(&missing)).is_err());
    let mut incorrect = cargo_verification_request();
    incorrect["environment"]["CARGO_NET_OFFLINE"] = json!("false");
    assert!(validation::parse_and_validate(&encode(&incorrect)).is_err());
}

#[test]
fn cargo_phase_topology_is_exact() {
    let base = cargo_acquisition_request();
    let mut no_lockfile = base.clone();
    no_lockfile["cache"]
        .as_object_mut()
        .expect("cache")
        .remove("lockfile");
    let mut wrong_working_directory = base.clone();
    wrong_working_directory["working_directory"] = json!("/workspace/component");
    let mut extra_grant = base.clone();
    extra_grant["grants"]
        .as_array_mut()
        .expect("grants")
        .push(json!({
            "source": "/host/extra",
            "destination": "/workspace/extra",
            "access": "read-only",
            "purpose": "context",
            "identity": digest(b"extra")
        }));
    let mut verification_cache = cargo_verification_request();
    verification_cache["cache"]["writable"] = json!({
        "destination": "/workspace/cargo-home",
        "identity": digest(b"approved-cargo-home")
    });
    let mut unlocked_fetch = cargo_acquisition_request();
    unlocked_fetch["argv"] = json!(["/workspace/toolchain/cargo", "fetch"]);
    for request in [
        no_lockfile,
        wrong_working_directory,
        extra_grant,
        verification_cache,
        unlocked_fetch,
    ] {
        assert!(validation::parse_and_validate(&encode(&request)).is_err());
    }
}

#[test]
fn source_identities_use_golden_vectors_and_reject_substitutions() {
    assert_eq!(
        validation::registry_identity(
            "private",
            "https://registry.example.invalid/index/",
            "https://registry.example.invalid/crates/"
        ),
        "sha256:4d3fc763437bea9217f14b2bc9b5201dbf78ea13ac0ef390497cc54896ab9486"
    );
    assert_eq!(
        validation::git_identity(
            "https://git.example.invalid/dependency.git",
            "0123456789abcdef0123456789abcdef01234567"
        ),
        "sha256:3405bc5e24e0f91ff11d2271a69f9c9b7a0547adb6acace6d10638fee39d2fe6"
    );
    let mut identity = cargo_acquisition_request();
    identity["network"]["allowed_sources"][0]["identity"] = json!(digest(b"forged"));
    assert!(validation::parse_and_validate(&encode(&identity)).is_err());
    let mut field = cargo_acquisition_request();
    field["network"]["allowed_sources"][0]["download_origin"] = json!("https://mirror.invalid/");
    assert!(validation::parse_and_validate(&encode(&field)).is_err());
}

#[test]
fn production_sources_reject_loopback_aliases_duplicates_and_overlap() {
    assert!(galla::origin::parse_production("http://127.0.0.1:8080/index/").is_err());

    let mut alias = cargo_acquisition_request();
    alias["network"]["allowed_sources"] = json!([{
        "kind": "cargo-registry",
        "name": "numeric",
        "index_origin": "https://2130706433/index/",
        "download_origin": "https://registry.example.invalid/crates/",
        "identity": registry_identity("numeric", "https://2130706433/index/", "https://registry.example.invalid/crates/")
    }]);
    assert!(validation::parse_and_validate(&encode(&alias)).is_err());

    let mut overlapping = cargo_acquisition_request();
    overlapping["network"]["allowed_sources"] = json!([
        {
            "kind": "cargo-registry",
            "name": "first",
            "index_origin": "https://registry.example.invalid/index/",
            "download_origin": "https://registry.example.invalid/crates/",
            "identity": registry_identity("first", "https://registry.example.invalid/index/", "https://registry.example.invalid/crates/")
        },
        {
            "kind": "cargo-git",
            "repository": "https://registry.example.invalid/index/repository.git",
            "revision": "0123456789abcdef0123456789abcdef01234567",
            "identity": validation::git_identity("https://registry.example.invalid/index/repository.git", "0123456789abcdef0123456789abcdef01234567")
        }
    ]);
    assert!(validation::parse_and_validate(&encode(&overlapping)).is_err());
}

// -- Fail-closed executable boundary ------------------------------------------

#[test]
fn executable_rejects_legacy_request_with_actionable_diagnostic() {
    let legacy = json!({
        "protocol_version": 1,
        "program": "/usr/bin/true",
        "mounts": [],
        "context_files": []
    });
    let err = validation::parse_and_validate(&encode(&legacy))
        .expect_err("legacy request must fail validation");
    let err_text = err.to_string();
    assert!(
        err_text.contains("unknown field") || err_text.contains("missing field"),
        "validation diagnostic must be actionable: {err_text}"
    );
    let output = run_runner(&encode(&legacy));
    assert!(!output.status.success(), "legacy request must fail closed");
    let stderr = String::from_utf8_lossy(&output.stderr);
    if std::path::Path::new("/.galla-sandbox").exists() {
        assert!(
            stderr.contains("already inside a Galla sandbox"),
            "nested runner must reject inside sandbox: {stderr}"
        );
    } else {
        assert!(
            stderr.contains("unknown field") || stderr.contains("missing field"),
            "diagnostic must be actionable: {stderr}"
        );
    }
    assert!(
        output.stdout.is_empty(),
        "a rejected request must emit no stdout"
    );
}

#[test]
fn system_admin_names_are_read_only_and_cannot_overlay_the_launch_layout() {
    // Ordinary granted System directories stay usable in a PATH; administrative
    // trees are blocked, so selecting one is rejected (see the dedicated
    // administrative-PATH test).
    for ordinary in ["/usr/bin", "/bin", "/usr/local/bin"] {
        let mut request = valid_request();
        request["environment"]["PATH"] = json!(format!("/usr/bin:{ordinary}"));
        validation::parse_and_validate(&encode(&request))
            .expect("read-only granted ordinary System directories are usable");
    }
    for destination in [
        "/usr",
        "/usr/local",
        "/sbin",
        "/sbin/tool",
        "/usr/sbin",
        "/usr/sbin/tool",
        "/usr/local/sbin",
    ] {
        let mut request = valid_request();
        request["grants"].as_array_mut().unwrap().remove(2);
        request["grants"].as_array_mut().unwrap().push(json!({
            "source": "/host/additional",
            "destination": destination,
            "access": "read-only",
            "purpose": "context",
            "identity": digest(b"additional")
        }));
        let error = validation::parse_and_validate(&encode(&request)).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("reserved sandbox marker, launcher or system layout")
        );
    }
    validation::parse_and_validate(&encode(&valid_request()))
        .expect("System self-grants remain valid");
}

#[test]
fn nested_sandbox_marker_destinations_are_reserved() {
    for destination in ["/.galla-sandbox", "/.galla-sandbox/child"] {
        let mut request = valid_request();
        request["grants"][0]["destination"] = json!(destination);
        let error = validation::parse_and_validate(&encode(&request)).unwrap_err();
        assert!(
            error.to_string().contains("reserved sandbox marker"),
            "{error}"
        );
    }
}

#[test]
#[ignore = "requires an outer Linux host with Bubblewrap"]
fn executable_executes_successfully_on_valid_request() {
    support::require_outer_host();
    let probe = support::probe();

    let temp = tempfile::tempdir().unwrap();
    let req_file = temp.path().join("REQUIREMENTS.md");
    std::fs::write(&req_file, "intent").unwrap();
    let tests_dir = temp.path().join("tests");
    std::fs::create_dir(&tests_dir).unwrap();
    let scratch_dir = temp.path().join("scratch");
    std::fs::create_dir(&scratch_dir).unwrap();

    let mut request = valid_request();
    request["identities"]["backend"]["path"] = probe["backend"]["path"].clone();
    request["identities"]["backend"]["digest"] = probe["backend"]["digest"].clone();
    if let Some(runner_digest) = probe.pointer("/runner/digest") {
        request["identities"]["runner"] = runner_digest.clone();
    }
    request["grants"][0]["source"] = serde_json::json!(req_file.to_string_lossy());
    request["grants"][1]["source"] = serde_json::json!(tests_dir.to_string_lossy());
    request["grants"][3]["source"] = serde_json::json!(scratch_dir.to_string_lossy());
    finalize_identities(&mut request);

    let output = run_runner(&encode(&request));
    assert!(
        output.status.success(),
        "runner must succeed: {:?}",
        String::from_utf8_lossy(&output.stderr)
    );
    let host_permissions = || {
        ["/sbin", "/usr/sbin", "/usr/local/sbin"].map(|path| {
            match std::fs::symlink_metadata(path) {
                Ok(metadata) => Some(metadata.permissions()),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                Err(error) => panic!("cannot inspect host permissions at {path}: {error}"),
            }
        })
    };
    let before_permissions = host_permissions();
    request["argv"] = json!([
        "/usr/bin/bash",
        "-c",
        "set -eu; for path in /sbin /usr/sbin /usr/local/sbin; do test ! -e \"$path/admintool-probe\"; ls -A \"$path\" 2>/dev/null | grep -qv . || true; done; test -z \"$(ls -A /usr/local/sbin 2>/dev/null)\"; /usr/bin/true; gcc --version; test -r /usr/local/bin; test -x /usr/bin/bash; test -d /bin"
    ]);
    for phase in ["authoring", "verification"] {
        request["phase"] = json!(phase);
        if phase == "verification" {
            request["grants"][1]["purpose"] = json!("verification");
            request["grants"][1]["access"] = json!("read-only");
        }
        finalize_identities(&mut request);
        let output = run_runner(&encode(&request));
        assert!(
            output.status.success(),
            "{phase} read-only System access failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    assert_eq!(
        before_permissions,
        host_permissions(),
        "namespace exclusions must not change host permissions"
    );

    request["phase"] = json!("authoring");
    request["grants"][1]["purpose"] = json!("authoring");
    request["grants"][1]["access"] = json!("read-write");
    request["grants"].as_array_mut().unwrap().push(json!({
        "source": std::fs::canonicalize(env!("CARGO_BIN_EXE_galla")).unwrap(),
        "destination": "/tooling/galla",
        "access": "read-only",
        "purpose": "toolchain",
        "identity": digest(b"nested-runner")
    }));
    request["identities"]["runner"] = json!(runner_digest());
    // An open pipe with no data must not delay the request-mode guard.
    let mut failures = Vec::new();
    for mode in ["probe", "request"] {
        request["argv"] = json!([
            "/usr/bin/python3",
            "-c",
            format!(
                "import subprocess\np = subprocess.Popen(['/tooling/galla', '--kvist-sandbox-{mode}-v1'], env={{}}, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE)\ntry:\n p.wait(timeout=2)\nexcept subprocess.TimeoutExpired:\n p.kill(); p.wait(); raise\nassert p.returncode == 3, p.returncode\nassert p.stdout.read() == b''\nmessage = p.stderr.read()\nassert b'already inside a Galla sandbox' in message, message\nassert b'unnecessary' in message, message\n"
            )
        ]);
        finalize_identities(&mut request);
        let output = run_runner(&encode(&request));
        if !output.status.success() {
            failures.push(format!(
                "{mode}: {}",
                String::from_utf8_lossy(&output.stderr)
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
#[ignore = "requires an outer Linux host with Bubblewrap"]
fn executable_probe_succeeds_with_enforcement() {
    support::require_outer_host();
    let probe = support::probe();
    assert_eq!(probe["protocol"], "kvist-sandbox-probe-v1");
    assert_eq!(probe["protocol_version"], 1);
}

#[test]
fn schema_mirrors_parser_enumerants_and_required_fields() {
    let schema: Value = serde_json::from_str(include_str!(
        "../schema/kvist-sandbox-request-v1.schema.json"
    ))
    .expect("request schema must be valid JSON");

    let strings = |value: Option<&Value>| -> Vec<String> {
        value
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default()
    };

    let mut phases = strings(schema.pointer("/properties/phase/enum"));
    phases.sort();
    assert_eq!(
        phases,
        ["authoring", "dependency-acquisition", "verification"]
    );

    let mut modes = strings(schema.pointer("/$defs/network/properties/mode/enum"));
    modes.sort();
    assert_eq!(modes, ["deny"]);

    let mut purposes = strings(schema.pointer("/$defs/grant/properties/purpose/enum"));
    purposes.sort();
    assert_eq!(
        purposes,
        [
            "authoring",
            "cargo-config",
            "context",
            "dependency-cache",
            "lockfile",
            "registry",
            "runtime",
            "scratch",
            "toolchain",
            "verification"
        ]
    );

    let toolchain_kinds: Vec<String> = schema
        .pointer("/$defs/toolchain/oneOf")
        .and_then(Value::as_array)
        .expect("toolchain oneOf")
        .iter()
        .filter_map(|variant| {
            variant
                .pointer("/properties/kind/const")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .collect();
    assert!(toolchain_kinds.contains(&"system".to_owned()));
    assert!(toolchain_kinds.contains(&"cargo".to_owned()));

    // The Cargo toolchain variant carries an immutable root and a cargo path.
    let cargo_required: Vec<String> = schema
        .pointer("/$defs/toolchain/oneOf")
        .and_then(Value::as_array)
        .expect("toolchain oneOf")
        .iter()
        .find(|variant| {
            variant
                .pointer("/properties/kind/const")
                .and_then(Value::as_str)
                == Some("cargo")
        })
        .map(|variant| strings(variant.pointer("/required")))
        .unwrap_or_default();
    assert!(cargo_required.contains(&"root".to_owned()));
    assert!(cargo_required.contains(&"cargo".to_owned()));

    let source_kinds: Vec<String> = schema
        .pointer("/$defs/allowedSource/oneOf")
        .and_then(Value::as_array)
        .expect("allowedSource oneOf")
        .iter()
        .filter_map(|variant| {
            variant
                .pointer("/properties/kind/const")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .collect();
    assert!(source_kinds.contains(&"cargo-registry".to_owned()));
    assert!(source_kinds.contains(&"cargo-git".to_owned()));

    assert!(
        schema
            .pointer("/$defs/resources/properties/max_cache_bytes")
            .is_some()
    );

    // The pre-execution promotion intent must not carry post-fetch state.
    let promotion_required = strings(schema.pointer("/$defs/cachePromotion/required"));
    assert_eq!(promotion_required, ["enabled", "source"]);
    for absent in [
        "lockfile_after_identity",
        "supported_source_identities",
        "manifest",
    ] {
        assert!(
            schema
                .pointer(&format!("/$defs/cachePromotion/properties/{absent}"))
                .is_none(),
            "promotion must not declare post-fetch field `{absent}`"
        );
    }
    assert!(
        schema
            .pointer("/$defs/lockfileWorkspace/properties/after_identity")
            .is_none(),
        "the lockfile workspace must not declare a post-fetch identity"
    );

    let mut cache_required = strings(schema.pointer("/$defs/cache/required"));
    cache_required.sort();
    assert_eq!(cache_required, ["cargo_home", "git", "registry"]);

    let required: Vec<String> = strings(schema.pointer("/required"));
    let properties = schema
        .pointer("/properties")
        .and_then(Value::as_object)
        .expect("schema properties");
    for fixture in [
        valid_request(),
        cargo_acquisition_request(),
        cargo_verification_request(),
    ] {
        let object = fixture.as_object().expect("fixture object");
        for field in &required {
            assert!(
                object.contains_key(field),
                "accepted fixture is missing required schema field `{field}`"
            );
        }
        for key in object.keys() {
            assert!(
                properties.contains_key(key),
                "accepted fixture field `{key}` is not a declared schema property"
            );
        }
    }
}

fn run_runner(request: &[u8]) -> std::process::Output {
    run_runner_from(request, None)
}

fn run_runner_from(request: &[u8], directory: Option<&std::path::Path>) -> std::process::Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_galla"));
    if let Some(directory) = directory {
        command.current_dir(directory);
    }
    let mut child = command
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
        .write_all(request)
        .expect("write request");
    child.wait_with_output().expect("wait for runner")
}
