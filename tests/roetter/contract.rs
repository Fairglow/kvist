//! External Roetter contract suite. Named cases are authored independently.
//!
//! The XDG routing case follows the fixture described in `tests/public-inputs.md`:
//! environment is controlled on an isolated child process (never in the shared
//! test process), and the child assertions run by re-executing this test binary
//! with a fixture-only marker to prevent recursion. The parent spawns one child
//! per scenario; each child selects its assertions from a fixture-only
//! scenario marker so the shared process environment is never modified.

use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

/// Marker selecting the child-fixture assertions inside this same executable.
const CHILD_ENV_MARKER: &str = "KVIST_CONTRACT_XDG_CHILD";
/// Fixture-only scenario selecting which child assertions to run.
const CHILD_SCENARIO_ENV: &str = "KVIST_CONTRACT_XDG_SCENARIO";

/// Child scenarios covering the cache root selection guarantees:
/// explicit XDG roots, `HOME` defaults for unset or empty XDG variables,
/// failure on invalid configured roots, and native Cargo home selection.
const SCENARIOS: [&str; 10] = [
    "explicit",
    "home-defaults",
    "home-defaults-empty",
    "relative-cache-xdg",
    "relative-state-xdg",
    "missing-home",
    "cargo-home-default",
    "cargo-home-relative",
    "cargo-home-root",
    "filesystem-root-xdg",
];

/// Test that standalone scope resolves Kvist-owned cache/state beneath the
/// selected XDG roots (or the documented `HOME` defaults when an XDG variable
/// is unset or empty) while project scope keeps both beneath the project's
/// `.kvist` directory, that invalid configured roots fail rather than falling
/// back, and that neither selection overrides the explicitly selected native
/// Cargo home.
///
/// Contract references:
/// - CONTRACT.md#scope-aware-runtime-state-routing
/// - CONTRACT.md#provided-interfaces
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
/// isolated child for each scenario, and fail if any child does not pass. The
/// parent's own environment is never modified.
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
    // The selectors select directories without creating them; keep them absent
    // below these roots (the roots themselves are created for canonicalization).
    for dir in [&xdg_cache, &xdg_state, &home, &cargo_home] {
        std::fs::create_dir_all(dir).expect("create sandbox root");
    }

    for scenario in SCENARIOS {
        let child = spawn_child(
            scenario,
            &sandbox,
            &xdg_cache,
            &xdg_state,
            &home,
            &cargo_home,
        );
        assert!(
            child.status.success(),
            "child fixture process for scenario {scenario:?} failed with status {:?}:\nstdout:\n{}\nstderr:\n{}",
            child.status,
            String::from_utf8_lossy(&child.stdout),
            String::from_utf8_lossy(&child.stderr)
        );
    }
}

/// Spawn this test binary as an isolated child for one scenario, with a
/// fully controlled environment. The child's output is piped into this
/// process so it stays out of the captured stream (the verifier rejects a
/// named case that appears more than once); it is surfaced only on failure.
fn spawn_child(
    scenario: &str,
    sandbox: &PathBuf,
    xdg_cache: &PathBuf,
    xdg_state: &PathBuf,
    home: &PathBuf,
    cargo_home: &PathBuf,
) -> Output {
    let mut command = Command::new(std::env::current_exe().expect("current executable"));
    command
        .arg("--exact")
        .arg("test_roetter_xdg_cache_root_resolution")
        .current_dir(sandbox)
        .env_remove("XDG_CACHE_HOME")
        .env_remove("XDG_STATE_HOME")
        .env_remove("HOME")
        .env_remove("CARGO_HOME")
        .env_remove(CHILD_ENV_MARKER)
        .env_remove(CHILD_SCENARIO_ENV)
        .env(CHILD_ENV_MARKER, "1")
        .env(CHILD_SCENARIO_ENV, scenario)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    match scenario {
        "explicit" => {
            command
                .env("XDG_CACHE_HOME", xdg_cache)
                .env("XDG_STATE_HOME", xdg_state)
                .env("HOME", home)
                .env("CARGO_HOME", cargo_home);
        }
        "home-defaults" => {
            // Both XDG variables unset: `HOME` defaults apply.
            command.env("HOME", home).env("CARGO_HOME", cargo_home);
        }
        "home-defaults-empty" => {
            // Empty XDG variables behave as unset.
            command
                .env("XDG_CACHE_HOME", "")
                .env("XDG_STATE_HOME", "")
                .env("HOME", home)
                .env("CARGO_HOME", cargo_home);
        }
        "relative-cache-xdg" => {
            command
                .env("XDG_CACHE_HOME", "relative-cache")
                .env("XDG_STATE_HOME", xdg_state)
                .env("HOME", home)
                .env("CARGO_HOME", cargo_home);
        }
        "relative-state-xdg" => {
            command
                .env("XDG_CACHE_HOME", xdg_cache)
                .env("XDG_STATE_HOME", "relative-state")
                .env("HOME", home)
                .env("CARGO_HOME", cargo_home);
        }
        "missing-home" => {
            // No XDG roots and no `HOME` to fall back on.
            command.env("CARGO_HOME", cargo_home);
        }
        "cargo-home-default" => {
            // `CARGO_HOME` unset: `HOME/.cargo` applies.
            command
                .env("XDG_CACHE_HOME", xdg_cache)
                .env("XDG_STATE_HOME", xdg_state)
                .env("HOME", home);
        }
        "cargo-home-relative" => {
            command
                .env("XDG_CACHE_HOME", xdg_cache)
                .env("XDG_STATE_HOME", xdg_state)
                .env("HOME", home)
                .env("CARGO_HOME", "relative-cargo");
        }
        "cargo-home-root" => {
            command
                .env("XDG_CACHE_HOME", xdg_cache)
                .env("XDG_STATE_HOME", xdg_state)
                .env("HOME", home)
                .env("CARGO_HOME", "/");
        }
        "filesystem-root-xdg" => {
            command
                .env("XDG_CACHE_HOME", "/")
                .env("XDG_STATE_HOME", xdg_state)
                .env("HOME", home)
                .env("CARGO_HOME", cargo_home);
        }
        other => panic!("unknown scenario {other:?}"),
    }

    command.output().expect("spawn isolated child process")
}

