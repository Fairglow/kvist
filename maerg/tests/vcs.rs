#![cfg(target_os = "linux")]

use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

use maerg::init::initialize;
#[cfg(target_os = "linux")]
use maerg::{project_state::inspect, vcs::VcsArtifactState};
use tempfile::TempDir;

fn run_kvist(arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_kvist"))
        .args(arguments)
        .output()
        .expect("run kvist")
}

fn run(program: &str, arguments: &[&str], directory: &Path) -> Output {
    Command::new(program)
        .args(arguments)
        .current_dir(directory)
        .output()
        .expect("run VCS command")
}

/// Parse the canonical JSON `kvist doctor` emits and return its
/// `detail.vcs` record. The CLI never renders human text; the
/// tracking summary, diagnostic, and per-artifact states live in
/// this value.
fn doctor_vcs(output: &Output) -> serde_json::Value {
    let value: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("doctor emits one JSON value");
    value["inspection"]["detail"]["vcs"].clone()
}

fn artifact_state(vcs: &serde_json::Value, path: &str) -> Option<String> {
    vcs["artifacts"]
        .as_array()?
        .iter()
        .find(|artifact| artifact["path"].as_str() == Some(path))
        .and_then(|artifact| artifact["state"].as_str().map(str::to_owned))
}

#[cfg(target_os = "linux")]
fn command_exists(program: &str) -> bool {
    Command::new(program).arg("--version").output().is_ok()
}

fn create_complete_component(path: &Path) {
    fs::create_dir_all(path).expect("create component");
    for name in [
        "REQUIREMENTS.md",
        "CONTRACT.md",
        "DESIGN.md",
        "TODOS.yaml",
        "IMPL.md",
    ] {
        fs::write(path.join(name), "fixture").expect("write artifact");
    }
}

#[test]
fn doctor_reports_git_tracked_and_ignored_durable_artifacts_without_mutation() {
    let project = TempDir::new().expect("project");
    initialize(project.path()).expect("initialize");
    create_complete_component(&project.path().join("src/child"));
    fs::write(project.path().join(".gitignore"), "/src/IMPL.md\n").expect("write ignore rule");

    assert!(
        run("git", &["init", "--quiet"], project.path())
            .status
            .success()
    );
    assert!(
        run("git", &["add", "--all"], project.path())
            .status
            .success()
    );
    let before = run("git", &["status", "--porcelain=v1"], project.path()).stdout;

    let output = run_kvist(&[
        "doctor",
        project.path().to_str().expect("UTF-8 project path"),
    ]);

    assert!(output.status.success());
    assert!(output.stderr.is_empty());
    let vcs = doctor_vcs(&output);
    assert_eq!(
        vcs["summary"], "required durable artifacts need attention",
        "{vcs}"
    );
    // The machine-local configuration is not a durable VCS-tracked artifact.
    assert_eq!(artifact_state(&vcs, "kvist.toml"), None, "{vcs}");
    let root_documentation = Path::new("src").join("IMPL.md");
    assert_eq!(
        artifact_state(&vcs, &root_documentation.to_string_lossy()),
        Some("ignored".to_owned()),
        "{vcs}"
    );
    let nested_contract = Path::new("src").join("child").join("CONTRACT.md");
    let inspection = inspect(project.path()).unwrap();
    assert!(inspection.vcs.artifacts.iter().any(|artifact| {
        artifact.path == nested_contract && artifact.state == VcsArtifactState::Tracked
    }));
    // A tracked artifact is not reported as needing attention: it
    // appears in `artifacts` with state `tracked`, not as a defect.
    assert_eq!(
        artifact_state(&vcs, &nested_contract.to_string_lossy()),
        Some("tracked".to_owned()),
        "{vcs}"
    );
    assert_eq!(
        run("git", &["status", "--porcelain=v1"], project.path()).stdout,
        before
    );
}

#[test]
fn doctor_reports_when_no_supported_vcs_repository_contains_the_project() {
    let project = TempDir::new().expect("project");
    initialize(project.path()).expect("initialize");

    let output = run_kvist(&[
        "doctor",
        project.path().to_str().expect("UTF-8 project path"),
    ]);

    assert!(output.status.success());
    let vcs = doctor_vcs(&output);
    assert_eq!(vcs["summary"], "no supported VCS repository found", "{vcs}");
    assert_eq!(vcs["vcs"], serde_json::Value::Null);
    assert_eq!(vcs["repository_root"], serde_json::Value::Null);
}

