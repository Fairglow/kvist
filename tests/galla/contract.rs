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

/// Asserts that `variant` differs from the fixed `baseline` request in the
/// `network` field and nowhere else.
///
/// The brief for this lane requires keeping a valid request fixed while varying
/// only the network declaration, so that any admission result is attributable to
/// the network profile rather than to an unrelated edit. A deep comparison that
/// reports the first differing path makes a silent baseline drift fail loudly
/// instead of quietly weakening the rejection cases into spurious passes.
fn assert_only_network_varied(baseline: &Value, variant: &Value) {
    let mut differences = Vec::new();
    compare_values("$", baseline, variant, &mut differences);
    let unexpected: Vec<&String> = differences
        .iter()
        .filter(|path| !path.starts_with("$.network"))
        .collect();
    assert!(
        unexpected.is_empty(),
        "only the `network` declaration may be varied, but the request also \
         changed: {unexpected:?}"
    );
    assert!(
        differences.iter().any(|path| path.starts_with("$.network")),
        "the request under test must actually vary `network`"
    );
}

/// Walks two JSON values in parallel, recording the JSON-pointer-ish path of
/// every difference. Object key order is irrelevant; missing keys and type
/// changes are recorded as differences.
fn compare_values(path: &str, left: &Value, right: &Value, out: &mut Vec<String>) {
    match (left, right) {
        (Value::Object(a), Value::Object(b)) => {
            for (key, left_value) in a {
                match b.get(key) {
                    Some(right_value) => {
                        let nested = format!("{path}.{key}");
                        compare_values(&nested, left_value, right_value, out);
                    }
                    None => out.push(format!("{path}.{key} (removed)")),
                }
            }
            for key in b.keys() {
                if !a.contains_key(key) {
                    out.push(format!("{path}.{key} (added)"));
                }
            }
        }
        (left, right) if left != right => out.push(path.to_string()),
        _ => {}
    }
}

fn admit(request: &Value) -> Result<(), String> {
    let bytes = serde_json::to_vec(request).expect("baseline request serializes");
    parse_and_validate(&bytes)
        .map(|_| ())
        .map_err(|error| error.to_string())
}

/// CONTRACT.md:5-9 states that `network.mode = "deny"` with an empty
/// `allowed_sources` is the only accepted network policy, and CONTRACT.md:154
/// publishes the network profile as "Network profile (`deny` with no allowed
/// sources)".
/// SR-REQ-PROTOCOL-BOUNDARY (REQUIREMENTS.md:165-178) narrows the same profile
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
    assert_only_network_varied(&baseline, &another_mode);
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
    assert_only_network_varied(&baseline, &populated_sources);
    assert_eq!(populated_sources["network"]["mode"], "deny");
    assert!(
        admit(&populated_sources).is_err(),
        "deny with a populated source list must be rejected"
    );
}