/// Child process: dispatch on the fixture-only scenario marker. All selector
/// calls read the child's controlled environment.
fn run_child_fixture() {
    let scenario = std::env::var(CHILD_SCENARIO_ENV).expect("scenario marker must be set");
    match scenario.as_str() {
        "explicit" => run_explicit_fixture(),
        "home-defaults" | "home-defaults-empty" => run_home_defaults_fixture(),
        "relative-cache-xdg" => run_relative_cache_fixture(),
        "relative-state-xdg" => run_relative_state_fixture(),
        "missing-home" => run_missing_home_fixture(),
        "cargo-home-default" => run_cargo_home_default_fixture(),
        "cargo-home-relative" => run_cargo_home_relative_fixture(),
        "cargo-home-root" => run_cargo_home_root_fixture(),
        "filesystem-root-xdg" => run_filesystem_root_xdg_fixture(),
        other => panic!("unknown scenario {other:?}"),
    }
}

/// Explicit XDG roots: standalone scope uses `$XDG_CACHE_HOME/kvist` and
/// `$XDG_STATE_HOME/kvist`, project scope uses `<project>/.kvist`, and the
/// explicitly selected `CARGO_HOME` is preserved regardless of scope.
fn run_explicit_fixture() {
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

/// Unset or empty XDG variables: standalone scope falls back to absolute
/// `HOME/.cache/kvist` and `HOME/.local/state/kvist`.
fn run_home_defaults_fixture() {
    let home = env_abs("HOME");
    let cargo_home = env_abs("CARGO_HOME");

    let standalone = roetter::state_root(None).expect("standalone state root with HOME defaults");
    assert_eq!(standalone.cache, home.join(".cache").join("kvist"));
    assert_eq!(
        standalone.state,
        home.join(".local").join("state").join("kvist")
    );
    assert_ne!(standalone.cache, standalone.state);

    assert_eq!(
        roetter::cache_receipt(None).expect("cache receipt with HOME defaults"),
        standalone.cache.join("cargo-cache.json")
    );
    assert_eq!(
        roetter::cache_operation_lock(None).expect("operation lock with HOME defaults"),
        standalone.state.join("cargo-cache-operation.lock")
    );

    // The explicitly selected native Cargo home is unaffected by XDG fallback.
    assert_eq!(
        roetter::rust::cache::home().expect("cargo home"),
        cargo_home
    );

    // Path selection must not create the fallback directories.
    assert!(
        !home.join(".cache").exists(),
        "selecting paths must not create HOME/.cache"
    );
    assert!(
        !home.join(".local").exists(),
        "selecting paths must not create HOME/.local"
    );
}

/// A relative `XDG_CACHE_HOME` is invalid: selection fails rather than
/// falling back to the working directory or `HOME`.
fn run_relative_cache_fixture() {
    assert!(
        roetter::state_root(None).is_err(),
        "relative XDG_CACHE_HOME must fail state_root"
    );
    assert!(
        roetter::cache_receipt(None).is_err(),
        "relative XDG_CACHE_HOME must fail cache_receipt"
    );
}

/// A relative `XDG_STATE_HOME` is invalid: selection fails rather than
/// falling back to the working directory or `HOME`.
fn run_relative_state_fixture() {
    assert!(
        roetter::state_root(None).is_err(),
        "relative XDG_STATE_HOME must fail state_root"
    );
    assert!(
        roetter::cache_operation_lock(None).is_err(),
        "relative XDG_STATE_HOME must fail cache_operation_lock"
    );
}

/// With no XDG roots and no `HOME`, there is no valid standalone root.
fn run_missing_home_fixture() {
    assert!(
        roetter::state_root(None).is_err(),
        "missing HOME with unset XDG roots must fail state_root"
    );
}

/// With `CARGO_HOME` unset, the native Cargo home defaults to `HOME/.cargo`.
fn run_cargo_home_default_fixture() {
    let home = env_abs("HOME");
    assert_eq!(
        roetter::rust::cache::home().expect("cargo home default"),
        home.join(".cargo")
    );
    assert!(
        !home.join(".cargo").exists(),
        "selecting the Cargo home must not create it"
    );
}

/// A relative `CARGO_HOME` is invalid explicit selection and must fail
/// rather than falling back to `HOME/.cargo`.
fn run_cargo_home_relative_fixture() {
    assert!(
        roetter::rust::cache::home().is_err(),
        "relative CARGO_HOME must fail rather than fall back to HOME/.cargo"
    );
}

/// The filesystem root is not a valid `CARGO_HOME`.
fn run_cargo_home_root_fixture() {
    assert!(
        roetter::rust::cache::home().is_err(),
        "filesystem-root CARGO_HOME must fail"
    );
}

/// The filesystem root is not a valid configured XDG root.
fn run_filesystem_root_xdg_fixture() {
    assert!(
        roetter::state_root(None).is_err(),
        "filesystem-root XDG_CACHE_HOME must fail state_root"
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
