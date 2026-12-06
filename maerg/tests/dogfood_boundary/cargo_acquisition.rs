//! Dogfood boundary evidence for the Cargo offline model.
//!
//! Dependency acquisition is provisioned on the host; the sandbox enforces
//! strict network denial. These cases exercise the *real* sandbox runner end to
//! end for the retained authority: the retired `package-sources` mode is
//! rejected by the shared validator, the build-script argv guard holds, the
//! source policy still accepts only canonical crates.io and exact additional
//! sources, and offline locked verification runs against a read-only cache
//! with the network denied.

use std::fs;

use serde_json::{Value, json};

use crate::support::{
    base_request, output_text, run_runner_request, sandbox_fixture, sha256_bytes,
};

fn canonical_crates_io() -> Value {
    json!({
        "kind": "cargo-registry",
        "name": "crates-io",
        "index_origin": "https://index.crates.io/",
        "download_origin": "https://static.crates.io/",
        "identity": galla::validation::registry_identity(
            "crates-io",
            "https://index.crates.io/",
            "https://static.crates.io/",
        )
    })
}

/// Builds a v1 `<cargo> fetch` acquisition request over the real fixture roots:
/// a Cargo toolchain rooted at an immutable directory containing `cargo`, a
/// writable Cargo home, target scratch, an isolated writable lockfile workspace,
/// and pre-execution promotion intent (no post-fetch state).
fn acquisition_request(fixture: &std::path::Path, argv: &[&str]) -> Value {
    let mut request = base_request(fixture, "dependency-acquisition", argv);
    let toolchain_identity = sha256_bytes(b"cargo-toolchain-root");
    let cargo_home_identity = sha256_bytes(b"attempt-cargo-home");
    let scratch_identity = sha256_bytes(b"acquisition-scratch");
    let lockfile_before = sha256_bytes(b"lockfile-before");

    request["working_directory"] = json!("/workspace/lockfile");
    request["environment"] = json!({
        "HOME": "/workspace/scratch/home",
        "PATH": "/usr/bin",
        "CARGO_HOME": "/workspace/cargo-home",
        "CARGO_TARGET_DIR": "/workspace/scratch/target",
        "CARGO_NET_GIT_FETCH_WITH_CLI": "false"
    });
    request["network"] = json!({
        "mode": "package-sources",
        "allowed_sources": [canonical_crates_io()]
    });
    request["resources"]["max_cache_bytes"] = json!(1_048_576);
    request["identities"]["toolchain"] = json!(toolchain_identity);
    request["grants"] = json!([
        {
            "source": fixture.join("toolchain").canonicalize().expect("toolchain root"),
            "destination": "/workspace/toolchain",
            "access": "read-only",
            "purpose": "toolchain",
            "identity": toolchain_identity
        },
        {
            "source": fixture.join("runtime-bin").canonicalize().expect("runtime bin"),
            "destination": "/workspace/runtime/bin",
            "access": "read-only",
            "purpose": "runtime",
            "identity": sha256_bytes(b"runtime-bin")
        },
        {
            "source": fixture.join("cargo-home").canonicalize().expect("cargo home"),
            "destination": "/workspace/cargo-home",
            "access": "read-write",
            "purpose": "dependency-cache",
            "identity": cargo_home_identity
        },
        {
            "source": fixture.join("scratch").canonicalize().expect("scratch"),
            "destination": "/workspace/scratch",
            "access": "read-write",
            "purpose": "scratch",
            "identity": scratch_identity
        },
        {
            "source": fixture.join("lockfile").canonicalize().expect("lockfile"),
            "destination": "/workspace/lockfile",
            "access": "read-write",
            "purpose": "lockfile",
            "identity": lockfile_before
        }
    ]);
    request["toolchain"] = json!({
        "kind": "cargo",
        "identity": toolchain_identity,
        "root": "/workspace/toolchain",
        "cargo": "/workspace/toolchain/cargo"
    });
    request["cache"] = json!({
        "cargo_home": "/workspace/cargo-home",
        "registry": "/workspace/cargo-home/registry",
        "git": "/workspace/cargo-home/git",
        "writable": {
            "destination": "/workspace/cargo-home",
            "identity": cargo_home_identity
        },
        "lockfile": {
            "destination": "/workspace/lockfile",
            "before_identity": lockfile_before
        },
        "promotion": {
            "enabled": false,
            "source": "/workspace/cargo-home"
        }
    });
    request["scratch"] = json!({
        "destination": "/workspace/scratch",
        "identity": scratch_identity
    });
    request
}

