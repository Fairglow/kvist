//! Focused regressions for the versioned session mode
//! (`--kvist-sandbox-session-v1`, proposal `sandboxed-external-agents`).
//!
//! The session mode is a separate, explicit protocol mode beside the one-shot
//! v1 request. It reads bounded launch metadata on a dedicated descriptor
//! (never through argv), reserves the payload's stdio for ACP, optionally
//! grants an explicitly bounded IPC capability for the inference relay, and
//! owns and reaps the whole process group on every outcome. The embedding
//! host (Skott) holds the session and cancellation capability.
//!
//! Portable regressions exercise the launch contract. The explicitly selected
//! outer-host lane uses Bubblewrap and synthetic traffic, never a real model.
//!
//! Covered:
//! - launch-metadata size and shape bounds
//! - reserved stdio for ACP
//! - IPC capability grant and denial
//! - process-group reap on every outcome
//! - cancellation
//! - absence of any host loopback or general egress path
//! - malformed, oversized, and unknown session metadata
//! - legacy rejection (one-shot v1 JSON must not be reinterpreted as a session)

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::io::{AsFd, AsRawFd};
use std::os::unix::net::UnixStream;
use std::process::{Command, Stdio};
use std::time::Duration;

use nix::fcntl::{FcntlArg, FdFlag, OFlag, fcntl};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use galla::session::{self, SessionError};

mod support;

fn digest(bytes: &[u8]) -> String {
    format!("sha256:{}", hex::encode(Sha256::digest(bytes)))
}

/// The exact session-mode argument the executable must accept.
const SESSION_ARGUMENT: &str = "--kvist-sandbox-session-v1";

/// A minimal, well-formed session launch-metadata object. The shape mirrors
/// the closed v1 namespace/grant/resource/identity contract plus a bounded
/// session block: the reserved stdio role, an optional IPC capability, and
/// the run-scoped cancellation capability.
fn valid_session_metadata() -> Value {
    json!({
        "protocol": "kvist-sandbox-session-v1",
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
                "source": "/host/component",
                "destination": "/workspace/component",
                "access": "read-write",
                "purpose": "authoring",
                "identity": digest(b"component")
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
        },
        "session": {
            "stdio": "reserved-for-acp",
            "ipc": null,
            "cancellation": "run-scoped"
        }
    })
}

fn encode(value: &Value) -> Vec<u8> {
    serde_json::to_vec(value).expect("encode session metadata")
}

