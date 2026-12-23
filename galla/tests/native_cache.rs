//! Closed native Cargo data topology and private administrative state.

use galla::validation;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

#[path = "support/mod.rs"]
mod support;

#[path = "native_cache/registry_aliases.rs"]
mod registry_aliases;

fn digest(value: &str) -> String {
    format!("sha256:{}", hex::encode(Sha256::digest(value.as_bytes())))
}

fn grant(destination: &str, purpose: &str, access: &str) -> Value {
    json!({
        "source": format!("/host{}", destination),
        "destination": destination, "purpose": purpose, "access": access,
        "identity": digest(destination)
    })
}

fn endpoint(destination: &str) -> Value {
    json!({"destination": destination, "identity": digest(destination)})
}

fn request(acquisition: bool, registry: bool, git: bool) -> Value {
    let workspace = "/workspace/component";
    let scratch = "/workspace/scratch";
    let toolchain = "/workspace/toolchain";
    let mut grants = vec![
        grant(toolchain, "toolchain", "read-only"),
        grant("/workspace/bin", "runtime", "read-only"),
        grant(scratch, "scratch", "read-write"),
        grant(
            workspace,
            if acquisition {
                "lockfile"
            } else {
                "verification"
            },
            if acquisition {
                "read-write"
            } else {
                "read-only"
            },
        ),
    ];
    let access = if acquisition {
        "read-write"
    } else {
        "read-only"
    };
    let mut native = json!({});
    if registry {
        grants.push(grant("/workspace/cargo-registry", "registry", access));
        native["registry"] = endpoint("/workspace/cargo-registry");
    }
    if git {
        grants.push(grant("/workspace/cargo-git", "dependency-cache", access));
        native["git"] = endpoint("/workspace/cargo-git");
    }
    let mut cache = json!({
        "cargo_home": "/workspace/scratch/cargo-home",
        "registry": "/workspace/cargo-registry", "git": "/workspace/cargo-git",
        "native": native
    });
    let mut environment = json!({
        "HOME": "/workspace/scratch/home", "PATH": "/workspace/bin",
        "CARGO_HOME": "/workspace/scratch/cargo-home",
        "CARGO_TARGET_DIR": "/workspace/scratch/target"
    });
    let mut sources = vec![];
    if acquisition {
        environment["CARGO_NET_GIT_FETCH_WITH_CLI"] = json!("false");
        cache["lockfile"] = json!({"destination": workspace, "before_identity": digest(workspace)});
        sources.push(json!({
            "kind": "cargo-registry", "name": "crates-io",
            "index_origin": "https://index.crates.io/",
            "download_origin": "https://static.crates.io/",
            "identity": validation::registry_identity(
                "crates-io", "https://index.crates.io/", "https://static.crates.io/")
        }));
    } else {
        environment["CARGO_NET_OFFLINE"] = json!("true");
    }
    json!({
        "protocol": "kvist-sandbox-request-v1", "protocol_version": 1,
        "phase": if acquisition { "dependency-acquisition" } else { "verification" },
        "argv": if acquisition {
            vec!["/workspace/toolchain/bin/cargo", "fetch", "--locked"]
        } else {
            vec!["/workspace/toolchain/bin/cargo", "test", "--offline", "--locked"]
        },
        "working_directory": workspace, "environment": environment,
        "network": {
            "mode": if acquisition { "package-sources" } else { "deny" },
            "allowed_sources": sources
        },
        "resources": {
            "wall_time_ms": 30000, "max_output_bytes": 1048576,
            "max_processes": 128, "max_files": 1024,
            "max_scratch_bytes": 67108864
        },
        "identities": {
            "runner": digest("runner"),
            "backend": {"kind": "bubblewrap", "path": "/usr/bin/bwrap", "digest": digest("backend")},
            "policy": digest("policy"), "toolchain": digest(toolchain),
            "command": digest("command"), "mount_plan": digest("mounts")
        },
        "toolchain": {
            "kind": "cargo", "identity": digest(toolchain),
            "root": toolchain, "cargo": "/workspace/toolchain/bin/cargo"
        },
        "cache": cache, "scratch": endpoint(scratch), "grants": grants
    })
}

fn validate(value: &Value) -> Result<galla::protocol::SandboxRequest, validation::ProtocolError> {
    validation::parse_and_validate(&serde_json::to_vec(value).unwrap())
}

fn execute_request(value: &Value) -> std::process::Output {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let mut runner = Command::new(env!("CARGO_BIN_EXE_galla"))
        .arg("--kvist-sandbox-request-v1")
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    runner
        .stdin
        .take()
        .unwrap()
        .write_all(&serde_json::to_vec(value).unwrap())
        .unwrap();
    runner.wait_with_output().unwrap()
}

fn metadata_request(registry: bool, git: bool) -> Value {
    let mut value = request(false, registry, git);
    value["argv"] = json!([
        "/workspace/toolchain/bin/cargo",
        "metadata",
        "--offline",
        "--locked",
        "--format-version",
        "1",
        "--all-features"
    ]);
    value
}

#[test]
fn native_metadata_accepts_exact_verification_with_optional_data_roots() {
    for registry in [false, true] {
        for git in [false, true] {
            validate(&metadata_request(registry, git)).unwrap();
        }
    }
}

#[test]
fn native_cargo_serial_retry_requires_the_exact_pair_in_verification_only() {
    let mut serial = request(false, false, false);
    serial["resources"]["max_processes"] = json!(4096);
    serial["environment"]["CARGO_BUILD_JOBS"] = json!("1");
    serial["environment"]["RUST_TEST_THREADS"] = json!("1");
    assert!(validate(&serial).is_ok());

    for (name, value) in [
        ("CARGO_BUILD_JOBS", Some("2")),
        ("RUST_TEST_THREADS", Some("128")),
        ("CARGO_BUILD_JOBS", None),
        ("RUST_TEST_THREADS", None),
        ("RUSTFLAGS", Some("-Awarnings")),
    ] {
        let mut invalid = serial.clone();
        if let Some(value) = value {
            invalid["environment"][name] = json!(value);
        } else {
            invalid["environment"].as_object_mut().unwrap().remove(name);
        }
        assert!(validate(&invalid).is_err(), "{invalid}");
    }

    let mut metadata = metadata_request(false, false);
    assert!(validate(&metadata).is_ok());
    metadata["environment"]["CARGO_BUILD_JOBS"] = json!("1");
    metadata["environment"]["RUST_TEST_THREADS"] = json!("1");
    assert!(validate(&metadata).is_err());
}

