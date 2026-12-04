//! Public-contract tests for `galla`, authored from `CONTRACT.md` and
//! `REQUIREMENTS.md` only. Per SR-REQ-TEST-LANES (REQUIREMENTS.md:139-148) this
//! lane is portable: it exercises request admission through the public Rust API
//! and the public CLI's rejection path (which fails closed before any sandbox
//! launch), and never requires an outer Linux host.

use galla::validation::parse_and_validate;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

fn digest(bytes: impl AsRef<[u8]>) -> String {
    format!("sha256:{}", hex::encode(Sha256::digest(bytes)))
}

/// A version-one `kvist-sandbox-request-v1` request that satisfies every other
/// published clause of CONTRACT.md "Data and schemas": disjoint execution phase,
/// bounded argv with a canonical absolute `argv[0]`, canonical absolute working
/// directory, typed environment allowlist, bounded resource caps,
/// approval-bound identities, typed path grants, a `system` toolchain, and an
/// explicit scratch descriptor.
///
/// Callers vary nothing but the network declaration, so any admission result is
/// attributable to the field under test.
fn baseline_request() -> Value {
    json!({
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
    })
}

fn admit(request: &Value) -> Result<(), String> {
    let bytes = serde_json::to_vec(request).expect("baseline request serializes");
    parse_and_validate(&bytes)
        .map(|_| ())
        .map_err(|error| error.to_string())
}

/// CONTRACT.md:5-9 states that `network.mode = "deny"` with an empty
/// `allowed_sources` is the only accepted network policy, and CONTRACT.md:148
/// publishes the network profile as "`deny` with no allowed sources".
/// SR-REQ-PROTOCOL-BOUNDARY (REQUIREMENTS.md:160-173) narrows the same profile
/// to "`deny` with no sources" and requires strict parsing of the closed
/// version-one request.
///
/// With the request held fixed, this admits the baseline and rejects both
/// another network mode and `deny` carrying a populated source list.
#[test]
fn contract_deny_egress() {
    // 1. Baseline: `deny` with an empty `allowed_sources` list is admitted.
    //    Asserting this first keeps a malformed baseline from masking the
    //    rejection cases below as spurious passes.
    let baseline = baseline_request();
    assert_eq!(
        admit(&baseline),
        Ok(()),
        "`deny` with no allowed sources is the only accepted network policy \
         and must be admitted"
    );

    // 2. Any other network mode is rejected. `allow` is not a variant of the
    //    closed profile, so strict parsing fails per SR-REQ-PROTOCOL-BOUNDARY.
    let mut another_mode = baseline.clone();
    another_mode["network"]["mode"] = json!("allow");
    assert!(
        admit(&another_mode).is_err(),
        "a network mode other than `deny` must be rejected, \
         but the request was admitted"
    );

    // 3. `deny` with a populated `allowed_sources` list is rejected. The entry
    //    is well-formed and carries the domain-separated
    //    `kvist/cargo-registry/v1\0` + name + index_origin + download_origin
    //    identity published by CONTRACT.md "Data and schemas", so the rejection
    //    must come from the deny-only network profile itself rather than from a
    //    malformed source or an unknown field.
    let name = "example";
    let index = "https://index.example.invalid";
    let download = "https://download.example.invalid";
    let mut populated_sources = baseline.clone();
    populated_sources["network"]["allowed_sources"] = json!([{
        "kind": "cargo-registry",
        "name": name,
        "index_origin": index,
        "download_origin": download,
        "identity": digest(format!("kvist/cargo-registry/v1\0{name}{index}{download}"))
    }]);
    let mode = populated_sources
        .get("network")
        .and_then(|network| network.get("mode"))
        .and_then(Value::as_str)
        .expect("network mode is still present")
        .to_string();
    assert_eq!(mode, "deny", "only the network declaration was varied");
    assert!(
        admit(&populated_sources).is_err(),
        "deny with a populated source list must be rejected"
    );
}

