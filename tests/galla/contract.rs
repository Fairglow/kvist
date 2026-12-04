use galla::validation::parse_and_validate;
use serde_json::json;
use sha2::{Digest, Sha256};

fn digest(bytes: impl AsRef<[u8]>) -> String {
    format!("sha256:{}", hex::encode(Sha256::digest(bytes)))
}

/// CONTRACT.md network invariant and "Data and schemas" publish the network
/// profile as "`deny` with no allowed sources" being the only accepted policy
/// (see also REQUIREMENTS.md SR-REQ-PROTOCOL-BOUNDARY: network capability is
/// "`deny` with no sources"). This test holds a valid version-one request
/// fixed and varies only the network declaration:
///
/// 1. `deny` with an empty `allowed_sources` list must be admitted.
/// 2. Any other network mode must be rejected (unknown variants fail strict
///    parsing per SR-REQ-PROTOCOL-BOUNDARY).
/// 3. `deny` with a populated `allowed_sources` list must be rejected,
///    even when the entry carries a correctly domain-separated identity.
#[test]
fn contract_deny_egress() -> Result<(), serde_json::Error> {
    let request = json!({
        "protocol": "kvist-sandbox-request-v1",
        "protocol_version": 1,
        "phase": "authoring",
        "argv": ["/usr/bin/true"],
        "working_directory": "/workspace/component",
        "environment": {},
        "network": { "mode": "deny", "allowed_sources": [] },
        "resources": {
            "wall_time_ms": 1000,
            "max_output_bytes": 4096,
            "max_processes": 8,
            "max_files": 64,
            "max_scratch_bytes": 1048576
        },
        "identities": {
            "runner": digest("runner"),
            "backend": {
                "kind": "bubblewrap",
                "path": "/usr/bin/bwrap",
                "digest": digest("backend")
            },
            "policy": digest("policy"),
            "toolchain": digest("system toolchain"),
            "command": digest("command"),
            "mount_plan": digest("mount plan")
        },
        "grants": [
            {
                "source": "/host/component",
                "destination": "/workspace/component",
                "access": "read-write",
                "purpose": "authoring",
                "identity": digest("component")
            },
            {
                "source": "/host/scratch",
                "destination": "/workspace/scratch",
                "access": "read-write",
                "purpose": "scratch",
                "identity": digest("scratch")
            }
        ],
        "toolchain": {
            "kind": "system",
            "identity": digest("system toolchain"),
            "root": "/usr"
        },
        "cache": null,
        "scratch": {
            "destination": "/workspace/scratch",
            "identity": digest("scratch")
        }
    });

    let admission = parse_and_validate(&serde_json::to_vec(&request)?);
    assert!(
        admission.is_ok(),
        "deny with no allowed sources must be admitted: {:?}",
        admission.err()
    );

    let mut unsupported_mode = request.clone();
    unsupported_mode["network"]["mode"] = json!("allow");
    assert!(
        parse_and_validate(&serde_json::to_vec(&unsupported_mode)?).is_err(),
        "an unsupported network mode must be rejected"
    );

    // Populated `allowed_sources` under `deny`: the entry is well-formed and
    // carries the domain-separated `kvist/cargo-registry/v1` identity
    // (CONTRACT.md "Data and schemas"), so rejection must come from the
    // deny-only network profile itself, not from a malformed source.
    let name = "example";
    let index = "https://index.example.invalid";
    let download = "https://download.example.invalid";
    let mut populated_sources = request;
    populated_sources["network"]["allowed_sources"] = json!([{
        "kind": "cargo-registry",
        "name": name,
        "index_origin": index,
        "download_origin": download,
        "identity": digest(format!("kvist/cargo-registry/v1\0{name}{index}{download}"))
    }]);
    assert!(
        parse_and_validate(&serde_json::to_vec(&populated_sources)?).is_err(),
        "deny with a populated source list must be rejected"
    );
    Ok(())
}