#[test]
fn native_quality_accepts_exact_commands_and_only_projected_read_only_inputs() {
    for argv in [
        vec!["fmt", "--check"],
        vec![
            "clippy",
            "--offline",
            "--locked",
            "--all-targets",
            "--",
            "-D",
            "warnings",
        ],
        vec!["build", "--offline", "--locked"],
        vec!["test", "--offline", "--locked"],
    ] {
        let mut value = request(false, true, true);
        value["argv"] = json!(
            std::iter::once("/workspace/toolchain/bin/cargo")
                .chain(argv)
                .collect::<Vec<_>>()
        );
        validate(&value).unwrap();
        let grants = value["grants"].as_array_mut().unwrap();
        let workspace = grants
            .iter_mut()
            .find(|grant| grant["purpose"] == "verification")
            .unwrap();
        workspace["purpose"] = json!("context");
        workspace["destination"] = json!("/rust/project/member/Cargo.toml");
        value["working_directory"] = json!("/rust/project/member");
        validate(&value).unwrap();

        let mut extra_arg = value.clone();
        extra_arg["argv"]
            .as_array_mut()
            .unwrap()
            .push(json!("--workspace"));
        assert!(validate(&extra_arg).is_err());
        let mut outside_project = value.clone();
        outside_project["grants"]
            .as_array_mut()
            .unwrap()
            .push(grant("/unrelated", "context", "read-only"));
        assert!(validate(&outside_project).is_err());
        value["working_directory"] = json!("/rust/project/other");
        assert!(validate(&value).is_err());
    }
}

#[test]
fn native_quality_rejects_argv_and_workspace_grant_mutations() {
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

    // Build a valid quality verification request with a projected workspace.
    fn projected_quality_request(argv: &[&str]) -> Value {
        let mut value = request(false, true, true);
        value["argv"] = json!(
            std::iter::once("/workspace/toolchain/bin/cargo")
                .chain(argv.iter().copied())
                .collect::<Vec<_>>()
        );
        // Convert the verification workspace grant into a projected context grant.
        let grants = value["grants"].as_array_mut().unwrap();
        let workspace = grants
            .iter_mut()
            .find(|grant| grant["purpose"] == "verification")
            .unwrap();
        workspace["purpose"] = json!("context");
        workspace["destination"] = json!("/rust/project/member/Cargo.toml");
        value["working_directory"] = json!("/rust/project/member");
        value
    }

    // Each exact quality command must be accepted in both the single-workspace
    // and the projected-input shape.
    for argv in quality_commands {
        validate(&projected_quality_request(argv)).unwrap();
        validate(&request_with_quality_argv(argv)).unwrap();
    }

    // Mutate argv: every deviation from the exact quality argv must fail.
    for argv in quality_commands {
        let base = projected_quality_request(argv);
        let cargo = "/workspace/toolchain/bin/cargo";

        let mut mutations = vec![];

        // Missing all arguments.
        let mut v = base.clone();
        v["argv"] = json!([cargo]);
        mutations.push(v);

        // Missing the last argument.
        let tail: Vec<&str> = argv.to_vec();
        let mut truncated = tail.clone();
        truncated.pop();
        let mut v = base.clone();
        v["argv"] = json!(
            std::iter::once(cargo)
                .chain(truncated.iter().copied())
                .collect::<Vec<_>>()
        );
        mutations.push(v);

        // Extra trailing argument.
        let mut v = base.clone();
        v["argv"] = json!(
            std::iter::once(cargo)
                .chain(tail.iter().copied())
                .chain(std::iter::once("--workspace"))
                .collect::<Vec<_>>()
        );
        mutations.push(v);

        // Wrong subcommand.
        let mut v = base.clone();
        let mut wrong = tail.clone();
        wrong[0] = "check";
        v["argv"] = json!(
            std::iter::once(cargo)
                .chain(wrong.iter().copied())
                .collect::<Vec<_>>()
        );
        mutations.push(v);

        // Reorder two adjacent arguments (if there are at least two).
        if tail.len() >= 2 {
            let mut swapped = tail.clone();
            swapped.swap(0, 1);
            let mut v = base.clone();
            v["argv"] = json!(
                std::iter::once(cargo)
                    .chain(swapped.iter().copied())
                    .collect::<Vec<_>>()
            );
            mutations.push(v);
        }

        // Replace a flag value.
        if let Some(pos) = tail.iter().position(|arg| arg.starts_with('-')) {
            let mut replaced = tail.clone();
            replaced[pos] = "--bogus";
            let mut v = base.clone();
            v["argv"] = json!(
                std::iter::once(cargo)
                    .chain(replaced.iter().copied())
                    .collect::<Vec<_>>()
            );
            mutations.push(v);
        }

        // Wrong cargo path.
        let mut v = base.clone();
        v["argv"] = json!(
            std::iter::once("/workspace/other/cargo")
                .chain(tail.iter().copied())
                .collect::<Vec<_>>()
        );
        mutations.push(v);

        for value in mutations {
            assert!(
                validate(&value).is_err(),
                "accepted quality argv mutation: {value}"
            );
        }
    }

    // Mutate workspace grants: quality commands must not accept a writable
    // workspace, a missing manifest grant, or a context grant outside
    // /rust/project.
    for argv in quality_commands {
        let base = projected_quality_request(argv);

        // Writable context grant.
        let mut writable = base.clone();
        let grants = writable["grants"].as_array_mut().unwrap();
        for grant in grants.iter_mut() {
            if grant["purpose"] == "context" {
                grant["access"] = json!("read-write");
            }
        }
        assert!(
            validate(&writable).is_err(),
            "accepted writable context grant for quality: {writable}"
        );

        // Context grant outside /rust/project.
        let mut outside = base.clone();
        let grants = outside["grants"].as_array_mut().unwrap();
        for grant in grants.iter_mut() {
            if grant["purpose"] == "context" {
                grant["destination"] = json!("/unrelated/Cargo.toml");
            }
        }
        assert!(
            validate(&outside).is_err(),
            "accepted context grant outside /rust/project: {outside}"
        );

        // Missing the manifest grant entirely.
        let mut missing = base.clone();
        let grants = missing["grants"].as_array_mut().unwrap();
        let kept: Vec<Value> = grants
            .iter()
            .filter(|grant| grant["purpose"] != "context")
            .cloned()
            .collect();
        *grants = kept;
        assert!(
            validate(&missing).is_err(),
            "accepted quality request with no manifest grant: {missing}"
        );

        // Working directory not under the manifest grant.
        let mut wrong_dir = base.clone();
        wrong_dir["working_directory"] = json!("/rust/project/other");
        assert!(
            validate(&wrong_dir).is_err(),
            "accepted quality request with mismatched working directory: {wrong_dir}"
        );

        // Working directory outside /rust/project.
        let mut outside_dir = base.clone();
        outside_dir["working_directory"] = json!("/workspace/component");
        assert!(
            validate(&outside_dir).is_err(),
            "accepted quality request with working directory outside /rust/project: {outside_dir}"
        );

        // Extra context grant outside /rust/project.
        let mut extra = base.clone();
        extra["grants"]
            .as_array_mut()
            .unwrap()
            .push(grant("/unrelated", "context", "read-only"));
        assert!(
            validate(&extra).is_err(),
            "accepted quality request with outside context grant: {extra}"
        );
    }

    // Quality commands are not admitted in export mode (no native cache).
    let mut export = request(false, true, true);
    export["cache"]["native"] = Value::Null;
    export["cache"]["approved"] = endpoint("/workspace/scratch/cargo-home");
    export["argv"] = json!(
        std::iter::once("/workspace/toolchain/bin/cargo")
            .chain(["fmt", "--check"])
            .collect::<Vec<_>>()
    );
    assert!(
        validate(&export).is_err(),
        "export mode must not admit quality commands: {export}"
    );
}