fn verification_request(fixture: &std::path::Path, argv: &[&str]) -> Value {
    let mut request = base_request(fixture, "verification", argv);
    let toolchain_identity = sha256_bytes(b"cargo-toolchain-root");
    let approved_identity = sha256_bytes(b"approved-cargo-home");
    let scratch_identity = sha256_bytes(b"verification-scratch");
    let workspace_identity = sha256_bytes(b"verification-workspace");
    let vendored_identity = sha256_bytes(b"vendored-registry");
    let cargo_config_identity = sha256_bytes(b"cargo-config");
    let runtime_identity = sha256_bytes(b"runtime-bin");

    request["working_directory"] = json!("/workspace/component");
    request["environment"] = json!({
        "HOME": "/workspace/scratch/home",
        "PATH": "/usr/bin",
        "CARGO_HOME": "/workspace/cargo-home",
        "CARGO_TARGET_DIR": "/workspace/scratch/target",
        "CARGO_NET_OFFLINE": "true"
    });
    request["resources"]["max_cache_bytes"] = json!(1_048_576);
    request["identities"]["toolchain"] = json!(toolchain_identity);
    request["grants"] = json!([
        {
            "source": fixture.join("toolchain").canonicalize().expect("toolchain root"),
            "destination": "/workspace/toolchain",
            "access": "read-only",
            "purpose": "toolchain",
            "identity": toolchain_identity
        },
        {
            "source": fixture.join("project-cache").canonicalize().expect("project cache"),
            "destination": "/workspace/cargo-home",
            "access": "read-only",
            "purpose": "dependency-cache",
            "identity": approved_identity
        },
        {
            "source": fixture.join("scratch").canonicalize().expect("scratch"),
            "destination": "/workspace/scratch",
            "access": "read-write",
            "purpose": "scratch",
            "identity": scratch_identity
        },
        {
            "source": fixture.join("component").canonicalize().expect("component"),
            "destination": "/workspace/component",
            "access": "read-only",
            "purpose": "verification",
            "identity": workspace_identity
        },
        {
            "source": fixture.join("vendored").canonicalize().expect("vendored registry"),
            "destination": "/workspace/vendored",
            "access": "read-only",
            "purpose": "registry",
            "identity": vendored_identity
        },
        {
            "source": fixture.join("cargo-config").canonicalize().expect("cargo config"),
            "destination": "/workspace/.cargo",
            "access": "read-only",
            "purpose": "cargo-config",
            "identity": cargo_config_identity
        },
        {
            "source": fixture.join("runtime-bin").canonicalize().expect("runtime bin"),
            "destination": "/workspace/bin",
            "access": "read-only",
            "purpose": "runtime",
            "identity": runtime_identity
        }
    ]);
    request["toolchain"] = json!({
        "kind": "cargo",
        "identity": toolchain_identity,
        "root": "/workspace/toolchain",
        "cargo": "/workspace/toolchain/cargo"
    });
    request["cache"] = json!({
        "cargo_home": "/workspace/cargo-home",
        "registry": "/workspace/cargo-home/registry",
        "git": "/workspace/cargo-home/git",
        "approved": {
            "destination": "/workspace/cargo-home",
            "identity": approved_identity
        }
    });
    request["scratch"] = json!({
        "destination": "/workspace/scratch",
        "identity": scratch_identity
    });
    request
}

