use std::{
    path::Path,
    process::{Command, Output},
};

use tempfile::TempDir;

fn run_kvist(arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_kvist"))
        .args(arguments)
        .output()
        .expect("run kvist command")
}

#[test]
fn phase_one_cli_workflow_initializes_generates_validates_and_renders() {
    let project = TempDir::new().expect("create temporary project");
    let component = project.path().join("src/network");
    let component_path = component.to_str().expect("UTF-8 component path");
    let project_path = project.path().to_str().expect("UTF-8 project path");
    let requirements = component.join("REQUIREMENTS.md");

    let init = run_kvist(&["init", project_path]);
    assert!(init.status.success());
    assert!(init.stderr.is_empty());

    let generate = run_kvist(&["component", "new", component_path]);
    assert!(generate.status.success());
    assert!(generate.stderr.is_empty());

    let validate = Command::new(env!("CARGO_BIN_EXE_kvist"))
        .args(["component", "validate", component_path])
        .current_dir(project.path())
        .output()
        .expect("run component validate");
    assert!(validate.status.success());
    assert!(validate.stderr.is_empty());

    let tree = run_kvist(&["--format", "markdown", "tree", project_path]);
    assert!(tree.status.success());
    assert!(tree.stderr.is_empty());
    let text = String::from_utf8_lossy(&tree.stdout);
    assert!(text.contains("| network |"), "{text}");
    assert!(text.contains("missing"), "{text}");
    let json = run_kvist(&["tree", project_path]);
    let value: serde_json::Value = serde_json::from_slice(&json.stdout).expect("JSON");
    assert!(value["components"]
        .as_array()
        .unwrap()
        .iter()
        .any(|component| component["path"] == "network"));

    assert!(Path::new(&requirements).is_file());
}