#[test]
fn native_quality_rejects_environment_authority_and_topology_mutations() {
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
        let base = request_with_quality_argv(argv);
        let mut mutations = vec![];

        // Non-denied network.
        let mut network = base.clone();
        network["network"]["mode"] = json!("package-sources");
        mutations.push(network);

        // Mutable registry data in verification.
        let mut writable_registry = base.clone();
        writable_registry["grants"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|grant| grant["purpose"] == "registry")
            .unwrap()["access"] = json!("read-write");
        mutations.push(writable_registry);

        // Mutable git data in verification.
        let mut writable_git = base.clone();
        writable_git["grants"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|grant| grant["purpose"] == "dependency-cache")
            .unwrap()["access"] = json!("read-write");
        mutations.push(writable_git);

        // Wrong scratch destination.
        let mut wrong_scratch = base.clone();
        wrong_scratch["scratch"]["destination"] = json!("/workspace/other");
        wrong_scratch["environment"]["CARGO_HOME"] = json!("/workspace/other/cargo-home");
        mutations.push(wrong_scratch);

        // Wrong cargo home.
        let mut wrong_home = base.clone();
        wrong_home["cache"]["cargo_home"] = json!("/workspace/scratch/other");
        wrong_home["environment"]["CARGO_HOME"] = json!("/workspace/scratch/other");
        mutations.push(wrong_home);

        // Missing CARGO_NET_OFFLINE.
        let mut missing_offline = base.clone();
        missing_offline["environment"]
            .as_object_mut()
            .unwrap()
            .remove("CARGO_NET_OFFLINE");
        mutations.push(missing_offline);

        // Wrong CARGO_NET_OFFLINE value.
        let mut wrong_offline = base.clone();
        wrong_offline["environment"]["CARGO_NET_OFFLINE"] = json!("false");
        mutations.push(wrong_offline);

        // Extra environment variable.
        let mut extra_env = base.clone();
        extra_env["environment"]["RUSTFLAGS"] = json!("-Awarnings");
        mutations.push(extra_env);

        // Wrong PATH.
        let mut wrong_path = base.clone();
        wrong_path["environment"]["PATH"] = json!("/usr/bin");
        mutations.push(wrong_path);

        // Wrong HOME.
        let mut wrong_home_env = base.clone();
        wrong_home_env["environment"]["HOME"] = json!("/host/home");
        mutations.push(wrong_home_env);

        // Wrong CARGO_TARGET_DIR.
        let mut wrong_target = base.clone();
        wrong_target["environment"]["CARGO_TARGET_DIR"] = json!("/workspace/other");
        mutations.push(wrong_target);

        // Writable lockfile in verification.
        let mut lockfile = base.clone();
        lockfile["cache"]["lockfile"] = json!({
            "destination": "/workspace/component",
            "before_identity": digest("/workspace/component")
        });
        mutations.push(lockfile);

        // Whole-home endpoint in native mode.
        let mut whole_home = base.clone();
        whole_home["cache"]["writable"] = endpoint("/workspace/scratch/cargo-home");
        mutations.push(whole_home);

        // Promotion in native mode.
        let mut promotion = base.clone();
        promotion["cache"]["promotion"] = json!({
            "enabled": false,
            "source": "/workspace/scratch/cargo-home"
        });
        mutations.push(promotion);

        // Wrong toolchain identity.
        let mut wrong_toolchain = base.clone();
        wrong_toolchain["identities"]["toolchain"] = json!(digest("other-toolchain"));
        mutations.push(wrong_toolchain);

        // Wrong cargo path in argv.
        let mut wrong_cargo = base.clone();
        wrong_cargo["argv"] = json!(
            std::iter::once("/workspace/other/cargo")
                .chain(argv.iter().copied())
                .collect::<Vec<_>>()
        );
        mutations.push(wrong_cargo);

        // Authoring phase.
        let mut authoring = base.clone();
        authoring["phase"] = json!("authoring");
        mutations.push(authoring);

        for value in mutations {
            assert!(
                validate(&value).is_err(),
                "accepted quality mutation: {value}"
            );
        }
    }
}

fn request_with_quality_argv(argv: &[&str]) -> Value {
    let mut value = request(false, true, true);
    value["argv"] = json!(
        std::iter::once("/workspace/toolchain/bin/cargo")
            .chain(argv.iter().copied())
            .collect::<Vec<_>>()
    );
    value
}

