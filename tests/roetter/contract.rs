//! External Roetter contract suite. Named cases are authored independently.
//!
//! The XDG routing case follows the fixture described in `tests/public-inputs.md`:
//! environment is controlled on an isolated child process (never in the shared
//! test process), and the child assertions run by re-executing this test binary
//! with a fixture-only marker to prevent recursion.

use std::path::PathBuf;
use std::process::{Command, Stdio};

/// Marker selecting the child-fixture assertions inside this same executable.
const CHILD_ENV_MARKER: &str = "KVIST_CONTRACT_XDG_CHILD";

/// Test that standalone scope resolves Kvist-owned cache/state beneath the
/// selected XDG roots while project scope keeps both beneath the project's
/// `.kvist` directory, and that neither selection overrides the explicitly
/// selected native Cargo home.
///
/// Contract references:
/// - CONTRACT.md#scope-aware-runtime-state-routing
/// - REQUIREMENTS.md#DEP-REQ-NATIVE-CACHE
#[test]
fn test_roetter_xdg_cache_root_resolution() {
    // The child process runs the same named test under a fixture-only marker.
    if std::env::var_os(CHILD_ENV_MARKER).is_some() {
        run_child_fixture();
        return;
    }
    run_parent();
}

/// Parent process: build a controlled environment, spawn this executable as an
/// isolated child, and fail if the child does not pass. The parent's own
/// environment is never modified.
fn run_parent() {
    // Keep the `TempDir` guard alive for the whole function: shadowing it
    // with `.path()` would drop it immediately and delete the sandbox.
    let sandbox_guard = tempfile::tempdir().expect("temporary sandbox");
    let sandbox = sandbox_guard.path().to_path_buf();

    // Distinct absolute temporary roots for every variable the selectors read.
    let xdg_cache = absolute(sandbox.join("xdg-cache"));
    let xdg_state = absolute(sandbox.join("xdg-state"));
    let home = absolute(sandbox.join("home"));
    let cargo_home = absolute(sandbox.join("cargo-home"));
    // The selectors select directories without creating them; keep them absent.
    for dir in [&xdg_cache, &xdg_state, &home, &cargo_home] {
        std::fs::create_dir_all(dir).expect("create sandbox root");
    }

    // The child re-runs this same test binary. If its libtest output were
    // inherited, the parent's captured stream would contain the named case and
    // the summary line twice, and the verifier rejects a named case that
    // appears more than once. Pipe the child's output into this process so it
    // stays out of the captured stream; surface it only when the child fails.
    let child = Command::new(std::env::current_exe().expect("current executable"))
        .arg("--exact")
        .arg("test_roetter_xdg_cache_root_resolution")
        .current_dir(sandbox)
        .env_remove("XDG_CACHE_HOME")
        .env_remove("XDG_STATE_HOME")
        .env_remove("HOME")
        .env_remove("CARGO_HOME")
        .env("XDG_CACHE_HOME", &xdg_cache)
        .env("XDG_STATE_HOME", &xdg_state)
        .env("HOME", &home)
        .env("CARGO_HOME", &cargo_home)
        .env(CHILD_ENV_MARKER, "1")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("spawn isolated child process");

    assert!(
        child.status.success(),
        "child fixture process failed with status {:?}:\nstdout:\n{}\nstderr:\n{}",
        child.status,
        String::from_utf8_lossy(&child.stdout),
        String::from_utf8_lossy(&child.stderr)
    );
}

/// Child process: all selector calls read the child's controlled environment.
fn run_child_fixture() {
    let xdg_cache = env_abs("XDG_CACHE_HOME");
    let xdg_state = env_abs("XDG_STATE_HOME");
    let home = env_abs("HOME");
    let cargo_home = env_abs("CARGO_HOME");

    // Standalone scope: separate XDG cache and state roots beneath `kvist`.
    let standalone = roetter::state_root(None).expect("standalone state root");
    assert_eq!(standalone.cache, xdg_cache.join("kvist"));
    assert_eq!(standalone.state, xdg_state.join("kvist"));
    assert_ne!(standalone.cache, standalone.state);

    assert_eq!(
        roetter::cache_receipt(None).expect("standalone cache receipt"),
        standalone.cache.join("cargo-cache.json")
    );
    assert_eq!(
        roetter::cache_operation_lock(None).expect("standalone operation lock"),
        standalone.state.join("cargo-cache-operation.lock")
    );

    // Project scope: cache and state both resolve beneath the project `.kvist`.
    let project = std::env::current_dir()
        .expect("fixture root")
        .join("project");
    std::fs::create_dir_all(&project).expect("create project fixture directory");
    let project = absolute(project);
    let project_scope = roetter::state_root(Some(&project)).expect("project state root");
    let project_kvist = project.join(".kvist");
    assert_eq!(project_scope.cache, project_kvist);
    assert_eq!(project_scope.state, project_kvist);

    assert_eq!(
        roetter::cache_receipt(Some(&project)).expect("project cache receipt"),
        project_kvist.join("cargo-cache.json")
    );
    assert_eq!(
        roetter::cache_operation_lock(Some(&project)).expect("project operation lock"),
        project_kvist.join("cargo-cache-operation.lock")
    );

    // The explicitly selected native Cargo home is preserved regardless of scope.
    assert_eq!(
        roetter::rust::cache::home().expect("cargo home"),
        cargo_home
    );

    // Path selection must not create the resolved state directories.
    for dir in [&xdg_cache, &xdg_state, &home, &project] {
        assert!(
            !dir.join("kvist").exists(),
            "selecting paths must not create {}/kvist",
            dir.display(),
        );
    }
    assert!(
        !project_kvist.exists(),
        "selecting paths must not create {}",
        project_kvist.display()
    );
}

fn env_abs(name: &str) -> PathBuf {
    let raw =
        std::env::var_os(name).unwrap_or_else(|| panic!("{name} must be set for the fixture"));
    let path = PathBuf::from(&raw);
    assert!(
        path.is_absolute(),
        "{name} must be absolute, got {}",
        path.display()
    );
    absolute(path)
}

fn absolute(path: PathBuf) -> PathBuf {
    if path.exists() {
        path.canonicalize().expect("canonicalize sandbox path")
    } else {
        path
    }
}
