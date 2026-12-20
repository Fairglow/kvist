//! Operator configuration authority stays distinct from shared mechanics.

use std::fs;
use std::process::{Command, Stdio};

#[test]
fn both_operator_frontends_honor_the_same_vendor_policy() {
    let project = tempfile::tempdir().unwrap();
    fs::write(project.path().join("Cargo.lock"), "version=4\n").unwrap();
    fs::write(project.path().join("Cargo.toml"), "[workspace]\n").unwrap();
    fs::create_dir(project.path().join(".kvist")).unwrap();
    fs::write(
        project.path().join(".kvist/vendor.toml"),
        "[limits]\nmax_entries=0\n",
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_kvist"))
        .arg("vendor")
        .arg(project.path())
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(
        !output.status.success(),
        "Kvist ignored the shared invalid policy: {output:?}"
    );
    assert!(!project.path().join(".kvist/vendored").exists());
}

#[test]
fn component_queues_conform_to_the_native_schema() {
    for (component, queue) in [
        ("blad", include_str!("../../blad/TODOS.yaml")),
        ("galla", include_str!("../../galla/TODOS.yaml")),
        ("maerg", include_str!("../TODOS.yaml")),
        ("roetter", include_str!("../../roetter/TODOS.yaml")),
        ("sav", include_str!("../../sav/TODOS.yaml")),
        ("skott", include_str!("../../skott/TODOS.yaml")),
    ] {
        maerg::task_queue::parse(queue).unwrap_or_else(|error| panic!("{component}: {error}"));
    }
}

#[test]
fn invalid_project_configuration_never_silently_selects_host_acquisition() {
    let project = tempfile::tempdir().unwrap();
    fs::write(project.path().join("Cargo.lock"), "version=4\n").unwrap();
    fs::write(project.path().join("Cargo.toml"), "[workspace]\n").unwrap();
    fs::write(project.path().join("kvist.toml"), "invalid = [").unwrap();
    for args in [vec!["vendor"], vec!["--json", "vendor"]] {
        let output = Command::new(env!("CARGO_BIN_EXE_kvist"))
            .args(args)
            .arg(project.path())
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(!output.status.success(), "{output:?}");
        assert!(!project.path().join(".kvist").exists());
    }
}

/// Removes the host-triple suffix rustup prints for installed toolchains
/// (`stable-x86_64-unknown-linux-gnu`) so the result is the bare channel
/// form that `validate_channel` accepts and a `rust-toolchain.toml` pin
/// records. Mirrors the convention of `offline_cargo_verification_e2e.rs`.
fn strip_host_triple(name: &str) -> &str {
    name.strip_suffix("-x86_64-unknown-linux-gnu")
        .or_else(|| name.strip_suffix("-aarch64-unknown-linux-gnu"))
        .unwrap_or(name)
}

/// The configured rustup default channel, so the explicit vendoring pass can
/// resolve its toolchain without a project pin. `None` when rustup is absent
/// or no default is configured.
fn rustup_default_channel() -> Option<String> {
    let output = Command::new("rustup").arg("default").output().ok()?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8_lossy(&output.stdout)
        .split_whitespace()
        .next()
        .filter(|name| !name.starts_with('-'))
        .map(strip_host_triple)
        .map(str::to_owned)
}

/// The first installed rustup channel whose cargo the explicit toolchain
/// selection resolves, so the fixture can pin it instead of depending on the
/// ambient default (ADR-0012). `None` when no installed channel resolves.
fn installed_resolvable_channel() -> Option<String> {
    let listing = Command::new("rustup")
        .args(["toolchain", "list"])
        .output()
        .ok()?;
    if !listing.status.success() {
        return None;
    }
    String::from_utf8_lossy(&listing.stdout)
        .lines()
        .filter_map(|line| line.split_whitespace().next())
        .filter(|name| !name.starts_with('-'))
        .map(strip_host_triple)
        .filter(|name| maerg::toolchain::validate_channel(name, "vendoring fixture").is_ok())
        .find(|name| {
            Command::new("rustup")
                .args(["which", "cargo", "--toolchain", name])
                .env_remove("RUSTUP_TOOLCHAIN")
                .env("RUSTUP_AUTO_INSTALL", "0")
                .output()
                .is_ok_and(|output| {
                    output.status.success()
                        && !String::from_utf8_lossy(&output.stdout).trim().is_empty()
                })
        })
        .map(str::to_owned)
}

#[test]
fn operator_custom_vendor_destination_preserves_relative_and_absolute_selection() {
    for relative in [false, true] {
        let project = tempfile::tempdir().unwrap();
        fs::write(project.path().join("Cargo.lock"), "version=4\n").unwrap();
        fs::write(project.path().join("Cargo.toml"), "[workspace]\n").unwrap();
        // The explicit vendoring pass resolves the project's toolchain pin, or
        // the rustup default when no pin exists (ADR-0012). An environment
        // with neither lacks the host prerequisite this native lane needs:
        // pin an installed channel when the default is absent so the lane
        // runs wherever a toolchain exists; when no channel resolves at all,
        // the case self-skips with the actionable guidance and never fails
        // (the convention of the native e2e suites).
        if rustup_default_channel().is_none() {
            match installed_resolvable_channel() {
                Some(channel) => {
                    fs::write(
                        project.path().join("rust-toolchain.toml"),
                        format!("[toolchain]\nchannel = \"{channel}\"\n"),
                    )
                    .unwrap();
                }
                None => {
                    eprintln!(
                        "skip: no resolvable Rust toolchain for explicit vendoring; set a rustup default or pin a channel, then run `kvist toolchain .`"
                    );
                    continue;
                }
            }
        }
        let target = project.path().join("offline-registry");
        let argument = if relative {
            std::path::Path::new("offline-registry")
        } else {
            &target
        };
        let output = Command::new(env!("CARGO_BIN_EXE_kvist"))
            .args(["vendor", "--vendored-dir"])
            .arg(argument)
            .arg(project.path())
            .current_dir(project.path())
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(target.is_dir(), "{output:?}");
        assert!(!project.path().join(".kvist/vendored").exists());
    }
}

#[test]
fn native_rust_enforcement_preserves_and_ignores_legacy_export_interruption() {
    let project = tempfile::tempdir().unwrap();
    fs::write(project.path().join("Cargo.lock"), "version=4\n").unwrap();
    fs::write(project.path().join("Cargo.toml"), "[workspace]\n").unwrap();
    fs::create_dir_all(project.path().join(".kvist/vendor-publication")).unwrap();
    let marker = project.path().join(".kvist/vendor-publication/retained");
    fs::write(&marker, "interrupted export").unwrap();
    let home = project.path().join("native-home");
    fs::create_dir(&home).unwrap();
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "native_rust_enforcement_probe"])
        .env("CARGO_HOME", &home)
        .env("KVIST_NATIVE_ENFORCEMENT_PROJECT", project.path())
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(fs::read_to_string(marker).unwrap(), "interrupted export");
    assert!(!project.path().join(".kvist/vendored").exists());
    assert!(!project.path().join(".kvist/cargo-cache.json").exists());
}

#[test]
fn native_rust_enforcement_probe() {
    let Some(project) = std::env::var_os("KVIST_NATIVE_ENFORCEMENT_PROJECT") else {
        return;
    };
    let enforcement =
        maerg::language_vendoring::enforce_vendoring(std::path::Path::new(&project), false, None)
            .unwrap();
    assert_eq!(enforcement.language, "rust");
    assert_eq!(
        enforcement.vendored_dir,
        std::path::PathBuf::from(std::env::var_os("CARGO_HOME").unwrap())
    );
    assert!(enforcement.mounts.is_empty());
}