#[test]
#[ignore = "requires an outer Linux host with Bubblewrap, Rustfmt, and Clippy"]
fn native_quality_runs_rust_tools_on_a_read_only_workspace_member() {
    use std::{fs, os::unix::fs::symlink, path::PathBuf, process::Command};

    support::require_outer_host();

    let root = tempfile::tempdir().unwrap();
    for dir in ["app/src", "other/src", "peer/src", "runtime", "scratch"] {
        fs::create_dir_all(root.path().join(dir)).unwrap();
    }
    for (path, contents) in [
        (
            "Cargo.toml",
            "[workspace]\nmembers=['app','other']\nexclude=['peer']\nresolver='3'\n",
        ),
        (
            "Cargo.lock",
            "version = 4\n[[package]]\nname='app'\nversion='0.1.0'\ndependencies=['peer']\n[[package]]\nname='other'\nversion='0.1.0'\n[[package]]\nname='peer'\nversion='0.1.0'\n",
        ),
        (
            "app/Cargo.toml",
            "[package]\nname='app'\nversion='0.1.0'\nedition='2024'\n[dependencies]\npeer={path='../peer'}\n",
        ),
        (
            "other/Cargo.toml",
            "[package]\nname='other'\nversion='0.1.0'\nedition='2024'\n",
        ),
        ("other/src/lib.rs", "//! Another workspace library.\n"),
        (
            "peer/Cargo.toml",
            "[package]\nname='peer'\nversion='0.1.0'\nedition='2024'\n",
        ),
        ("peer/src/lib.rs", "pub fn value() -> u8 {\n    42\n}\n"),
    ] {
        fs::write(root.path().join(path), contents).unwrap();
    }
    let app_source = root.path().join("app/src/lib.rs");
    fs::write(&app_source, "pub fn run()->u8{peer::value()}\n").unwrap();
    let sysroot = Command::new("rustc")
        .args(["--print", "sysroot"])
        .output()
        .unwrap();
    assert!(sysroot.status.success(), "{sysroot:?}");
    let sysroot = PathBuf::from(String::from_utf8(sysroot.stdout).unwrap().trim())
        .canonicalize()
        .unwrap();
    for tool in [
        "cargo",
        "rustc",
        "rustdoc",
        "cargo-fmt",
        "rustfmt",
        "cargo-clippy",
        "clippy-driver",
    ] {
        assert!(
            sysroot.join("bin").join(tool).is_file(),
            "missing Rust tool: {tool}"
        );
        symlink(
            format!("/workspace/toolchain/bin/{tool}"),
            root.path().join("runtime").join(tool),
        )
        .unwrap();
    }
    for tool in ["cc", "ar", "as"] {
        symlink(
            format!("/usr/bin/{tool}"),
            root.path().join("runtime").join(tool),
        )
        .unwrap();
    }
    let probe = Command::new(env!("CARGO_BIN_EXE_galla"))
        .arg("--kvist-sandbox-probe-v1")
        .env_clear()
        .output()
        .unwrap();
    assert!(probe.status.success(), "{probe:?}");
    let probe: Value = serde_json::from_slice(&probe.stdout).unwrap();
    let mut value = request(false, false, false);
    value["identities"]["runner"] = probe["runner"]["digest"].clone();
    value["identities"]["backend"] = json!({
        "kind": "bubblewrap", "path": probe["backend"]["path"],
        "digest": probe["backend"]["digest"]
    });
    value["working_directory"] = json!("/rust/project/app");
    let grants = value["grants"].as_array_mut().unwrap();
    grants.truncate(3);
    for (grant, source) in grants.iter_mut().zip([
        sysroot,
        root.path().join("runtime"),
        root.path().join("scratch"),
    ]) {
        grant["source"] = json!(source);
    }
    for relative in [
        "Cargo.toml",
        "Cargo.lock",
        "app/Cargo.toml",
        "app/src",
        "other/Cargo.toml",
        "other/src",
        "peer/Cargo.toml",
        "peer/src",
    ] {
        let mut input = grant(&format!("/rust/project/{relative}"), "context", "read-only");
        input["source"] = json!(root.path().join(relative));
        grants.push(input);
    }
    value["identities"]["mount_plan"] = json!(galla::protocol::mount_plan_identity(
        &validate(&value).unwrap().grants
    ));
    let mut run = |args: &[&str]| {
        let argv = std::iter::once("/workspace/toolchain/bin/cargo")
            .chain(args.iter().copied())
            .map(str::to_owned)
            .collect::<Vec<_>>();
        value["identities"]["command"] = json!(galla::protocol::command_identity(&argv));
        value["argv"] = json!(argv);
        let output = execute_request(&value);
        fs::remove_dir(root.path().join("scratch/cargo-home")).unwrap_or_else(|error| {
            panic!("could not reset private Cargo home: {error}; {output:?}");
        });
        output
    };
    let bad_format = run(&["fmt", "--check"]);
    assert_eq!(bad_format.status.code(), Some(1), "{bad_format:?}");
    assert!(String::from_utf8_lossy(&bad_format.stdout).contains("Diff in /rust/project/app"));
    fs::write(
        &app_source,
        "/// Public result from the peer.\npub fn documented() -> u8 {\n    peer::value()\n}\n\n#[test]\nfn calls_peer() {\n    assert_eq!(documented(), 42);\n}\n",
    )
    .unwrap();
    for args in [
        &["fmt", "--check"][..],
        &[
            "clippy",
            "--offline",
            "--locked",
            "--all-targets",
            "--",
            "-D",
            "warnings",
        ][..],
        &["build", "--offline", "--locked"][..],
        &galla::protocol::CARGO_PUBLIC_DOC_ARGS,
        &["test", "--offline", "--locked"][..],
    ] {
        let output = run(args);
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        if args[0] == "test" {
            assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
        }
    }
    let doc = root.path().join("scratch/target/doc");
    let api = fs::read_to_string(doc.join("app/fn.documented.html")).unwrap();
    assert!(api.contains("Public result from the peer."));
    assert!(doc.join("other/index.html").is_file());
    assert!(doc.join("peer/index.html").is_file());
    assert!(!root.path().join("target").exists());
}