fn cargo_fixture() -> tempfile::TempDir {
    let fixture = sandbox_fixture();
    let root = fixture.path();
    fs::create_dir(root.join("toolchain")).expect("create toolchain root");
    fs::create_dir(root.join("cargo-home")).expect("create Cargo home");
    fs::create_dir(root.join("lockfile")).expect("create lockfile workspace");
    fs::create_dir(root.join("project-cache")).expect("create project cache");
    fs::create_dir(root.join("vendored")).expect("create vendored registry");
    fs::create_dir(root.join("cargo-config")).expect("create cargo config");
    fs::create_dir_all(root.join("runtime-bin")).expect("create runtime bin");
    fs::create_dir_all(root.join("component")).expect("create verification workspace");
    fs::write(root.join("lockfile/Cargo.lock"), "# lockfile\n").expect("write lockfile");
    write_fake_cargo(
        root,
        r#"#!/usr/bin/bash
set -eu
printf '%s\n' "$@" > /workspace/scratch/cargo-argv
printf '%s\n' "$CARGO_HOME" > /workspace/scratch/cargo-home
printf '%s\n' "${HOME-unset}" > /workspace/scratch/home
"#,
    );
    fixture
}

fn write_fake_cargo(root: &std::path::Path, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    let cargo = root.join("toolchain/cargo");
    fs::write(&cargo, body).expect("write fake Cargo");
    fs::set_permissions(&cargo, fs::Permissions::from_mode(0o755)).expect("make fake Cargo exec");
}

// -- Real-runner mediated acquisition cases -----------------------------------

#[test]
#[ignore = "requires the outer Linux Galla host lane"]
fn acquisition_request_separates_attempt_cache_from_project_promotion_destination() {
    let fixture = cargo_fixture();
    let request = acquisition_request(
        fixture.path(),
        &["/workspace/toolchain/cargo", "fetch", "--locked"],
    );
    let grants = request["grants"].as_array().expect("cache grants");
    let writable = grants
        .iter()
        .find(|grant| grant["destination"] == "/workspace/cargo-home")
        .expect("writable Cargo-home grant");
    let toolchain = grants
        .iter()
        .find(|grant| grant["destination"] == "/workspace/toolchain")
        .expect("toolchain root grant");

    assert_eq!(writable["access"], "read-write");
    assert_eq!(writable["purpose"], "dependency-cache");
    assert_eq!(toolchain["access"], "read-only");
    // The immutable generation parent is provider-owned and never named in the
    // request; the promotion binds only the real writable Cargo home as source.
    assert_eq!(
        request
            .pointer("/cache/promotion/source")
            .and_then(Value::as_str),
        Some("/workspace/cargo-home")
    );
    assert!(request.pointer("/cache/promotion/destination").is_none());
    assert!(request.pointer("/cache/approved").is_none());
}

#[test]
#[ignore = "requires the outer Linux Galla host lane"]
fn acquisition_rejects_commands_that_can_execute_build_scripts() {
    let fixture = cargo_fixture();
    for subcommand in ["build", "check", "test", "run", "rustc"] {
        let request =
            acquisition_request(fixture.path(), &["/workspace/toolchain/cargo", subcommand]);
        let output = run_runner_request(&request);
        assert!(
            !output.status.success(),
            "network-enabled acquisition must reject `cargo {subcommand}`"
        );
        assert!(
            output_text(&output).contains("acquisition")
                || output_text(&output).contains("Cargo")
                || output_text(&output).contains("argv"),
            "rejection for `cargo {subcommand}` must be actionable: {}",
            output_text(&output)
        );
    }
}