/// Independent, external verification of deny-only request admission.
///
/// CONTRACT.md:78-82 ("Provided interfaces") links the Rust API for "protocol
/// types, validation, and embedding operations" and draws the distinction this
/// lane verifies: "Use validation at the request boundary; successful parsing
/// or validation does not attest that host isolation was enforced." CONTRACT.md
/// :96-100 pins the public executable's request boundary: one bounded JSON
/// request is read from standard input, strictly parsed and independently
/// validated, and either rejected with an actionable non-secret diagnostic or
/// enforced; the runner "never falls back to host execution and never reports
/// an unconstrained request as enforced". CONTRACT.md:233-245 fixes the
/// observable failure semantics: a rejected or invalid invocation writes a
/// concise non-secret diagnostic to stderr, emits nothing on stdout, and exits
/// nonzero — status 2 for parse, validation, or usage failures and status 3
/// for a valid request whose enforcement prerequisites are unavailable. Inside
/// a marked sandbox every protocol mode returns status 3 without reading stdin.
///
/// This test holds the request fixed and varies only the network declaration,
/// exactly as `contract_deny_egress` does, then confirms admission from
/// outside the Rust API as well: the deny-only baseline is admitted by the
/// public validation API — request validation — yet the public executable
/// never reports that admission as enforcement, because the request's grants
/// and identities reference unapproved host paths. Both non-deny-only
/// declarations are rejected at the request boundary itself. Every invocation
/// runs in its own isolated working directory with isolated XDG roots, and no
/// observable file may ever materialize: a rejected request leaves no trace.
#[test]
fn contract_deny_only_admission_fails_closed() {
    let galla = env!("CARGO_BIN_EXE_galla");
    let nested = std::path::Path::new("/.galla-sandbox").exists();

    // Runs one bounded request through the public `galla` request mode inside
    // a fresh isolated working directory with isolated XDG roots, so the only
    // observable effect a run could have is a file appearing in that directory.
    let run_request = |request: &Value| -> std::process::Output {
        use std::io::Write;
        use std::process::{Command, Stdio};

        let sandbox = tempfile::tempdir().expect("create isolated workdir");
        let workdir = sandbox.path().join("work");
        std::fs::create_dir(&workdir).expect("create isolated workdir");
        let mut child = Command::new(galla)
            .arg("--kvist-sandbox-request-v1")
            .current_dir(&workdir)
            .env("XDG_STATE_HOME", sandbox.path().join("state"))
            .env("XDG_DATA_HOME", sandbox.path().join("data"))
            .env("XDG_CONFIG_HOME", sandbox.path().join("config"))
            .stdin(if nested {
                // CONTRACT.md:235-238: inside a marked sandbox the nesting
                // guard returns status 3 without reading stdin, so the
                // request must not be fed.
                Stdio::null()
            } else {
                Stdio::piped()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn the public galla binary");
        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(&serde_json::to_vec(request).expect("request serializes"))
                .expect("write bounded request to stdin");
        }
        let output = child.wait_with_output().expect("await galla exit");
        assert!(
            std::fs::read_dir(&workdir)
                .expect("read isolated workdir")
                .next()
                .is_none(),
            "a rejected request must never fall back to host execution or \
             leave observable files behind"
        );
        output
    };

    // Asserts the documented outcome of one request-mode invocation: nothing
    // on stdout, a non-secret diagnostic on stderr, and the contracted exit
    // status (status 3 inside a marked sandbox, otherwise `statuses`).
    let assert_fail_closed = |output: std::process::Output, statuses: &[i32], context: &str| {
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            output.stdout.is_empty(),
            "{context}: a rejected or unenforced request emits nothing on \
             stdout, got {output:?}"
        );
        assert!(
            !output.status.success(),
            "{context}: a request that is not actually enforced must never \
             be reported as a success, got {output:?}"
        );
        assert!(
            !stderr.is_empty(),
            "{context}: a rejected request must carry an actionable \
             non-secret diagnostic on stderr"
        );
        let code = output.status.code();
        if nested {
            // CONTRACT.md:235-238: every protocol mode returns status 3
            // inside a marked sandbox, explaining that nesting is invalid.
            assert_eq!(code, Some(3), "{context}: {stderr}");
            assert!(stderr.to_ascii_lowercase().contains("nest"), "{stderr}");
        } else {
            assert!(
                statuses.contains(&code.unwrap_or(i32::MIN)),
                "{context}: unexpected exit status {code:?} ({stderr})"
            );
        }
    };

    let baseline = baseline_request();

    // 1. Request validation: the deny-only baseline is admitted by the public
    //    Rust validation API — this is the admission being independently
    //    re-verified here.
    assert_eq!(
        admit(&baseline),
        Ok(()),
        "`deny` with no allowed sources is the only accepted network policy \
         and must be admitted at the request boundary"
    );

    // 2. Validation is not authorization: the public executable never reports
    //    this admission as enforcement. The request's grants and identities
    //    reference unapproved host paths (`/host/...`) and digests that no
    //    installed runner or backend matches, so the independently validating
    //    runner must fail closed — status 2 for a validation rejection or
    //    status 3 for unavailable enforcement prerequisites (CONTRACT.md
    //    :243-244) — never success, and never host execution.
    assert_fail_closed(
        run_request(&baseline),
        &[2, 3],
        "a validated deny-only request whose grants and identities are not \
         approved must fail closed instead of reporting enforcement",
    );

    // 3. A network mode other than `deny` is rejected at the request boundary
    //    itself: strict parsing of the closed version-one profile fails with
    //    status 2 and empty stdout.
    let mut another_mode = baseline.clone();
    another_mode["network"]["mode"] = json!("allow");
    assert_only_network_varied(&baseline, &another_mode);
    assert_fail_closed(
        run_request(&another_mode),
        &[2],
        "a network mode other than `deny` must be rejected at the request boundary",
    );

    // 4. `deny` carrying a populated `allowed_sources` list — well-formed and
    //    carrying the domain-separated registry identity published by
    //    CONTRACT.md "Data and schemas" — is likewise rejected at the request
    //    boundary, because only `deny` with no sources is admitted.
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
    assert_only_network_varied(&baseline, &populated_sources);
    assert_fail_closed(
        run_request(&populated_sources),
        &[2],
        "deny with a populated source list must be rejected at the request boundary",
    );
}