/// CONTRACT.md:60-69 ("Scope-Aware Runtime State Routing") routes runtime state
/// by scope: project-scope runs write transcripts and logs under
/// `<project>/.kvist/`, while standalone runs route state to
/// `$XDG_STATE_HOME/kvist/` and `$XDG_DATA_HOME/kvist/`, and "arbitrary working
/// directories never receive uncoordinated `.kvist/` trees". CONTRACT.md:76-80
/// and :216-219 pin the observable runner protocol for a request the runner
/// strictly parses and rejects: a bounded JSON request read from stdin is
/// rejected with an actionable non-secret diagnostic on stderr, nothing on
/// stdout, and a nonzero exit status (2 for parse/validation failures).
///
/// This test drives the public `galla` binary with a bounded invalid request
/// inside a project-marked working directory and inside a standalone working
/// directory, each with isolated XDG roots. It asserts the documented
/// destinations: the standalone run never creates a `.kvist/` tree in its
/// working directory or in its XDG roots, and the project run keeps its
/// rejection-routed state inside the project's own `.kvist/` tree, never
/// leaking into the XDG roots.
#[test]
fn test_galla_scope_aware_log_routing() {
    let galla = env!("CARGO_BIN_EXE_galla");
    let sandbox = tempfile::tempdir().expect("create sandbox root");
    let root = sandbox.path();

    // Runs `galla --kvist-sandbox-request-v1` in `workdir` with the given
    // `XDG_STATE_HOME`/`XDG_DATA_HOME`/`XDG_CONFIG_HOME` roots and feeds a
    // bounded invalid request on stdin, exactly as CONTRACT.md:76-78 documents.
    // The body is a deliberately malformed JSON document: CONTRACT.md:76-80
    // requires strict parsing with an actionable diagnostic and no fallback,
    // so the runner must reject it before any enforcement.
    let run_request =
        |workdir: &std::path::Path, xdg_state: &std::path::Path, xdg_data: &std::path::Path| {
            use std::io::Write;
            use std::process::{Command, Stdio};

            let xdg_config = workdir.join("xdg-config");
            let mut child = Command::new(galla)
                .arg("--kvist-sandbox-request-v1")
                .current_dir(workdir)
                .env("XDG_STATE_HOME", xdg_state)
                .env("XDG_DATA_HOME", xdg_data)
                .env("XDG_CONFIG_HOME", &xdg_config)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .expect("spawn the public galla binary");
            {
                let mut stdin = child.stdin.take().expect("stdin is piped");
                stdin
                    .write_all(b"{ not valid json")
                    .expect("write bounded request to stdin");
            }
            let output = child.wait_with_output().expect("await galla exit");
            (output.status, output.stdout, output.stderr)
        };

    // --- Standalone scope: an arbitrary working directory outside any project.
    let standalone = root.join("standalone-workdir");
    std::fs::create_dir_all(&standalone).expect("create standalone workdir");
    let state = standalone.join("xdg-state");
    let data = standalone.join("xdg-data");
    let (status, stdout, stderr) = run_request(&standalone, &state, &data);

    // Preserved runner protocol (CONTRACT.md:216-219): a rejected invocation
    // exits nonzero, emits nothing on stdout, and writes a concise non-secret
    // diagnostic to stderr. Status 2 is the documented parse/validation exit.
    assert!(
        !status.success(),
        "a bounded invalid request must be rejected with a nonzero exit, \
         but galla exited successfully in the standalone working directory"
    );
    assert_eq!(
        status.code(),
        Some(2),
        "parse or validation failures exit status 2 per CONTRACT.md:219"
    );
    assert!(
        stdout.is_empty(),
        "a rejected invocation emits nothing on stdout, got {:?}",
        String::from_utf8_lossy(&stdout)
    );
    assert!(
        !stderr.is_empty(),
        "a rejected invocation writes an actionable non-secret diagnostic to stderr"
    );

    // Standalone scope (CONTRACT.md:67-69): runtime state routes to
    // `$XDG_STATE_HOME/kvist/`, and the arbitrary working directory never
    // receives an uncoordinated `.kvist/` tree.
    assert!(
        !standalone.join(".kvist").exists(),
        "a standalone working directory must never receive a `.kvist/` tree"
    );
    assert!(
        state.join("kvist").exists(),
        "standalone runtime state must route to `$XDG_STATE_HOME/kvist/`"
    );
    assert!(
        !data.join(".kvist").exists(),
        "`$XDG_DATA_HOME/kvist/` is the standalone destination; \
         no `.kvist/` tree may appear directly in `$XDG_DATA_HOME`"
    );
    // No stray `.kvist/` tree anywhere in the sandbox from the standalone run.
    let mut stray = Vec::new();
    collect_kvist_trees(root, &mut stray);
    assert!(
        stray.is_empty(),
        "the standalone run leaked `.kvist/` trees: {stray:?}"
    );

    // --- Project scope: a bounded invalid request inside a managed project.
    // The project is marked with its repository configuration file
    // (`kvist.toml`, CONTRACT.md:53), so the runner identifies a project root
    // and routes rejection-routed state under `<project>/.kvist/`
    // (CONTRACT.md:64-66), not into the XDG roots.
    let project = root.join("project");
    std::fs::create_dir_all(&project).expect("create project root");
    std::fs::write(project.join("kvist.toml"), b"# project configuration\n")
        .expect("mark project root with kvist.toml");
    let proj_state = project.join("xdg-state");
    let proj_data = project.join("xdg-data");
    let (status, stdout, stderr) = run_request(&project, &proj_state, &proj_data);

    assert!(
        !status.success(),
        "the same bounded invalid request must be rejected inside the project, \
         but galla exited successfully"
    );
    assert_eq!(
        status.code(),
        Some(2),
        "parse or validation failures exit status 2 per CONTRACT.md:219"
    );
    assert!(stdout.is_empty());
    assert!(!stderr.is_empty());

    // Project-scope state lives under `<project>/.kvist/` and must not leak
    // into the isolated XDG roots.
    assert!(
        project.join(".kvist").exists(),
        "project-scope state routes under `<project>/.kvist/`"
    );
    for logs in ["logs", "sessions", "transcripts"] {
        let dir = project.join(".kvist").join(logs);
        if dir.exists() {
            assert!(dir.is_dir(), "`{}` must be a directory", dir.display());
        }
    }
    assert!(
        !proj_state.join("kvist").exists(),
        "project-scope state must not also route to `$XDG_STATE_HOME/kvist/`"
    );
    assert!(
        !proj_data.join("kvist").exists(),
        "project-scope state must not also route to `$XDG_DATA_HOME/kvist/`"
    );
}

/// Recursively collects the paths of every `.kvist` entry beneath `dir`,
/// skipping unreadable subtrees (the sandbox only contains directories this
/// test itself created).
fn collect_kvist_trees(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if entry.file_name() == ".kvist" {
            out.push(path);
            continue;
        }
        if path.is_dir() {
            collect_kvist_trees(&path, out);
        }
    }
}