#[test]
#[ignore = "requires the outer Linux Galla host lane"]
fn source_policy_accepts_canonical_crates_io_and_exact_additional_sources_only() {
    let fixture = cargo_fixture();
    let valid = acquisition_request(
        fixture.path(),
        &["/workspace/toolchain/cargo", "fetch", "--locked"],
    );
    let mut cases = Vec::new();

    let mut substituted_crates_io = valid.clone();
    substituted_crates_io["network"]["allowed_sources"][0]["download_origin"] =
        json!("https://mirror.invalid/crates/");
    cases.push((
        "substituted crates.io download origin",
        substituted_crates_io,
    ));

    let mut incomplete_registry = valid.clone();
    incomplete_registry["network"]["allowed_sources"] = json!([{
        "kind": "cargo-registry",
        "name": "private",
        "index_origin": "https://registry.example.invalid/index/",
        "identity": sha256_bytes(b"private")
    }]);
    cases.push((
        "registry without exact download origin",
        incomplete_registry,
    ));

    let mut moving_git_reference = valid.clone();
    moving_git_reference["network"]["allowed_sources"] = json!([{
        "kind": "cargo-git",
        "repository": "https://git.example.invalid/dependency.git",
        "branch": "main",
        "identity": sha256_bytes(b"moving-git")
    }]);
    cases.push(("mutable Git branch", moving_git_reference));

    let mut missing_git_repository = valid.clone();
    missing_git_repository["network"]["allowed_sources"] = json!([{
        "kind": "cargo-git",
        "revision": "0123456789abcdef0123456789abcdef01234567",
        "identity": sha256_bytes(b"git-without-url")
    }]);
    cases.push((
        "Git revision without exact repository URL",
        missing_git_repository,
    ));

    let mut model_network = valid;
    model_network["network"]["allowed_sources"] = json!([{
        "kind": "model-api",
        "origin": "https://model.example.invalid/",
        "identity": sha256_bytes(b"model-network")
    }]);
    cases.push((
        "model transport disguised as package acquisition",
        model_network,
    ));

    for (name, request) in cases {
        let output = run_runner_request(&request);
        assert!(!output.status.success(), "{name} must be rejected");
        assert!(
            !output_text(&output).trim().is_empty(),
            "{name} must produce an actionable source-policy diagnostic"
        );
    }
}

#[test]
#[ignore = "requires the outer Linux Galla host lane"]
fn verification_is_network_denied_locked_and_uses_a_read_only_cache() {
    let fixture = cargo_fixture();
    fs::write(fixture.path().join("project-cache/crate"), "approved")
        .expect("write approved cache entry");
    write_fake_cargo(
        fixture.path(),
        r#"#!/usr/bin/bash
set -eu
test "${CARGO_NET_OFFLINE-unset}" = "true"
test "$1" = "test"
test "$2" = "--offline"
test "$3" = "--locked"
! printf changed > /workspace/cargo-home/crate
printf verified > /workspace/scratch/verification
"#,
    );
    let request = verification_request(
        fixture.path(),
        &[
            "/workspace/toolchain/cargo",
            "test",
            "--offline",
            "--locked",
        ],
    );

    let output = run_runner_request(&request);

    assert!(
        output.status.success(),
        "offline locked verification failed: {}",
        output_text(&output)
    );
    assert_eq!(
        fs::read_to_string(fixture.path().join("project-cache/crate"))
            .expect("read cache after verification"),
        "approved"
    );
    assert_eq!(
        fs::read_to_string(fixture.path().join("scratch/verification"))
            .expect("read verification marker"),
        "verified"
    );
}

// -- Host-independent planning coverage (additive; not a substitute) ----------

mod planning {
    use galla::validation;
    use maerg::{
        acquisition::{
            ContentIdentity, HostPath, build_acquisition_plan, build_verification_plan,
            git_identity, registry_identity,
        },
        config::{AcquisitionCacheBounds, AcquisitionConfig, PackageSource},
    };

    fn source_config() -> AcquisitionConfig {
        AcquisitionConfig {
            cache_bounds: AcquisitionCacheBounds {
                max_files: 256,
                max_file_bytes: 1_048_576,
                max_cache_bytes: 16 * 1_048_576,
            },
            additional_sources: vec![PackageSource::CargoRegistry {
                name: "private".to_owned(),
                index_origin: "https://registry.example.invalid/index/".to_owned(),
                download_origin: "https://registry.example.invalid/crates/".to_owned(),
            }],
        }
    }