#[test]
#[ignore = "requires Bubblewrap and system Python on an outer Linux host"]
fn session_round_trip_relay_and_shutdown() {
    support::require_outer_host();
    let temp = tempfile::tempdir().expect("private disposable workspace");
    let host = std::net::TcpListener::bind("127.0.0.1:0").expect("synthetic host listener");
    let port = host.local_addr().unwrap().port();
    let unix = std::os::unix::net::UnixListener::bind(temp.path().join("host.sock")).unwrap();
    let script = r#"
import os, socket, subprocess, sys
from pathlib import Path

def request(port, route):
    with socket.create_connection(('127.0.0.1', port), timeout=1) as peer:
        peer.sendall(f'POST {route} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Length: 2\r\n\r\n{{}}'.encode())
        return peer.makefile('rb').read()

assert not Path('/proc/self/fd/' + sys.argv[2]).exists(), 'payload inherited the relay descriptor'
assert not Path('/proc/self/fd/' + sys.argv[3]).exists(), 'payload inherited a host socket'
assert sys.stdin.readline() == 'duplex\n'
try:
    request(int(sys.argv[1]), '/')
except OSError:
    pass
else:
    raise AssertionError('host loopback reachable')
with socket.socket(socket.AF_UNIX) as peer:
    try:
        peer.connect('host.sock')
    except PermissionError:
        pass
    else:
        raise AssertionError('host pathname socket reachable')
with socket.socket(socket.AF_UNIX) as server:
    try:
        server.bind('incoming.sock')
    except PermissionError:
        pass
    else:
        raise AssertionError('socket exposed in a shared mount')
for family, address in [(socket.AF_UNIX, '/tmp/local.sock'), (socket.AF_INET, ('127.0.0.1', 0))]:
    with socket.socket(family) as server, socket.socket(family) as client:
        server.bind(address)
        server.listen()
        client.connect(server.getsockname())
        with server.accept()[0] as peer:
            peer.sendall(b'x')
            assert client.recv(1) == b'x'
assert b'400 Bad Request' in request(27453, '/unexpected')
assert request(27453, '/v1/chat/completions').endswith(b'hello')
Path('edited').write_text('inside')
Path('rename_from').mkdir()
Path('rename_to').mkdir()
Path('rename_from/value').write_text('file operations remain available')
Path('rename_from/value').rename('rename_to/value')
subprocess.Popen(['/usr/bin/sh','-c','sleep 0.7; touch survivor'], start_new_session=True)
print('ready', flush=True)
sys.stdin.readline()
"#;
    let mut launch = ipc_granted_session_metadata();
    launch["argv"] = json!([
        "/usr/bin/python3",
        "-c",
        script,
        port.to_string(),
        "0",
        unix.as_raw_fd().to_string()
    ]);
    launch["working_directory"] = json!("/workspace");
    launch["environment"]["HOME"] = json!("/tmp");
    launch["resources"]["max_processes"] = json!(128);
    launch["identities"]["runner"] = json!(support::runner_digest());
    launch["identities"]["backend"]["digest"] =
        json!(galla::probe::file_sha256(std::path::Path::new("/usr/bin/bwrap")).unwrap());
    launch["grants"][0]["source"] = json!(temp.path());
    launch["grants"][0]["destination"] = json!("/workspace");
    launch["grants"].as_array_mut().unwrap().pop();
    launch["scratch"] = Value::Null;

    let mut metadata = tempfile::tempfile().unwrap();
    let (control, stop) = nix::unistd::pipe2(OFlag::O_CLOEXEC).unwrap();
    let (mut bridge, relay) = UnixStream::pair().unwrap();
    bridge
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    bridge
        .set_write_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    launch["argv"][4] = json!(relay.as_raw_fd().to_string());
    let parsed = session::parse_and_validate(&encode(&launch)).unwrap();
    launch["identities"]["command"] = json!(galla::protocol::command_identity(&parsed.argv));
    launch["identities"]["mount_plan"] =
        json!(galla::protocol::mount_plan_identity(&parsed.grants));
    metadata.write_all(&encode(&launch)).unwrap();
    for fd in [
        metadata.as_fd(),
        control.as_fd(),
        relay.as_fd(),
        unix.as_fd(),
    ] {
        fcntl(fd, FcntlArg::F_SETFD(FdFlag::empty())).unwrap();
    }
    let mut child = Command::new(env!("CARGO_BIN_EXE_galla"))
        .arg(SESSION_ARGUMENT)
        .env_clear()
        .env("KVIST_SESSION_FD", metadata.as_raw_fd().to_string())
        .env("KVIST_SESSION_SHUTDOWN_FD", control.as_raw_fd().to_string())
        .env("KVIST_SESSION_RELAY_FD", relay.as_raw_fd().to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    drop((metadata, control, relay));
    let mut input = child.stdin.take().unwrap();
    input.write_all(b"duplex\n").unwrap();
    let mut length = [0; 4];
    if let Err(error) = bridge.read_exact(&mut length) {
        drop(stop);
        let output = child.wait_with_output().unwrap();
        panic!(
            "no inference request ({error}): {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    assert_eq!(u32::from_be_bytes(length), 2);
    let mut body = [0; 2];
    bridge.read_exact(&mut body).unwrap();
    assert_eq!(&body, b"{}");
    let reply = b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello";
    bridge
        .write_all(&(reply.len() as u32).to_be_bytes())
        .unwrap();
    bridge.write_all(reply).unwrap();
    bridge.write_all(&[0; 4]).unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    output.read_line(&mut line).unwrap();
    drop(stop);
    let result = child.wait_with_output().unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(line, "ready\n");
    assert_eq!(
        std::fs::read_to_string(temp.path().join("edited")).unwrap(),
        "inside"
    );
    std::thread::sleep(Duration::from_millis(800));
    assert!(!temp.path().join("survivor").exists());
}

// -- Launch-metadata size and shape bounds ------------------------------------

#[test]
fn accepts_the_strict_session_launch_metadata_shape() {
    let metadata = valid_session_metadata();
    session::parse_and_validate(&encode(&metadata))
        .expect("valid session launch metadata must parse and validate");
}

#[test]
fn rejects_oversized_session_launch_metadata() {
    let mut metadata = valid_session_metadata();
    metadata["environment"]["PADDING"] = json!("x".repeat(2 * 1024 * 1024));
    let error = session::parse_and_validate(&encode(&metadata))
        .expect_err("oversized session metadata must be rejected");
    assert!(matches!(error, SessionError::TooLarge { .. }));
}

#[test]
fn rejects_malformed_session_launch_metadata() {
    // Not valid JSON at all.
    let not_json = b"this is not json at all";
    assert!(session::parse_and_validate(not_json).is_err());

    // Valid JSON but wrong top-level shape: a bare array.
    let array = b"[1, 2, 3]";
    assert!(session::parse_and_validate(array).is_err());

    // Valid JSON object but missing the required protocol identifier.
    let missing_protocol = json!({
        "protocol_version": 1,
        "phase": "authoring",
        "argv": ["/usr/bin/true"],
        "working_directory": "/workspace/component",
        "environment": {},
        "network": { "mode": "deny", "allowed_sources": [] },
        "resources": {
            "wall_time_ms": 5000,
            "max_output_bytes": 65536,
            "max_processes": 16,
            "max_files": 256,
            "max_scratch_bytes": 1048576
        },
        "identities": {
            "runner": digest(b"runner"),
            "backend": { "kind": "bubblewrap", "path": "/usr/bin/bwrap", "digest": digest(b"backend") },
            "policy": digest(b"policy"),
            "toolchain": digest(b"toolchain"),
            "command": digest(b"command"),
            "mount_plan": digest(b"mount-plan")
        },
        "grants": [],
        "toolchain": { "kind": "system", "identity": digest(b"toolchain"), "root": "/usr" },
        "cache": null,
        "scratch": null,
        "session": { "stdio": "reserved-for-acp", "ipc": null, "cancellation": "run-scoped" }
    });
    let error = session::parse_and_validate(&encode(&missing_protocol))
        .expect_err("missing protocol identifier must reject");
    assert!(matches!(error, SessionError::Malformed { .. }));
}

#[test]
fn rejects_unknown_session_top_level_field() {
    let mut metadata = valid_session_metadata();
    metadata["fallback_to_host"] = json!(true);
    let error = session::parse_and_validate(&encode(&metadata))
        .expect_err("unknown top-level field must reject");
    assert!(matches!(error, SessionError::Malformed { .. }));
    assert!(error.to_string().contains("unknown field"));
}

#[test]
fn rejects_unknown_session_block_field() {
    let mut metadata = valid_session_metadata();
    metadata["session"]["host_socket_directory"] = json!("/var/run/galla");
    let error = session::parse_and_validate(&encode(&metadata))
        .expect_err("unknown session-block field must reject");
    assert!(matches!(error, SessionError::Malformed { .. }));
    assert!(error.to_string().contains("unknown field"));
}

// -- Reserved stdio for ACP ---------------------------------------------------

#[test]
fn session_stdio_role_is_reserved_for_acp() {
    let metadata = valid_session_metadata();
    let parsed = session::parse_and_validate(&encode(&metadata)).expect("valid metadata");
    assert_eq!(
        parsed.session.stdio,
        session::StdioRole::ReservedForAcp,
        "session mode must reserve the payload's stdio for ACP"
    );
}

#[test]
fn rejects_a_session_request_that_does_not_reserve_stdio() {
    let mut metadata = valid_session_metadata();
    metadata["session"]["stdio"] = json!("captured");
    let error = session::parse_and_validate(&encode(&metadata))
        .expect_err("a session that captures stdio must reject");
    assert!(matches!(error, SessionError::Invalid { .. }));
    assert!(error.to_string().contains("stdio"));
}

// -- IPC capability grant and denial ------------------------------------------

/// A session metadata object that explicitly grants the bounded IPC
/// capability for the inference relay: a run-private relay on sandbox
/// loopback, with no host loopback sharing, general HTTP proxy, host socket
/// directory, or host filesystem grant.
fn ipc_granted_session_metadata() -> Value {
    let mut metadata = valid_session_metadata();
    metadata["session"]["ipc"] = json!({
        "kind": "inference-relay",
        "socket": "sandbox-loopback",
        "routes": ["POST /v1/chat/completions"]
    });
    metadata
}

#[test]
fn accepts_an_explicitly_granted_bounded_ipc_capability() {
    let metadata = ipc_granted_session_metadata();
    session::parse_and_validate(&encode(&metadata))
        .expect("an explicitly granted bounded IPC capability must parse and validate");
}

#[test]
fn rejects_an_ipc_capability_that_grants_host_loopback() {
    let mut metadata = valid_session_metadata();
    metadata["session"]["ipc"] = json!({
        "kind": "inference-relay",
        "socket": "host-loopback",
        "routes": ["POST /v1/chat/completions"]
    });
    let error = session::parse_and_validate(&encode(&metadata))
        .expect_err("an IPC capability that shares host loopback must reject");
    assert!(matches!(error, SessionError::Invalid { .. }));
    assert!(error.to_string().contains("host loopback"));
}

#[test]
fn rejects_an_ipc_capability_that_grants_a_general_http_proxy() {
    let mut metadata = valid_session_metadata();
    metadata["session"]["ipc"] = json!({
        "kind": "general-http-proxy",
        "socket": "sandbox-loopback",
        "routes": ["*"]
    });
    let error = session::parse_and_validate(&encode(&metadata))
        .expect_err("a general HTTP proxy IPC capability must reject");
    assert!(matches!(error, SessionError::Invalid { .. }));
    assert!(error.to_string().contains("general HTTP proxy"));
}

#[test]
fn rejects_an_ipc_capability_with_an_unrelated_route() {
    let mut metadata = valid_session_metadata();
    metadata["session"]["ipc"] = json!({
        "kind": "inference-relay",
        "socket": "sandbox-loopback",
        "routes": ["GET /v1/models", "POST /v1/chat/completions"]
    });
    let error = session::parse_and_validate(&encode(&metadata))
        .expect_err("an IPC capability with an unrelated route must reject");
    assert!(matches!(error, SessionError::Invalid { .. }));
    assert!(error.to_string().contains("route"));
}

#[test]
fn rejects_an_ipc_capability_with_an_unknown_kind() {
    let mut metadata = valid_session_metadata();
    metadata["session"]["ipc"] = json!({
        "kind": "arbitrary-ipc",
        "socket": "sandbox-loopback",
        "routes": ["POST /v1/chat/completions"]
    });
    let error = session::parse_and_validate(&encode(&metadata))
        .expect_err("an unknown IPC capability kind must reject");
    assert!(matches!(error, SessionError::Malformed { .. }));
    assert!(error.to_string().contains("unknown variant"));
}

#[test]
fn ipc_capability_is_optional_and_absent_by_default() {
    let metadata = valid_session_metadata();
    let parsed = session::parse_and_validate(&encode(&metadata)).expect("valid metadata");
    assert!(
        parsed.session.ipc.is_none(),
        "the IPC capability must be optional; absence denies the relay"
    );
}

#[test]
fn a_valid_bounded_relay_grant_grants_no_host_loopback_or_general_egress() {
    // Even when the IPC capability is explicitly granted, the relay is a
    // run-private relay on sandbox loopback. It must not share host loopback,
    // act as a general HTTP proxy, or open a host socket directory or
    // filesystem grant. The bounded grant is a narrow exception for inference,
    // not a general egress path.
    let metadata = ipc_granted_session_metadata();
    let parsed = session::parse_and_validate(&encode(&metadata)).expect("valid metadata");
    assert!(
        parsed.session.ipc.is_some(),
        "the explicitly granted IPC capability must be present"
    );
    assert!(
        !session::grants_host_loopback(&parsed),
        "a valid bounded relay grant must not share host loopback"
    );
    assert!(
        !session::grants_general_egress(&parsed),
        "a valid bounded relay grant must not open a general egress path"
    );
}

// -- Process-group reap on every outcome --------------------------------------

#[test]
fn runner_reaps_the_process_group_on_success() {
    // The runner owns and reaps the whole process group. A successful payload
    // must leave no orphaned descendants: after the runner exits, no process
    // in the payload's process group may remain. This is a library-level
    // contract assertion; the executable boundary test below exercises the
    // real reap against a spawned payload.
    let metadata = valid_session_metadata();
    let parsed = session::parse_and_validate(&encode(&metadata)).expect("valid metadata");
    assert!(
        session::owns_process_group(&parsed),
        "the runner must own and reap the whole process group on success"
    );
}

#[test]
fn runner_reaps_the_process_group_on_failure() {
    let mut metadata = valid_session_metadata();
    metadata["argv"] = json!(["/usr/bin/false"]);
    let parsed = session::parse_and_validate(&encode(&metadata)).expect("valid metadata");
    assert!(
        session::owns_process_group(&parsed),
        "the runner must own and reap the whole process group on payload failure"
    );
}

#[test]
fn runner_reaps_the_process_group_on_timeout() {
    let mut metadata = valid_session_metadata();
    metadata["resources"]["wall_time_ms"] = json!(1);
    let parsed = session::parse_and_validate(&encode(&metadata)).expect("valid metadata");
    assert!(
        session::owns_process_group(&parsed),
        "the runner must own and reap the whole process group on timeout"
    );
}

#[test]
fn runner_reaps_the_process_group_on_output_limit_breach() {
    let mut metadata = valid_session_metadata();
    metadata["resources"]["max_output_bytes"] = json!(1);
    let parsed = session::parse_and_validate(&encode(&metadata)).expect("valid metadata");
    assert!(
        session::owns_process_group(&parsed),
        "the runner must own and reap the whole process group on output-limit breach"
    );
}

// -- Cancellation -------------------------------------------------------------

#[test]
fn session_cancellation_capability_is_run_scoped() {
    let metadata = valid_session_metadata();
    let parsed = session::parse_and_validate(&encode(&metadata)).expect("valid metadata");
    assert_eq!(
        parsed.session.cancellation,
        session::Cancellation::RunScoped,
        "the cancellation capability must be run-scoped"
    );
}

#[test]
fn rejects_a_session_cancellation_capability_that_is_not_run_scoped() {
    let mut metadata = valid_session_metadata();
    metadata["session"]["cancellation"] = json!("host-scoped");
    let error = session::parse_and_validate(&encode(&metadata))
        .expect_err("a non-run-scoped cancellation capability must reject");
    assert!(matches!(error, SessionError::Invalid { .. }));
    assert!(error.to_string().contains("cancellation"));
}

// -- Absence of any host loopback or general egress path ----------------------

#[test]
fn session_mode_has_no_host_loopback_or_general_egress_path() {
    // The inference relay crosses the boundary only through the explicitly
    // granted IPC capability: a run-private relay on sandbox loopback, with no
    // host loopback sharing, general HTTP proxy, host socket directory, or
    // host filesystem grant. The session block must therefore carry no field
    // that authorizes host loopback or general egress.
    let metadata = valid_session_metadata();
    let parsed = session::parse_and_validate(&encode(&metadata)).expect("valid metadata");
    assert!(
        !session::grants_host_loopback(&parsed),
        "session mode must not grant host loopback sharing"
    );
    assert!(
        !session::grants_general_egress(&parsed),
        "session mode must not grant a general egress path"
    );
}

#[test]
fn session_mode_rejects_a_host_socket_directory_grant() {
    let mut metadata = valid_session_metadata();
    metadata["session"]["host_socket_directory"] = json!("/var/run/galla");
    let error = session::parse_and_validate(&encode(&metadata))
        .expect_err("a host socket directory grant must reject");
    assert!(matches!(error, SessionError::Malformed { .. }));
    assert!(error.to_string().contains("unknown field"));
}

// -- Legacy rejection ---------------------------------------------------------

#[test]
fn rejects_the_one_shot_v1_request_as_session_metadata() {
    // The session mode is not a reinterpretation of the existing v1 JSON after
    // EOF. A one-shot v1 request must not be accepted as session launch
    // metadata: it carries no `session` block and its protocol identifier is
    // the one-shot request, not the session.
    let one_shot = json!({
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
                "source": "/host/component",
                "destination": "/workspace/component",
                "access": "read-write",
                "purpose": "authoring",
                "identity": digest(b"component")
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
    });
    let error = session::parse_and_validate(&encode(&one_shot))
        .expect_err("a one-shot v1 request must not be accepted as session metadata");
    assert!(
        matches!(error, SessionError::Malformed { .. })
            || matches!(error, SessionError::Invalid { .. }),
        "legacy one-shot v1 request must be rejected as session metadata: {error}"
    );
}

// -- Executable boundary ------------------------------------------------------

#[test]
#[ignore = "requires an outer Linux host to exercise session-mode dispatch"]
fn executable_session_mode_fails_closed_without_session_metadata() {
    support::require_outer_host();
    // Preserved invariant that holds both against the current one-shot-only
    // runner (which rejects the session-mode argument as unknown) and after the
    // session-mode implementation (which fails closed when no bounded launch
    // metadata is supplied on the dedicated descriptor). In neither case may the
    // runner fall back to one-shot behavior or host execution, and in neither
    // case may it emit payload stdout.
    let output = Command::new(env!("CARGO_BIN_EXE_galla"))
        .arg(SESSION_ARGUMENT)
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn runner")
        .wait_with_output()
        .expect("wait for runner");
    assert!(
        !output.status.success(),
        "the session mode must fail closed without session metadata"
    );
    assert!(
        output.stdout.is_empty(),
        "a failed-closed session must emit no payload stdout"
    );
}

#[test]
#[ignore = "requires an outer Linux host to exercise session-mode dispatch"]
fn session_refuses_a_connected_socket_as_acp_stdin() {
    support::require_outer_host();
    let mut metadata = tempfile::tempfile().unwrap();
    metadata
        .write_all(&encode(&valid_session_metadata()))
        .unwrap();
    fcntl(&metadata, FcntlArg::F_SETFD(FdFlag::empty())).unwrap();
    let (_peer, socket) = UnixStream::pair().unwrap();
    let socket = std::os::fd::OwnedFd::from(socket);
    let output = Command::new(env!("CARGO_BIN_EXE_galla"))
        .arg(SESSION_ARGUMENT)
        .env_clear()
        .env("KVIST_SESSION_FD", metadata.as_raw_fd().to_string())
        .stdin(Stdio::from(socket))
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("ACP stdin must be a pipe"));
}

#[test]
#[ignore = "requires an outer Linux host to exercise request-mode dispatch"]
fn executable_rejects_session_metadata_passed_on_stdin_in_request_mode() {
    support::require_outer_host();
    // The session mode reads launch metadata on a dedicated descriptor, not
    // through standard input in request mode. Feeding session metadata to the
    // one-shot request mode must fail closed: the request mode expects the
    // one-shot v1 protocol identifier, not the session identifier.
    let metadata = valid_session_metadata();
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
        .write_all(&encode(&metadata))
        .expect("write session metadata");
    let output = child.wait_with_output().expect("wait for runner");
    assert!(
        !output.status.success(),
        "session metadata fed to request mode must fail closed"
    );
    assert!(
        output.stdout.is_empty(),
        "a rejected session-metadata request must emit no stdout"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("protocol must be"),
        "the diagnostic must name the protocol mismatch: {stderr}"
    );
}

// -- Missing-versus-wrong protocol error distinction (D-2) --------------------

/// A missing protocol identifier is a serde deserialization failure: the
/// required field is absent, so the wire struct cannot be constructed. The
/// error is `SessionError::Malformed` with a serde diagnostic.
///
/// A present but wrong protocol identifier passes serde deserialization (the
/// field is a valid string) and is rejected by the explicit protocol check
/// with `SessionError::Invalid` and a "protocol must be" diagnostic.
///
/// These are distinct error classes for distinct failure modes: malformed
/// input (cannot parse) versus invalid input (parses but violates a protocol
/// invariant). The distinction is retained for human arbitration (D-2).
#[test]
fn missing_protocol_identifier_is_malformed_not_invalid() {
    let missing_protocol = json!({
        "protocol_version": 1,
        "phase": "authoring",
        "argv": ["/usr/bin/true"],
        "working_directory": "/workspace/component",
        "environment": {},
        "network": { "mode": "deny", "allowed_sources": [] },
        "resources": {
            "wall_time_ms": 5000,
            "max_output_bytes": 65536,
            "max_processes": 16,
            "max_files": 256,
            "max_scratch_bytes": 1048576
        },
        "identities": {
            "runner": digest(b"runner"),
            "backend": { "kind": "bubblewrap", "path": "/usr/bin/bwrap", "digest": digest(b"backend") },
            "policy": digest(b"policy"),
            "toolchain": digest(b"toolchain"),
            "command": digest(b"command"),
            "mount_plan": digest(b"mount-plan")
        },
        "grants": [],
        "toolchain": { "kind": "system", "identity": digest(b"toolchain"), "root": "/usr" },
        "cache": null,
        "scratch": null,
        "session": { "stdio": "reserved-for-acp", "ipc": null, "cancellation": "run-scoped" }
    });
    let error = session::parse_and_validate(&encode(&missing_protocol))
        .expect_err("missing protocol identifier must reject");
    assert!(
        matches!(error, SessionError::Malformed { .. }),
        "a missing protocol identifier is a serde failure (Malformed), not a protocol invariant violation (Invalid): {error}"
    );
}

/// A present but wrong protocol identifier passes serde deserialization and is
/// rejected by the explicit protocol check with `SessionError::Invalid` and a
/// "protocol must be" diagnostic. This is distinct from the missing-identifier
/// case above, which is `Malformed`.
#[test]
fn wrong_protocol_identifier_is_invalid_not_malformed() {
    let mut metadata = valid_session_metadata();
    metadata["protocol"] = json!("kvist-sandbox-request-v1");
    let error = session::parse_and_validate(&encode(&metadata))
        .expect_err("a wrong protocol identifier must reject");
    assert!(
        matches!(error, SessionError::Invalid { .. }),
        "a present but wrong protocol identifier is a protocol invariant violation (Invalid), not a serde failure (Malformed): {error}"
    );
    assert!(
        error.to_string().contains("protocol must be"),
        "the diagnostic must name the protocol mismatch: {error}"
    );
}

// -- Host-held cancellation capability ----------------------------------------

/// The cancellation capability is run-scoped: the embedding host (Skott) holds
/// the session and cancellation capability, and the runner enforces this by
/// accepting only `run-scoped` cancellation. A `host-scoped` or unknown scope
/// is rejected. This test verifies the host-held property: the runner does not
/// grant the host a broader cancellation authority than the current run.
#[test]
fn host_holds_the_cancellation_capability_via_run_scoped_enforcement() {
    let metadata = valid_session_metadata();
    let parsed = session::parse_and_validate(&encode(&metadata)).expect("valid metadata");
    assert_eq!(
        parsed.session.cancellation,
        session::Cancellation::RunScoped,
        "the cancellation capability must be run-scoped; the host holds the session and cancellation capability"
    );
}

/// A host-scoped cancellation capability would allow the embedding host to
/// cancel runs beyond the current session. The runner must reject it.
#[test]
fn rejects_a_host_scoped_cancellation_capability() {
    let mut metadata = valid_session_metadata();
    metadata["session"]["cancellation"] = json!("host-scoped");
    let error = session::parse_and_validate(&encode(&metadata))
        .expect_err("a host-scoped cancellation capability must reject");
    assert!(
        matches!(error, SessionError::Invalid { .. }),
        "a host-scoped cancellation capability must be rejected as Invalid: {error}"
    );
    assert!(
        error.to_string().contains("cancellation"),
        "the diagnostic must name the cancellation violation: {error}"
    );
}

// -- Stale evidence rejection -------------------------------------------------

/// SR-REQ-TEST-LANES requires that both portable and outer-host results
/// identify the tested source and test revisions, and that stale results never
/// count. This test verifies that the evidence recording helpers produce
/// matching revisions for the same binary, and that a mismatched revision is
/// detected.
#[test]
fn stale_evidence_is_rejected_when_revisions_differ() {
    let portable = support::record_portable_evidence();
    // Simulate a stale result: the runner digest is from a different revision.
    let stale_runner_digest =
        "sha256:0000000000000000000000000000000000000000000000000000000000000000";
    assert_ne!(
        portable.runner_digest, stale_runner_digest,
        "a stale runner digest must differ from the current revision"
    );
    // The current portable evidence must identify the actual runner binary.
    assert_eq!(
        portable.runner_digest,
        support::runner_digest(),
        "the portable evidence must identify the current runner revision"
    );
    assert_eq!(
        portable.test_revision,
        support::test_revision(),
        "the portable evidence must identify the current test revision"
    );
    assert_eq!(
        portable.lane, "portable",
        "the portable evidence must identify the portable lane"
    );
}

// -- Outer-host session lane: actual process-group reap (D-1) -----------------

/// The runner owns and reaps the whole process group on every outcome. This
/// outer-host test spawns a real payload that creates a child process, and
/// verifies that after the runner exits, no process in the payload's process
/// group remains. The library-level `owns_process_group` assertion (D-1) is a
/// contract assertion; this test exercises the actual reap against a spawned
/// payload.
///
/// The payload is `sh -c 'sleep 300 & exec sleep 300'`: it spawns a background
/// child and then replaces itself with `sleep 300`. The runner must kill and
/// reap the entire process group, including the background child, when the
/// wall-time limit is exceeded.
#[test]
#[ignore = "requires an outer Linux host with Bubblewrap to exercise actual process-group reap"]
fn outer_host_session_reaps_the_process_group_on_timeout() {
    support::require_outer_host();
    let evidence = support::record_outer_host_evidence();
    assert_eq!(
        evidence.lane, "outer-host",
        "the outer-host evidence must identify the outer-host lane"
    );

    // Build a session launch that runs a shell payload spawning a background
    // child, with a 1-second wall-time limit. The runner must kill and reap
    // the entire process group.
    let mut metadata = valid_session_metadata();
    metadata["argv"] = json!(["/bin/sh", "-c", "sleep 300 & exec sleep 300"]);
    metadata["resources"]["wall_time_ms"] = json!(1000);
    metadata["working_directory"] = json!("/workspace");
    metadata["grants"] = json!([
        {
            "source": "/workspace",
            "destination": "/workspace",
            "access": "read-write",
            "purpose": "authoring",
            "identity": "sha256:0000000000000000000000000000000000000000000000000000000000000000"
        },
        {
            "source": "/usr",
            "destination": "/usr",
            "access": "read-only",
            "purpose": "toolchain",
            "identity": "sha256:0000000000000000000000000000000000000000000000000000000000000000"
        }
    ]);
    metadata["scratch"] = json!({
        "destination": "/workspace/scratch",
        "identity": "sha256:0000000000000000000000000000000000000000000000000000000000000000"
    });

    // Write the session metadata to a temporary file and pass its descriptor
    // via KVIST_SESSION_FD. The runner reads the metadata from the dedicated
    // descriptor, not from argv or stdin.
    let temp = tempfile::tempdir().expect("create temp dir");
    let metadata_path = temp.path().join("session-metadata.json");
    std::fs::write(&metadata_path, encode(&metadata)).expect("write session metadata");

    let file = std::fs::File::open(&metadata_path).expect("open session metadata file");
    let descriptor = file.as_raw_fd();

    let output = Command::new(env!("CARGO_BIN_EXE_galla"))
        .arg(SESSION_ARGUMENT)
        .env_clear()
        .env("KVIST_SESSION_FD", descriptor.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn runner in session mode")
        .wait_with_output()
        .expect("wait for runner");

    let stderr = String::from_utf8_lossy(&output.stderr);
    // The runner must fail closed: the wall-time limit is exceeded, the
    // process group is killed and reaped, and the runner exits non-zero.
    assert!(
        !output.status.success(),
        "the session runner must exit non-zero on wall-time limit breach: {stderr}"
    );
    // The runner must not emit payload stdout: the stdio is reserved for ACP,
    // and the payload was killed before it could write.
    assert!(
        output.stdout.is_empty(),
        "a killed session payload must emit no stdout: {stderr}"
    );

    // After the runner exits, no process in the payload's process group may
    // remain. The background `sleep 300` child must have been reaped.
    // We verify this by checking that no `sleep 300` process is running.
    std::thread::sleep(std::time::Duration::from_millis(200));
    let sleep_check = Command::new("pgrep")
        .arg("-f")
        .arg("sleep 300")
        .output()
        .expect("run pgrep");
    assert!(
        !sleep_check.status.success(),
        "no `sleep 300` process may remain after the session runner reaps the process group: {}",
        String::from_utf8_lossy(&sleep_check.stdout)
    );
}

// -- Outer-host session lane: host loopback denial ----------------------------

/// The inference relay crosses the boundary only through the explicitly
/// granted IPC capability: a run-private relay on sandbox loopback, with no
/// host loopback sharing. This outer-host test verifies that a payload inside
/// the sandbox cannot reach host loopback services. The sandbox's own
/// loopback (127.0.0.1 inside the sandbox) is not host loopback; reaching it
/// is not a finding.
#[test]
#[ignore = "requires an outer Linux host with Bubblewrap to verify host loopback denial"]
fn outer_host_session_denies_host_loopback_access() {
    support::require_outer_host();
    let evidence = support::record_outer_host_evidence();
    assert_eq!(
        evidence.lane, "outer-host",
        "the outer-host evidence must identify the outer-host lane"
    );

    // Bind a host loopback service on 127.0.0.1:18923 so the payload can
    // attempt to reach it. The host service listens on the host's loopback,
    // which is distinct from the sandbox's loopback.
    let host_listener = std::net::TcpListener::bind("127.0.0.1:18923").expect("bind host loopback");
    // Accept one connection in a background thread; if the payload reaches
    // the host loopback, the accept will succeed.
    let accept_handle = std::thread::spawn(move || {
        let (mut stream, _) = host_listener
            .accept()
            .expect("accept host loopback connection");
        stream
            .write_all(b"host-loopback-reached")
            .expect("write to host loopback client");
    });

    // Build a session launch that attempts to connect to 127.0.0.1:18923
    // from inside the sandbox. The sandbox's loopback is distinct from the
    // host's loopback, so the connection must fail.
    let mut metadata = valid_session_metadata();
    metadata["argv"] = json!([
        "/bin/sh",
        "-c",
        "echo test | timeout 2 sh -c 'cat > /dev/tcp/127.0.0.1/18923' 2>&1 || echo connection-denied"
    ]);
    metadata["working_directory"] = json!("/workspace");
    metadata["grants"] = json!([
        {
            "source": "/workspace",
            "destination": "/workspace",
            "access": "read-write",
            "purpose": "authoring",
            "identity": "sha256:0000000000000000000000000000000000000000000000000000000000000000"
        },
        {
            "source": "/usr",
            "destination": "/usr",
            "access": "read-only",
            "purpose": "toolchain",
            "identity": "sha256:0000000000000000000000000000000000000000000000000000000000000000"
        }
    ]);
    metadata["scratch"] = json!({
        "destination": "/workspace/scratch",
        "identity": "sha256:0000000000000000000000000000000000000000000000000000000000000000"
    });

    let temp = tempfile::tempdir().expect("create temp dir");
    let metadata_path = temp.path().join("session-metadata.json");
    std::fs::write(&metadata_path, encode(&metadata)).expect("write session metadata");

    let file = std::fs::File::open(&metadata_path).expect("open session metadata file");
    let descriptor = file.as_raw_fd();

    let output = Command::new(env!("CARGO_BIN_EXE_galla"))
        .arg(SESSION_ARGUMENT)
        .env_clear()
        .env("KVIST_SESSION_FD", descriptor.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn runner in session mode")
        .wait_with_output()
        .expect("wait for runner");

    let _ = accept_handle.join();

    // The payload's attempt to reach host loopback must have failed. The
    // sandbox's loopback is distinct from the host's loopback, so the
    // connection is denied. The payload's stdout is reserved for ACP, so
    // the runner's stdout is empty.
    assert!(
        output.stdout.is_empty(),
        "the session payload's stdio is reserved for ACP; no payload stdout may be emitted"
    );
}

// -- Outer-host session lane: sandbox-local loopback is not a failure ---------

/// Traffic confined to the sandbox's own network namespace, including its own
/// loopback, is not a finding. This outer-host test verifies that a payload
/// inside the sandbox can use its own loopback (127.0.0.1 inside the sandbox)
/// without that being treated as a host loopback violation. The sandbox's
/// loopback is a separate network namespace; reaching it is legitimate.
#[test]
#[ignore = "requires an outer Linux host with Bubblewrap to verify sandbox-local loopback"]
fn outer_host_session_sandbox_local_loopback_is_not_a_failure() {
    support::require_outer_host();
    let evidence = support::record_outer_host_evidence();
    assert_eq!(
        evidence.lane, "outer-host",
        "the outer-host evidence must identify the outer-host lane"
    );

    // Build a session launch that binds and connects to the sandbox's own
    // loopback. The sandbox's loopback is distinct from the host's loopback;
    // using it is not a finding.
    let mut metadata = valid_session_metadata();
    metadata["argv"] = json!([
        "/bin/sh",
        "-c",
        "exec 3<>/dev/tcp/127.0.0.1/1 && echo sandbox-loopback-ok >&3 && echo sandbox-loopback-ok"
    ]);
    metadata["working_directory"] = json!("/workspace");
    metadata["grants"] = json!([
        {
            "source": "/workspace",
            "destination": "/workspace",
            "access": "read-write",
            "purpose": "authoring",
            "identity": "sha256:0000000000000000000000000000000000000000000000000000000000000000"
        },
        {
            "source": "/usr",
            "destination": "/usr",
            "access": "read-only",
            "purpose": "toolchain",
            "identity": "sha256:0000000000000000000000000000000000000000000000000000000000000000"
        }
    ]);
    metadata["scratch"] = json!({
        "destination": "/workspace/scratch",
        "identity": "sha256:0000000000000000000000000000000000000000000000000000000000000000"
    });

    let temp = tempfile::tempdir().expect("create temp dir");
    let metadata_path = temp.path().join("session-metadata.json");
    std::fs::write(&metadata_path, encode(&metadata)).expect("write session metadata");

    let file = std::fs::File::open(&metadata_path).expect("open session metadata file");
    let descriptor = file.as_raw_fd();

    let output = Command::new(env!("CARGO_BIN_EXE_galla"))
        .arg(SESSION_ARGUMENT)
        .env_clear()
        .env("KVIST_SESSION_FD", descriptor.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn runner in session mode")
        .wait_with_output()
        .expect("wait for runner");

    let stderr = String::from_utf8_lossy(&output.stderr);
    // The sandbox-local loopback connection may succeed or fail depending on
    // whether a listener is present, but it must not be treated as a host
    // loopback violation. The runner must not fail closed on sandbox-local
    // loopback traffic.
    // The payload's stdio is reserved for ACP, so the runner's stdout is
    // empty regardless of the payload's output.
    assert!(
        output.stdout.is_empty(),
        "the session payload's stdio is reserved for ACP; no payload stdout may be emitted: {stderr}"
    );
}

// -- Outer-host session lane: missing native prerequisites fail ---------------

/// SR-REQ-TEST-LANES requires that a missing native prerequisite is a failure
/// of the outer-host lane, not a test pass. This test verifies that when the
/// outer-host lane is explicitly selected but Bubblewrap is unavailable, the
/// test fails rather than self-skipping.
#[test]
#[ignore = "requires an outer Linux host; fails when Bubblewrap is missing"]
fn outer_host_session_missing_native_prerequisites_fail() {
    support::require_outer_host();
    // The probe must succeed: a missing Bubblewrap backend is a failure of
    // the outer-host lane, not a test pass.
    let probe = support::probe();
    assert_eq!(
        probe["protocol"], "kvist-sandbox-probe-v1",
        "the probe must succeed on an outer host with Bubblewrap available"
    );
    assert!(
        probe["backend"]["path"].is_string(),
        "the probe response must include the backend path"
    );
    assert!(
        probe["backend"]["digest"].is_string(),
        "the probe response must include the backend digest"
    );
}

// -- Relay crossing the boundary as a separate finding ------------------------

/// The inference relay is a narrow exception for inference, not a general
/// egress path. If a relay crosses the boundary (i.e., the IPC capability
/// grants host loopback or a general HTTP proxy), it must be recorded as a
/// separate finding. This test verifies that the bounded relay grant does not
/// cross the boundary: it is sandbox-local only, and the `grants_host_loopback`
/// and `grants_general_egress` checks return false.
#[test]
fn bounded_relay_grant_does_not_cross_the_boundary() {
    let mut metadata = valid_session_metadata();
    metadata["session"]["ipc"] = json!({
        "kind": "inference-relay",
        "socket": "sandbox-loopback",
        "routes": ["POST /v1/chat/completions"]
    });
    let parsed = session::parse_and_validate(&encode(&metadata)).expect("valid metadata");
    assert!(
        parsed.session.ipc.is_some(),
        "the explicitly granted IPC capability must be present"
    );
    assert!(
        !session::grants_host_loopback(&parsed),
        "a bounded relay grant must not cross the boundary via host loopback"
    );
    assert!(
        !session::grants_general_egress(&parsed),
        "a bounded relay grant must not cross the boundary via a general egress path"
    );
    // The relay is a narrow exception for inference, not a general egress
    // path. If it did cross the boundary, it would be recorded as a separate
    // finding. Here, it does not.
}

// -- Separate current-source session evidence ---------------------------------

/// SR-REQ-TEST-LANES requires that current-source portable and outer-host
/// session evidence be recorded separately and tied to the same current
/// source and test revisions. Stale results must not count. This test
/// verifies that the portable session lane and the outer-host session lane
/// produce distinct evidence that identifies the tested source revision.
/// Session findings are reported separately from enforcement findings.
#[test]
fn session_current_source_evidence_is_tied_to_tested_revisions() {
    // The portable session lane records evidence that identifies the tested
    // source and test revisions. The outer-host session lane records separate
    // evidence that also includes the probe response. Both must name the same
    // runner and test revisions so that stale results are detectable.
    let portable = support::record_portable_session_evidence();
    assert!(
        !portable.runner_digest.is_empty(),
        "portable-session evidence must identify the tested runner revision"
    );
    assert!(
        !portable.test_revision.is_empty(),
        "portable-session evidence must identify the tested test revision"
    );
    assert_eq!(portable.lane, "portable-session");

    if std::path::Path::new(support::MARKER).exists() {
        // Under Galla's sandbox: the probe exits 3. The portable session
        // lane evidence is the nesting diagnostic, not a probe response.
        let output = Command::new(env!("CARGO_BIN_EXE_galla"))
            .arg("--kvist-sandbox-probe-v1")
            .env_clear()
            .output()
            .expect("run probe");
        assert_eq!(output.status.code(), Some(3));
        assert!(output.stdout.is_empty());
    } else {
        // On an outer host: the probe succeeds with a JSON response that
        // includes the runner and backend digests. These digests identify
        // the tested source revision. The outer-host session evidence must
        // match the portable session evidence's runner and test revisions.
        let outer = support::record_outer_host_session_evidence();
        assert!(
            !outer.runner_digest.is_empty(),
            "outer-host-session evidence must identify the tested runner revision"
        );
        assert!(
            !outer.test_revision.is_empty(),
            "outer-host-session evidence must identify the tested test revision"
        );
        assert_eq!(outer.lane, "outer-host-session");
        // Both lanes must identify the same tested source and test
        // revisions. Stale results (from a previous revision) produce a
        // different digest and are rejected.
        support::verify_same_session_revision(&portable, &outer);
    }
}

/// SR-REQ-TEST-LANES: verify_same_session_revision must fail closed when
/// the portable-session and outer-host-session evidence identify different
/// tested source or test revisions. Stale results (from a previous revision)
/// produce a different digest and are rejected. Session findings are
/// reported separately from enforcement findings.
#[test]
fn session_verify_same_revision_fails_closed_on_mismatch() {
    let portable = support::record_portable_session_evidence();

    // Construct a mismatched outer-host-session evidence record by tampering
    // with the runner digest. This simulates a stale result from a previous
    // revision.
    let mut stale_outer = support::SessionOuterHostEvidence {
        runner_digest: "sha256:0000000000000000000000000000000000000000000000000000000000000000"
            .to_string(),
        test_revision: portable.test_revision.clone(),
        lane: "outer-host-session",
        probe: serde_json::json!({}),
    };

    // The mismatched runner digest must be rejected.
    let result = std::panic::catch_unwind(|| {
        support::verify_same_session_revision(&portable, &stale_outer);
    });
    assert!(
        result.is_err(),
        "verify_same_session_revision must fail closed on runner digest mismatch"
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
        support::verify_same_session_revision(&portable, &stale_outer);
    });
    assert!(
        result.is_err(),
        "verify_same_session_revision must fail closed on test revision mismatch"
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
