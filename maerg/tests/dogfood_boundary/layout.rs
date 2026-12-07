use std::fs;

use crate::support::repository_root;

const COMPONENT_ARTIFACTS: [&str; 5] = [
    "REQUIREMENTS.md",
    "CONTRACT.md",
    "DESIGN.md",
    "TODOS.yaml",
    "IMPL.md",
];

#[test]
#[ignore = "requires the full checkout in the mandatory outer Linux host lane"]
fn workspace_is_owned_by_the_repository_root() {
    let root = repository_root();
    // kvist.toml is machine-local (gitignored); the tracked template is the
    // durable configuration artifact owned by the repository root.
    let required = [
        "Cargo.toml",
        "Cargo.lock",
        "VISION.md",
        "ARCHITECTURE.md",
        "ROOT_CONTRACT.md",
        "kvist.toml.example",
    ];
    let missing = required
        .iter()
        .filter(|path| !root.join(path).exists())
        .copied()
        .collect::<Vec<_>>();

    assert!(
        missing.is_empty(),
        "repository root must own the workspace manifest, lockfile, and root intent; missing: {missing:?}"
    );
    let manifest: toml::Value =
        toml::from_str(&fs::read_to_string(root.join("Cargo.toml")).expect("read root manifest"))
            .expect("parse root Cargo.toml");
    let members = manifest
        .get("workspace")
        .and_then(|workspace| workspace.get("members"))
        .and_then(toml::Value::as_array)
        .expect("root Cargo.toml workspace.members")
        .iter()
        .map(|member| member.as_str().expect("workspace member must be a string"))
        .collect::<Vec<_>>();
    assert!(
        members.contains(&"maerg")
            && members.contains(&"sav")
            && members.contains(&"galla")
            && members.contains(&"skott"),
        "root Cargo.toml must declare maerg, sav, galla, and skott components; members: {members:?}"
    );
}

#[test]
#[ignore = "requires the full checkout in the mandatory outer Linux host lane"]
fn top_level_components_are_complete() {
    let root = repository_root();
    for component in ["maerg", "sav", "galla", "skott"] {
        let dir = root.join(component);
        let missing = COMPONENT_ARTIFACTS
            .iter()
            .chain(["Cargo.toml", "src", "tests"].iter())
            .filter(|path| !dir.join(path).exists())
            .copied()
            .collect::<Vec<_>>();
        assert!(
            missing.is_empty(),
            "{} must be a complete buildable component; missing: {missing:?}",
            dir.display()
        );
    }
}

#[test]
#[ignore = "requires the full checkout in the mandatory outer Linux host lane"]
fn retired_nested_paths_have_no_aliases() {
    let root = repository_root();
    for retired_nested in [
        "maerg/sav",
        "maerg/galla",
        "maerg/src/sav",
        "maerg/src/galla",
        "maerg/Cargo.lock",
    ] {
        assert!(
            !root.join(retired_nested).exists(),
            "retired nested path `{retired_nested}` must not remain as an alias"
        );
    }
    // The machine-local kvist.toml is not present in a bare VCS checkout, so
    // the component root shape is asserted against the tracked template.
    let config: toml::Value = toml::from_str(
        &fs::read_to_string(root.join("kvist.toml.example")).expect("read kvist.toml.example"),
    )
    .expect("parse kvist.toml.example");
    assert_eq!(
        config.get("component_root").and_then(toml::Value::as_str),
        Some("."),
        "the structurally parsed component root must be the workspace root (.)"
    );
}