#[test]
fn native_metadata_rejects_other_commands_flags_authority_and_environment() {
    let original = metadata_request(true, true);
    let mut mutations = vec![];
    for argv in [
        vec!["metadata", "--offline", "--locked", "--format-version", "1"],
        vec![
            "metadata",
            "--locked",
            "--format-version",
            "1",
            "--all-features",
        ],
        vec![
            "metadata",
            "--offline",
            "--format-version",
            "1",
            "--all-features",
        ],
        vec![
            "metadata",
            "--offline",
            "--locked",
            "--format-version",
            "2",
            "--all-features",
        ],
        vec![
            "metadata",
            "--offline",
            "--locked",
            "--format-version=1",
            "--all-features",
        ],
        vec![
            "metadata",
            "--locked",
            "--offline",
            "--format-version",
            "1",
            "--all-features",
        ],
        vec![
            "metadata",
            "--offline",
            "--locked",
            "--format-version",
            "1",
            "--all-features",
            "--no-deps",
        ],
        vec![
            "check",
            "--offline",
            "--locked",
            "--format-version",
            "1",
            "--all-features",
        ],
    ] {
        let mut changed = original.clone();
        changed["argv"] = json!(
            std::iter::once("/workspace/toolchain/bin/cargo")
                .chain(argv)
                .collect::<Vec<_>>()
        );
        mutations.push(changed);
    }
    for index in [0, 1, 3, 4, 5] {
        let mut changed = original.clone();
        changed["grants"][index]["access"] = json!("read-write");
        mutations.push(changed);
    }
    for (name, value) in [
        ("HOME", "/host/home"),
        ("PATH", "/usr/bin"),
        ("CARGO_HOME", "/workspace/cargo-home"),
        ("CARGO_TARGET_DIR", "/workspace/other"),
        ("CARGO_NET_OFFLINE", "false"),
        ("RUSTFLAGS", "-C target-cpu=native"),
    ] {
        let mut changed = original.clone();
        changed["environment"][name] = json!(value);
        mutations.push(changed);
    }
    for phase in ["authoring", "dependency-acquisition"] {
        let mut changed = original.clone();
        changed["phase"] = json!(phase);
        mutations.push(changed);
    }
    let mut changed = original.clone();
    changed["cache"]["approved"] = endpoint("/workspace/cargo-home");
    mutations.push(changed);
    let mut changed = original.clone();
    changed["network"]["mode"] = json!("package-sources");
    mutations.push(changed);
    let mut changed = original.clone();
    changed["cache"]["native"]["registry"]["identity"] = json!(digest("other-root"));
    mutations.push(changed);
    let mut changed = original.clone();
    changed["identities"]["toolchain"] = json!(digest("other-toolchain"));
    mutations.push(changed);
    for changed in mutations {
        assert!(
            validate(&changed).is_err(),
            "accepted metadata mutation: {changed}"
        );
    }
}

#[test]
fn native_cache_accepts_offline_verification_but_rejects_network_acquisition_with_optional_data() {
    for acquisition in [false, true] {
        for registry in [false, true] {
            for git in [false, true] {
                let value = request(acquisition, registry, git);
                let mut nulls = value;
                let check = |value: &Value| {
                    if acquisition {
                        assert!(
                            validate(value)
                                .unwrap_err()
                                .to_string()
                                .contains("cross-boundary networking is forbidden")
                        );
                    } else {
                        validate(value).unwrap();
                    }
                };
                check(&nulls);
                if !registry {
                    nulls["cache"]["native"]["registry"] = Value::Null;
                }
                if !git {
                    nulls["cache"]["native"]["git"] = Value::Null;
                }
                check(&nulls);
            }
        }
    }
}

#[test]
fn native_cache_rejects_access_identity_path_and_mode_mutations() {
    for acquisition in [false, true] {
        let original = request(acquisition, true, true);
        let mut mutations = vec![];
        for index in [4, 5] {
            let mut value = original.clone();
            value["grants"][index]["access"] = json!(if acquisition {
                "read-only"
            } else {
                "read-write"
            });
            mutations.push(value);
        }
        for field in ["registry", "git"] {
            let mut value = original.clone();
            value["cache"]["native"][field]["identity"] = json!(digest("unapproved"));
            mutations.push(value);
            let mut value = original.clone();
            value["cache"]["native"][field]["destination"] = json!("/workspace/other");
            mutations.push(value);
            let mut value = original.clone();
            value["cache"][field] = json!("/workspace/scratch/cargo-home/registry");
            mutations.push(value);
        }
        for field in ["writable", "approved"] {
            let mut value = original.clone();
            value["cache"][field] = endpoint("/workspace/scratch/cargo-home");
            mutations.push(value);
        }
        let mut value = original.clone();
        value["cache"]["promotion"] =
            json!({"enabled": false, "source": "/workspace/scratch/cargo-home"});
        mutations.push(value);
        let mut value = original.clone();
        value["cache"]["native"]["promotion"] = json!({"enabled": true});
        mutations.push(value);
        let mut value = original.clone();
        value["cache"]["native"]["registry"] = Value::Null;
        mutations.push(value);
        let mut value = original.clone();
        value["phase"] = json!("authoring");
        mutations.push(value);
        for value in mutations {
            assert!(validate(&value).is_err(), "accepted mutation: {value}");
        }
    }
}

#[test]
fn native_contract_verification_accepts_only_the_fixed_external_target() {
    let mut verify = request(false, false, false);
    verify["argv"] = json!([
        "/workspace/toolchain/bin/cargo",
        "test",
        "--offline",
        "--locked",
        "--test",
        "kvist-contract"
    ]);
    assert!(validate(&verify).is_ok());
    for target in ["other-test", "--no-fail-fast"] {
        let mut changed = verify.clone();
        changed["argv"][5] = json!(target);
        assert!(validate(&changed).is_err());
    }
}

#[test]
fn native_integration_only_verification_accepts_named_targets_only() {
    // The integration-only shape is the approved prefix plus one
    // `--test NAME` pair per target. A bare `--tests`, a `--test`
    // without a name, a name carrying a path or flag, or any extra
    // flag must all be rejected: each would run unit tests as well
    // or smuggle authority past the closed argv set.
    let prefix = [
        "/workspace/toolchain/bin/cargo",
        "test",
        "--offline",
        "--locked",
        "--workspace",
    ];
    let with = |suffix: &[&str]| {
        let mut value = request(false, false, false);
        value["argv"] = json!(
            prefix
                .iter()
                .copied()
                .chain(suffix.iter().copied())
                .collect::<Vec<_>>()
        );
        value
    };
    assert!(validate(&with(&["--test", "kvist-contract"])).is_ok());
    assert!(validate(&with(&["--test", "alpha", "--test", "beta"])).is_ok());
    for rejected in [
        Vec::new(),
        vec!["--test"],
        vec!["--tests"],
        vec!["--tests", "--test", "kvist-contract"],
        vec!["--test", "kvist-contract", "--tests"],
        vec!["--test", "../kvist-contract"],
        vec!["--test", "sub/kvist-contract"],
        vec!["--test", "--no-fail-fast"],
        vec!["--test", ""],
        vec!["--test", "."],
        vec!["--test", ".."],
        vec!["--workspace", "--test", "kvist-contract"],
        vec!["--test", "kvist-contract", "--offline"],
    ] {
        assert!(
            validate(&with(&rejected)).is_err(),
            "accepted non-integration-only argv: {rejected:?}"
        );
    }
}

