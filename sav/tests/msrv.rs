//! Regression for the documented Rust toolchain floor.
//!
//! The supported floor is declared once, in the package metadata; the published
//! documentation must state the same version, and retained historical
//! evaluation notes must stay distinguishable from it. These assertions read
//! the crate's own manifest, package metadata, and documents only: no compiler
//! or provider run happens here, so the suite behaves the same in every lane.

use std::{fs, path::Path, process::Command};

/// The floor `Cargo.toml` must declare; documentation drift fails the test.
const SUPPORTED_RUST: &str = "1.95";

/// The language edition the manifest and the published docs must agree on.
const SUPPORTED_EDITION: &str = "2024";

fn manifest() -> String {
    fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml"))
        .expect("read package manifest")
}

fn document(name: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(name);
    fs::read_to_string(&path).unwrap_or_else(|error| panic!("read {}: {error}", path.display()))
}

/// The floor stated inside the `**Language Standards**` constraint bullet.
fn documented_rust_floor(requirements: &str) -> Option<&str> {
    let bullet = requirements
        .lines()
        .find(|line| line.contains("**Language Standards**"))?;
    bullet.split_once("Rust ")?.1.split_whitespace().next()
}

/// Every `rust-version = "x.y"` declaration in the manifest, in file order.
fn declared_rust_versions(manifest: &str) -> Vec<String> {
    manifest
        .lines()
        .filter_map(|line| line.split_once("rust-version"))
        .flat_map(|(_, assignment)| assignment.split('"').skip(1).step_by(2))
        .map(str::to_owned)
        .collect()
}

/// The `## Building` section of a README, without the following section.
fn building_section(readme: &str) -> Option<&str> {
    let section = readme.split_once("## Building")?.1;
    Some(match section.split_once("\n## ") {
        Some((head, _)) => head,
        None => section,
    })
}

#[test]
fn manifest_declares_the_supported_floor_once() {
    let contents = manifest();
    let declared = declared_rust_versions(&contents);
    assert_eq!(
        declared,
        [SUPPORTED_RUST],
        "Cargo.toml must declare exactly one rust-version floor: {declared:?}"
    );
    assert!(
        contents
            .lines()
            .any(|line| line.contains(&format!("edition = \"{SUPPORTED_EDITION}\""))),
        "Cargo.toml must declare edition {SUPPORTED_EDITION}"
    );
}

#[test]
fn package_metadata_reports_the_same_floor_and_edition() {
    let metadata = Command::new("cargo")
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args([
            "metadata",
            "--no-deps",
            "--offline",
            "--format-version",
            "1",
        ])
        .output()
        .expect("read packaged metadata");
    assert!(
        metadata.status.success(),
        "metadata failed: {}",
        String::from_utf8_lossy(&metadata.stderr)
    );

    let value: serde_json::Value =
        serde_json::from_slice(&metadata.stdout).expect("one metadata document");
    let name = env!("CARGO_PKG_NAME");
    let package = value["packages"]
        .as_array()
        .and_then(|packages| packages.iter().find(|package| package["name"] == name))
        .unwrap_or_else(|| panic!("no `{name}` package"));
    assert_eq!(
        package["rust_version"].as_str().unwrap_or_default(),
        SUPPORTED_RUST,
        "the packaged crate advertises a different compiler floor"
    );
    assert_eq!(
        package["edition"].as_str().unwrap_or_default(),
        SUPPORTED_EDITION
    );
}

#[test]
fn published_documents_state_the_supported_floor() {
    let requirements = document("REQUIREMENTS.md");
    assert_eq!(documented_rust_floor(&requirements), Some(SUPPORTED_RUST));

    let readme = document("README.md");
    let building = building_section(&readme).expect("README.md must document building");
    assert!(
        building.contains(&format!("MSRV Rust **{SUPPORTED_RUST}**"))
            && building.contains(&format!("Rust {SUPPORTED_EDITION} package")),
        "README.md must document the Rust {SUPPORTED_RUST} / edition {SUPPORTED_EDITION} floor"
    );
}

#[test]
fn retained_historical_reviews_do_not_state_the_supported_floor() {
    let review = document("tests/compliance_review_direct_transport.md");
    let finding = review
        .lines()
        .find(|line| line.starts_with("| D-6 |"))
        .expect("historical exact-floor evaluation finding");
    assert!(
        finding.contains(&format!("Declared MSRV is {SUPPORTED_RUST};"))
            && finding.contains("this review ran on 1.100.0")
            && finding.contains(&format!(
                "The {SUPPORTED_RUST} build was not separately run"
            )),
        "the original review must distinguish its measured compiler from the declared floor: {finding}"
    );
}