#[test]
fn doctor_reports_a_malformed_git_repository_as_an_inspection_failure() {
    let project = TempDir::new().expect("project");
    initialize(project.path()).expect("initialize");
    fs::create_dir(project.path().join(".git")).expect("create malformed Git directory");
    fs::write(project.path().join(".git/config"), "[core\n").expect("write malformed config");

    let output = run_kvist(&[
        "doctor",
        project.path().to_str().expect("UTF-8 project path"),
    ]);

    assert!(output.status.success());
    let vcs = doctor_vcs(&output);
    assert_eq!(vcs["summary"], "inspection failed", "{vcs}");
    assert!(
        vcs["diagnostic"]
            .as_str()
            .is_some_and(|diagnostic| diagnostic.contains("cannot inspect Git")),
        "{vcs}"
    );
}

#[cfg(target_os = "linux")]
#[test]
fn doctor_tracks_git_artifacts_in_non_utf8_component_paths() {
    use std::{ffi::OsString, os::unix::ffi::OsStringExt};

    let project = TempDir::new().expect("project");
    initialize(project.path()).expect("initialize");
    let component_name = OsString::from_vec(b"child-\xff".to_vec());
    let component = project.path().join("src").join(&component_name);
    create_complete_component(&component);
    assert!(
        run("git", &["init", "--quiet"], project.path())
            .status
            .success()
    );
    assert!(
        run("git", &["add", "--all"], project.path())
            .status
            .success()
    );

    let inspection = inspect(project.path()).expect("inspect");
    let expected_path = Path::new("src")
        .join(component_name)
        .join("REQUIREMENTS.md");
    assert!(
        inspection.vcs.artifacts.iter().any(|artifact| {
            artifact.path == expected_path && artifact.state == VcsArtifactState::Tracked
        }),
        "non-UTF-8 component artifact should remain tracked"
    );
}

#[cfg(target_os = "linux")]
#[test]
fn doctor_reports_jj_snapshot_tracking_when_jj_is_available() {
    if !command_exists("jj") {
        return;
    }

    let project = TempDir::new().expect("project");
    initialize(project.path()).expect("initialize");
    fs::rename(
        project.path().join("src"),
        project.path().join("--components"),
    )
    .expect("move component root");
    fs::write(
        project.path().join("kvist.toml"),
        "schema_version = 1\ncomponent_root = \"--components\"\n[vcs]\nkind = \"jj\"\n",
    )
    .expect("select jj");
    assert!(
        run("jj", &["git", "init", "--no-colocate", "."], project.path())
            .status
            .success()
    );
    assert!(
        run("jj", &["file", "list", "-r", "@"], project.path())
            .status
            .success()
    );
    assert!(
        run(
            "jj",
            &[
                "config",
                "set",
                "--repo",
                "templates.file_list",
                "\"\\\"decorated\\\"\"",
            ],
            project.path(),
        )
        .status
        .success()
    );
    fs::write(project.path().join("dirty.txt"), "not snapshotted").expect("write dirty file");
    let before_operation = run(
        "jj",
        &["--ignore-working-copy", "op", "log", "-T", "id", "-n", "1"],
        project.path(),
    )
    .stdout;

    let output = run_kvist(&[
        "doctor",
        project.path().to_str().expect("UTF-8 project path"),
    ]);

    assert!(output.status.success());
    let vcs = doctor_vcs(&output);
    // The `--components` path is reported as a tracked artifact in
    // the JSON record; the human-text spellings are gone.
    assert_eq!(vcs["vcs"], "jj", "{vcs}");
    assert_eq!(
        artifact_state(&vcs, "--components/REQUIREMENTS.md"),
        Some("tracked".to_owned()),
        "{vcs}"
    );
    assert_eq!(artifact_state(&vcs, "src/REQUIREMENTS.md"), None, "{vcs}");
    let inspection = inspect(project.path()).unwrap();
    assert!(inspection.vcs.artifacts.iter().any(|artifact| {
        artifact.path == Path::new("--components/REQUIREMENTS.md")
            && artifact.state == VcsArtifactState::Tracked
    }));
    assert!(
        vcs["diagnostic"]
            .as_str()
            .is_some_and(|diagnostic| diagnostic
                .contains("jj inspection uses its saved working-copy snapshot")),
        "{vcs}"
    );
    assert_eq!(
        run(
            "jj",
            &["--ignore-working-copy", "op", "log", "-T", "id", "-n", "1"],
            project.path(),
        )
        .stdout,
        before_operation
    );
    assert!(
        run(
            "jj",
            &[
                "--ignore-working-copy",
                "file",
                "list",
                "-r",
                "@",
                "-T",
                "path",
                "root:\"dirty.txt\"",
            ],
            project.path(),
        )
        .stdout
        .is_empty()
    );
}