#[test]
fn native_cache_rejects_nonexact_home_scratch_runtime_and_cargo_argv() {
    for acquisition in [false, true] {
        let original = request(acquisition, false, false);
        let mut mutations = vec![];
        for (name, value) in [
            ("HOME", "/workspace/scratch/other"),
            ("CARGO_HOME", "/workspace/scratch/other"),
            ("CARGO_TARGET_DIR", "/workspace/scratch/other"),
            ("PATH", "/workspace/toolchain/bin"),
            ("PATH", "/workspace/bin:/usr/bin"),
            ("CARGO_PROFILE_DEV_DEBUG", "0"),
        ] {
            let mut changed = original.clone();
            changed["environment"][name] = json!(value);
            mutations.push(changed);
        }
        let mut value = original.clone();
        value["cache"]["cargo_home"] = json!("/workspace/scratch/other");
        value["environment"]["CARGO_HOME"] = json!("/workspace/scratch/other");
        mutations.push(value);
        let mut value = original.clone();
        value["argv"].as_array_mut().unwrap().pop();
        mutations.push(value);
        if !acquisition {
            let mut value = original.clone();
            value["argv"] = json!(["/workspace/toolchain/bin/cargo", "test", "--locked"]);
            mutations.push(value);
        }
        let mut value = original.clone();
        value["network"]["mode"] = json!(if acquisition {
            "deny"
        } else {
            "package-sources"
        });
        mutations.push(value);
        let mut value = original.clone();
        value["environment"][if acquisition {
            "CARGO_NET_GIT_FETCH_WITH_CLI"
        } else {
            "CARGO_NET_OFFLINE"
        }] = json!(if acquisition { "true" } else { "false" });
        mutations.push(value);
        let mut value = original.clone();
        value["working_directory"] = json!("/workspace/other");
        mutations.push(value);
        if acquisition {
            let mut value = original.clone();
            value["cache"]["lockfile"]["before_identity"] = json!(digest("other-lock"));
            mutations.push(value);
        }
        let mut value = original.clone();
        value["grants"].as_array_mut().unwrap().push(grant(
            "/workspace/extra",
            "toolchain",
            "read-only",
        ));
        mutations.push(value);
        for value in mutations {
            assert!(validate(&value).is_err(), "accepted mutation: {value}");
        }
    }
}

#[test]
fn native_cache_schema_declares_optional_closed_endpoints() {
    let schema: Value = serde_json::from_str(include_str!(
        "../schema/kvist-sandbox-request-v1.schema.json"
    ))
    .unwrap();
    assert!(schema.pointer("/$defs/cache/properties/native").is_some());
    assert_eq!(
        schema["$defs"]["nativeCache"]["additionalProperties"],
        json!(false)
    );
    assert!(
        schema["$defs"]["nativeCache"]
            .get("required")
            .is_none_or(|value| value.as_array().is_some_and(Vec::is_empty))
    );
    for field in ["registry", "git"] {
        assert!(
            schema["$defs"]["nativeCache"]["properties"]
                .get(field)
                .is_some()
        );
    }
}