/// CONTRACT.md:60-69 ("Scope-Aware Runtime State Routing") routes runtime state
/// by scope: project-scope runs write transcripts and logs under
/// `<project>/.kvist/`, while standalone runs route state to
/// `$XDG_STATE_HOME/kvist/` and `$XDG_DATA_HOME/kvist/`, and "arbitrary working
/// directories never receive uncoordinated `.kvist/` trees". CONTRACT.md:82-86
/// and :215-227 pin the observable runner protocol for a request the runner
/// strictly parses and rejects: a bounded JSON request read from stdin is
/// rejected with an actionable non-secret diagnostic on stderr, nothing on
/// stdout, and a nonzero exit status (2 for parse/validation failures); the
/// nesting guard at CONTRACT.md:216-219 additionally returns status 3 inside a
/// marked sandbox without reading stdin.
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
    // malformed JSON on the host. In the portable sandbox lane the runner
    // rejects nesting before reading stdin, but still routes its diagnostic.
    // CONTRACT.md:216-219 reserves `/.galla-sandbox` as the read-only
    // namespace-local marker: its presence means this invocation is already
    // nested inside a Galla sandbox, so all protocol modes must return status
    // 3 without reading stdin.
    let nested = std::path::Path::new("/.galla-sandbox").exists();
    let check_request =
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
                .stdin(if nested {
                    Stdio::null()
                } else {
                    Stdio::piped()
                })
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .expect("spawn the public galla binary");
            if let Some(mut stdin) = child.stdin.take() {
                stdin
                    .write_all(b"{ not valid json")
                    .expect("write bounded request to stdin");
            }
            let output = child.wait_with_output().expect("await galla exit");
            let stderr = String::from_utf8_lossy(&output.stderr);
            if nested {
                // CONTRACT.md:216-220: inside a marked sandbox every protocol
                // mode returns status 3 and explains the invalid nesting.
                assert_eq!(output.status.code(), Some(3), "{stderr}");
                assert!(stderr.to_ascii_lowercase().contains("nest"), "{stderr}");
            } else {
                assert_eq!(output.status.code(), Some(2), "{stderr}");
                assert!(!stderr.is_empty(), "missing request diagnostic");
            }
            assert!(output.stdout.is_empty(), "{output:?}");
        };

    // --- Standalone scope: an arbitrary working directory outside any project.
    let standalone = root.join("standalone-workdir");
    std::fs::create_dir_all(&standalone).expect("create standalone workdir");
    std::fs::write(standalone.join("config.toml"), b"# user configuration\n")
        .expect("a user config alone must not mark the directory as a project");
    let state = standalone.join("xdg-state");
    let data = standalone.join("xdg-data");
    check_request(&standalone, &state, &data);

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
    check_request(&project, &proj_state, &proj_data);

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

#[test]
fn standalone_unavailable_log_preserves_protocol_and_avoids_fallback_writes() {
    use std::{fs, os::unix::fs::symlink, path::Path, process::Command};

    let scratch = tempfile::tempdir().unwrap();
    let work = scratch.path().join("work");
    let redirected = scratch.path().join("redirected");
    fs::create_dir(&work).unwrap();
    fs::create_dir(&redirected).unwrap();
    symlink(&redirected, work.join(".kvist")).unwrap();
    let blocked = scratch.path().join("not-a-directory");
    fs::write(&blocked, "unchanged").unwrap();
    let traversal = work.join("../redirected");
    let run = |state: Option<&Path>, home: Option<&Path>| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_galla"));
        command.current_dir(&work).env_clear();
        if let Some(state) = state {
            command.env("XDG_STATE_HOME", state);
        }
        if let Some(home) = home {
            command.env("HOME", home);
        }
        let output = command.output().unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(
            stderr.contains("a protocol mode argument is required"),
            "{stderr}"
        );
        stderr
    };

    for (state, home) in [
        (None, None),
        (Some(Path::new("")), Some(Path::new(""))),
        (
            Some(Path::new("relative-state")),
            Some(Path::new("relative-home")),
        ),
        (Some(traversal.as_path()), None),
    ] {
        let stderr = run(state, home);
        assert!(
            stderr.contains("set XDG_STATE_HOME to a writable absolute directory"),
            "{stderr}"
        );
    }
    let stderr = run(Some(&blocked), None);
    assert!(
        stderr.contains("runner log unavailable") && stderr.contains("writable"),
        "{stderr}"
    );
    assert_eq!(fs::read_to_string(&blocked).unwrap(), "unchanged");
    assert_eq!(fs::read_dir(&work).unwrap().count(), 1);
    assert_eq!(fs::read_dir(&redirected).unwrap().count(), 0);

    let home = scratch.path().join("home");
    assert!(!run(Some(Path::new("relative-state")), Some(&home)).contains("runner log"));
    assert!(home.join(".local/state/kvist/runner.log").is_file());

    fs::write(work.join("kvist.toml"), "").unwrap();
    let stderr = run(Some(&redirected), Some(&home));
    assert!(
        stderr.contains("runner log unavailable in the project's .kvist/logs"),
        "{stderr}"
    );
    assert_eq!(fs::read_dir(&redirected).unwrap().count(), 0);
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