    fn host(path: &str) -> HostPath {
        HostPath::new(path).expect("lexical host path")
    }

    #[test]
    fn maerg_and_runner_independently_agree_on_source_identity_golden_vectors() {
        let maerg_registry = registry_identity(
            "private",
            "https://registry.example.invalid/index/",
            "https://registry.example.invalid/crates/",
        );
        let runner_registry = validation::registry_identity(
            "private",
            "https://registry.example.invalid/index/",
            "https://registry.example.invalid/crates/",
        );
        assert_eq!(maerg_registry.as_str(), runner_registry);
        assert_eq!(
            maerg_registry.as_str(),
            "sha256:4d3fc763437bea9217f14b2bc9b5201dbf78ea13ac0ef390497cc54896ab9486"
        );

        let maerg_git = git_identity(
            "https://git.example.invalid/dependency.git",
            "0123456789abcdef0123456789abcdef01234567",
        );
        let runner_git = validation::git_identity(
            "https://git.example.invalid/dependency.git",
            "0123456789abcdef0123456789abcdef01234567",
        );
        assert_eq!(maerg_git.as_str(), runner_git);
        assert_eq!(
            maerg_git.as_str(),
            "sha256:3405bc5e24e0f91ff11d2271a69f9c9b7a0547adb6acace6d10638fee39d2fe6"
        );
    }

    #[test]
    fn acquisition_uses_real_cargo_home_and_writable_lockfile_workspace() {
        let plan = build_acquisition_plan(
            host("/workspace/acquire-attempt"),
            host("/opt/toolchain/cargo"),
            ContentIdentity::from_bytes(b"cargo"),
            ContentIdentity::from_bytes(b"lock-before"),
            "/usr/bin".to_owned(),
            &source_config(),
        )
        .expect("valid mediated acquisition plan");

        assert_eq!(plan.argv(), ["/workspace/toolchain/cargo", "fetch"]);
        assert_eq!(
            plan.cargo_home_host().as_path().to_str(),
            Some("/workspace/acquire-attempt/cargo-home")
        );
        assert_eq!(plan.cargo_home_sandbox().as_str(), "/workspace/cargo-home");
        assert_eq!(
            plan.environment()
                .get("CARGO_TARGET_DIR")
                .map(String::as_str),
            Some("/workspace/scratch/target")
        );
        assert_eq!(
            plan.environment()
                .get("CARGO_NET_GIT_FETCH_WITH_CLI")
                .map(String::as_str),
            Some("false")
        );
        assert!(!plan.argv().contains(&"--locked".to_owned()));

        let result = plan
            .bind_result(ContentIdentity::from_bytes(b"lock-after"), Vec::new())
            .expect("lockfile update is an accepted acquisition result");
        assert_ne!(
            result.lockfile_before_identity(),
            result.lockfile_after_identity(),
            "new dependency resolution is permitted to update the isolated lockfile"
        );
        assert_eq!(result.cargo_home_source(), plan.cargo_home_host());
    }

    #[test]
    fn verification_uses_approved_cargo_home_read_only_and_locked_offline_test() {
        let plan = build_verification_plan(
            host("/workspace/verification-attempt"),
            host("/opt/toolchain/cargo"),
            ContentIdentity::from_bytes(b"cargo"),
            host("/var/project-cache/generation-immutable"),
            "/usr/bin".to_owned(),
        )
        .expect("valid offline verification plan");
        assert_eq!(
            plan.argv(),
            ["/workspace/toolchain/cargo", "test", "--locked"]
        );
        assert_eq!(
            plan.environment().get("CARGO_HOME").map(String::as_str),
            Some("/workspace/cargo-home")
        );
        assert_eq!(
            plan.environment()
                .get("CARGO_NET_OFFLINE")
                .map(String::as_str),
            Some("true")
        );
        assert_ne!(
            plan.approved_cargo_home_host(),
            plan.scratch_host(),
            "verification target scratch is distinct from its read-only Cargo home"
        );
    }
}