#[test]
#[ignore = "explicit native trial requires installed Rust and cached crates.io hex 0.4.3"]
fn native_runner_resolves_cached_registry_with_private_admin_and_no_network() {
    use std::os::unix::fs::symlink;
    use std::process::Command;

    support::require_outer_host();

    let root = tempfile::Builder::new()
        .prefix(".native-cache-fixture-")
        .tempdir_in(env!("CARGO_MANIFEST_DIR"))
        .unwrap();
    let cargo_home = std::env::var_os("KVIST_NATIVE_CARGO_HOME")
        .or_else(|| std::env::var_os("CARGO_HOME"))
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::PathBuf::from(std::env::var_os("HOME").unwrap()).join(".cargo")
        });
    let registry = cargo_home.join("registry").canonicalize().unwrap();
    let archive = registry.join("cache/index.crates.io-1949cf8c6b5b557f/hex-0.4.3.crate");
    let index = registry.join("index/index.crates.io-1949cf8c6b5b557f/.cache/3/h/hex");
    let source = registry.join("src/index.crates.io-1949cf8c6b5b557f/hex-0.4.3/src/lib.rs");
    let observed = [&archive, &index, &source].map(|path| std::fs::read(path).unwrap());
    let checksum = hex::encode(Sha256::digest(&observed[0]));
    let workspace = root.path().join("component");
    let scratch = root.path().join("scratch");
    let runtime = root.path().join("runtime");
    for directory in [&workspace, &scratch, &runtime] {
        std::fs::create_dir(directory).unwrap();
    }
    std::fs::create_dir(workspace.join("src")).unwrap();
    std::fs::write(
        workspace.join("Cargo.toml"),
        "[package]\nname='native-cache-fixture'\nversion='0.0.0'\nedition='2024'\n\
             [dependencies]\nhex='=0.4.3'\n",
    )
    .unwrap();
    std::fs::write(
            workspace.join("Cargo.lock"),
            format!(
                "version = 4\n[[package]]\nname='native-cache-fixture'\nversion='0.0.0'\n\
                 dependencies=['hex']\n[[package]]\nname='hex'\nversion='0.4.3'\n\
                 source='registry+https://github.com/rust-lang/crates.io-index'\nchecksum='{checksum}'\n"
            ),
        )
        .unwrap();
    std::fs::write(
        workspace.join("src/lib.rs"),
        r#"
    #[test]
    fn readonly_data_private_admin_and_denied_network() {
        assert_eq!(hex::encode([0xab, 0xcd]), "abcd");
        let home = std::path::PathBuf::from(std::env::var_os("CARGO_HOME").unwrap());
        assert_eq!(home, std::path::Path::new("/workspace/scratch/cargo-home"));
        assert_eq!(std::fs::read_link(home.join("registry")).unwrap(),
                   std::path::Path::new("/workspace/cargo-registry"));
        assert!(home.join("git").is_dir());
        assert!(std::fs::write(home.join("git/undeclared-data"), "bad").is_err());
        assert!(std::fs::create_dir(home.join("git/undeclared-root")).is_err());
        std::fs::write(home.join("private-admin"), "private").unwrap();
        assert!(std::fs::write("/workspace/cargo-registry/native-test-write", "bad").is_err());
        let address = "1.1.1.1:443".parse().unwrap();
        assert!(std::net::TcpStream::connect_timeout(
            &address, std::time::Duration::from_millis(100)).is_err());
    }
    "#,
    )
    .unwrap();
    let sysroot_output = Command::new("rustc")
        .args(["--print", "sysroot"])
        .output()
        .unwrap();
    assert!(sysroot_output.status.success());
    let sysroot =
        std::path::PathBuf::from(String::from_utf8(sysroot_output.stdout).unwrap().trim())
            .canonicalize()
            .unwrap();
    for name in ["cargo", "rustc", "rustdoc"] {
        symlink(
            format!("/workspace/toolchain/bin/{name}"),
            runtime.join(name),
        )
        .unwrap();
    }
    for name in ["cc", "ar", "as", "ld"] {
        symlink(format!("/usr/bin/{name}"), runtime.join(name)).unwrap();
    }
    let probe = Command::new(env!("CARGO_BIN_EXE_galla"))
        .arg("--kvist-sandbox-probe-v1")
        .env_clear()
        .output()
        .unwrap();
    assert!(
        probe.status.success(),
        "{}",
        String::from_utf8_lossy(&probe.stderr)
    );
    let probe: Value = serde_json::from_slice(&probe.stdout).unwrap();
    let mut value = request(false, true, false);
    value["resources"]["wall_time_ms"] = json!(120000);
    value["identities"]["backend"] = json!({
        "kind": "bubblewrap", "path": probe["backend"]["path"],
        "digest": probe["backend"]["digest"]
    });
    for (index, source) in [
        (0, &sysroot),
        (1, &runtime),
        (2, &scratch),
        (3, &workspace),
        (4, &registry),
    ] {
        value["grants"][index]["source"] = json!(source);
    }
    validate(&value).unwrap();
    let mut wrong_node = value.clone();
    wrong_node["grants"][4]["source"] = json!(archive);
    validate(&wrong_node).unwrap();
    let rejected = execute_request(&wrong_node);
    assert_eq!(rejected.status.code(), Some(3));
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("native Cargo data"));
    assert!(!scratch.join("cargo-home").exists());
    // Each conflict must fail before Cargo, without replacing caller state.
    for conflict in ["cargo-home", "home", "target"] {
        let path = scratch.join(conflict);
        symlink("/workspace/cargo-registry", &path).unwrap();
        let output = execute_request(&value);
        assert_eq!(output.status.code(), Some(3));
        assert!(String::from_utf8_lossy(&output.stderr).contains("conflicts"));
        assert_eq!(
            std::fs::read_link(&path).unwrap(),
            std::path::Path::new("/workspace/cargo-registry")
        );
        std::fs::remove_file(path).unwrap();
    }
    let output = execute_request(&value);
    for (path, before) in [&archive, &index, &source].into_iter().zip(&observed) {
        assert_eq!(
            &std::fs::read(path).unwrap(),
            before,
            "native cache changed"
        );
    }
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
    assert!(
        !scratch.join("cargo-home/private-admin").exists(),
        "admin is namespace-private"
    );
    assert!(!registry.join("native-test-write").exists());

    let metadata_scratch = root.path().join("metadata-scratch");
    std::fs::create_dir(&metadata_scratch).unwrap();
    std::fs::write(
        workspace.join("build.rs"),
        "fn main() { panic!(\"source-only metadata executed a build script\"); }\n",
    )
    .unwrap();
    let mut metadata = metadata_request(true, false);
    metadata["identities"] = value["identities"].clone();
    for (index, source) in [
        (0, &sysroot),
        (1, &runtime),
        (2, &metadata_scratch),
        (3, &workspace),
        (4, &registry),
    ] {
        metadata["grants"][index]["source"] = json!(source);
    }
    validate(&metadata).unwrap();
    let output = execute_request(&metadata);
    for (path, before) in [&archive, &index, &source].into_iter().zip(&observed) {
        assert_eq!(
            &std::fs::read(path).unwrap(),
            before,
            "metadata changed native cache data"
        );
    }
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["version"], json!(1));
    let packages = report["packages"].as_array().unwrap();
    let cached = packages
        .iter()
        .find(|package| package["name"] == "hex")
        .unwrap();
    assert_eq!(
        cached["source"],
        json!("registry+https://github.com/rust-lang/crates.io-index")
    );
    assert!(
        cached["manifest_path"]
            .as_str()
            .unwrap()
            .starts_with("/workspace/scratch/cargo-home/registry/src/"),
        "actual Cargo native manifest path: {}",
        cached["manifest_path"]
    );
    let local = packages
        .iter()
        .find(|package| package["name"] == "native-cache-fixture")
        .unwrap();
    assert!(local["targets"].as_array().unwrap().iter().any(|target| {
        target["kind"]
            .as_array()
            .unwrap()
            .contains(&json!("custom-build"))
    }));
    assert!(
        !metadata_scratch.join("target/debug").exists(),
        "metadata must not compile"
    );
    assert!(!metadata_scratch.join("cargo-home/.global-cache").exists());

    let missing_scratch = root.path().join("missing-scratch");
    std::fs::create_dir(&missing_scratch).unwrap();
    let mut missing = metadata_request(false, false);
    missing["identities"] = value["identities"].clone();
    for (index, source) in [
        (0, &sysroot),
        (1, &runtime),
        (2, &missing_scratch),
        (3, &workspace),
    ] {
        missing["grants"][index]["source"] = json!(source);
    }
    validate(&missing).unwrap();
    let output = execute_request(&missing);
    assert_eq!(
        output.status.code(),
        Some(101),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        output.stdout.is_empty(),
        "failed metadata must not synthesize a report"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("no matching package named `hex` found"),
        "{stderr}"
    );
    assert!(stderr.contains("offline mode"), "{stderr}");
}

#[test]
#[ignore = "explicit native trial requires installed Rust and Bubblewrap"]
fn native_serial_retry_process_limit_reports_exact_terminal_diagnostic() {
    use std::io::Write;
    use std::process::{Command, Stdio};

    support::require_outer_host();

    // The serial retry pair is only admitted in native verification, so the
    // fixture must be a native verification request carrying both variables.
    let mut value = request(false, false, false);
    value["environment"]["CARGO_BUILD_JOBS"] = json!("1");
    value["environment"]["RUST_TEST_THREADS"] = json!("1");
    // A real limit kill requires a small allowance: the payload forks 32
    // sleep children, well above the limit but far below the 4096 allowance.
    value["resources"]["max_processes"] = json!(4);
    // The payload emits an unterminated stderr line before forking so the
    // terminal diagnostic must appear on its own line after it.
    value["argv"] = json!([
        "/bin/sh",
        "-c",
        "printf 'unterminated payload stderr' >&2; for i in $(seq 1 32); do sleep 5 & done; wait"
    ]);

    // Bind the request to the actual runner, backend, and payload.
    let probe = Command::new(env!("CARGO_BIN_EXE_galla"))
        .arg("--kvist-sandbox-probe-v1")
        .env_clear()
        .output()
        .unwrap();
    assert!(
        probe.status.success(),
        "{}",
        String::from_utf8_lossy(&probe.stderr)
    );
    let probe: Value = serde_json::from_slice(&probe.stdout).unwrap();
    value["identities"]["runner"] = probe["runner"]["digest"].clone();
    value["identities"]["backend"]["path"] = probe["backend"]["path"].clone();
    value["identities"]["backend"]["digest"] = probe["backend"]["digest"].clone();

    // Author the payload at a real host origin the runner can mount.
    let temp = tempfile::tempdir().unwrap();
    let workspace = temp.path().join("workspace");
    std::fs::create_dir(&workspace).unwrap();
    let scratch = temp.path().join("scratch");
    std::fs::create_dir(&scratch).unwrap();
    let runtime = temp.path().join("runtime");
    std::fs::create_dir(&runtime).unwrap();
    // The payload's argv[0] must be a canonical absolute path that the
    // sandbox's /usr system tree can resolve.
    let sh = std::fs::canonicalize("/bin/sh").unwrap();
    value["argv"][0] = json!(sh);
    // Point the request's runtime grant at the real runtime directory.
    value["grants"][1]["source"] = json!(runtime);
    value["grants"][2]["source"] = json!(scratch);
    value["grants"][3]["source"] = json!(workspace);
    // Re-bind the command and mount plan identities after changing argv and
    // grant sources.
    let typed: galla::protocol::SandboxRequest = serde_json::from_value(value.clone()).unwrap();
    value["identities"]["command"] = json!(galla::protocol::command_identity(&typed.argv));
    value["identities"]["mount_plan"] = json!(galla::protocol::mount_plan_identity(&typed.grants));
    let bytes = serde_json::to_vec(&value).unwrap();

    let mut child = Command::new(env!("CARGO_BIN_EXE_galla"))
        .arg("--kvist-sandbox-request-v1")
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(&bytes).unwrap();
    let output = child.wait_with_output().unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);

    // The non-interactive process-limit kill must exit with the stable status
    // and end stderr with the exact diagnostic on its own line, even after
    // the unterminated payload output.
    assert_eq!(output.status.code(), Some(3), "{stderr}");
    assert!(
        stderr
            .trim_end()
            .ends_with("unterminated payload stderr\ngalla: process count limit exceeded"),
        "{stderr}"
    );
}

#[test]
#[ignore = "explicit native trial requires installed Rust and Bubblewrap"]
fn native_runner_fetches_locked_local_graph_without_endpoints_or_promotion() {
    use std::os::unix::fs::symlink;
    use std::process::Command;

    support::require_outer_host();

    let root = tempfile::Builder::new()
        .prefix(".native-local-graph-")
        .tempdir_in(env!("CARGO_MANIFEST_DIR"))
        .unwrap();
    let workspace = root.path().join("component");
    let scratch = root.path().join("scratch");
    let runtime = root.path().join("runtime");
    for directory in [&workspace, &scratch, &runtime] {
        std::fs::create_dir(directory).unwrap();
    }
    std::fs::create_dir(workspace.join("src")).unwrap();
    std::fs::write(workspace.join("src/lib.rs"), "").unwrap();
    std::fs::write(
        workspace.join("Cargo.toml"),
        "[package]\nname='native-local-graph'\nversion='0.0.0'\nedition='2024'\n",
    )
    .unwrap();
    let lock = "version=4\n[[package]]\nname='native-local-graph'\nversion='0.0.0'\n";
    std::fs::write(workspace.join("Cargo.lock"), lock).unwrap();
    let output = Command::new("rustc")
        .args(["--print", "sysroot"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let sysroot = std::path::PathBuf::from(String::from_utf8(output.stdout).unwrap().trim())
        .canonicalize()
        .unwrap();
    symlink("/workspace/toolchain/bin/cargo", runtime.join("cargo")).unwrap();
    symlink("/workspace/toolchain/bin/rustc", runtime.join("rustc")).unwrap();
    let probe = Command::new(env!("CARGO_BIN_EXE_galla"))
        .arg("--kvist-sandbox-probe-v1")
        .env_clear()
        .output()
        .unwrap();
    assert!(
        probe.status.success(),
        "{}",
        String::from_utf8_lossy(&probe.stderr)
    );
    let probe: Value = serde_json::from_slice(&probe.stdout).unwrap();
    let mut value = request(true, false, false);
    value["identities"]["backend"] = json!({
        "kind": "bubblewrap", "path": probe["backend"]["path"],
        "digest": probe["backend"]["digest"]
    });
    for (index, source) in [(0, &sysroot), (1, &runtime), (2, &scratch), (3, &workspace)] {
        value["grants"][index]["source"] = json!(source);
    }
    value["cache"]["lockfile"]["before_identity"] = json!(digest(lock));
    value["grants"][3]["identity"] = json!(digest(lock));
    validate(&value).unwrap();
    let mut changed = value.clone();
    changed["cache"]["lockfile"]["before_identity"] = json!(digest("unobserved-lock"));
    changed["grants"][3]["identity"] = json!(digest("unobserved-lock"));
    validate(&changed).unwrap();
    let rejected = execute_request(&changed);
    assert_eq!(
        rejected.status.code(),
        Some(3),
        "{}",
        String::from_utf8_lossy(&rejected.stderr)
    );
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("before identity"));
    assert!(
        !scratch.join("cargo-home").exists(),
        "bad precondition must not mutate scratch"
    );
    let output = execute_request(&value);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        std::fs::read_to_string(workspace.join("Cargo.lock")).unwrap(),
        lock
    );
    assert!(!String::from_utf8_lossy(&output.stderr).contains("promotion"));
    assert!(!scratch.join("cargo-home/.package-cache").exists());
    assert!(!root.path().join("project-cache").exists());
}
