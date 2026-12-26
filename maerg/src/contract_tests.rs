//! Project-owned location and manifest registration for public-contract tests.

use std::{
    fs, io,
    path::{Component, Path, PathBuf},
};

use crate::{KvistError, Result};

const DIRECTORY: &str = "tests";
const TARGET: &str = "kvist-contract";
pub(crate) const ENTRY: &str = "contract.rs";

pub(crate) fn relative(component: &Path) -> Result<Option<PathBuf>> {
    let mut root = PathBuf::from(DIRECTORY);
    for part in component.components() {
        match part {
            Component::CurDir => {}
            Component::Normal(name) => root.push(name),
            _ => return Err(invalid(component, "invalid component path")),
        }
    }
    if root == Path::new(DIRECTORY) || root.starts_with("tests/tests") {
        return Ok(None);
    }
    Ok(Some(root))
}

pub(crate) fn root(project: &Path, component: &Path) -> Result<Option<PathBuf>> {
    let suite = relative_to_project(project, component)?.map(|path| project.join(path));
    if let Some(path) = &suite
        && metadata(path)?.is_some()
    {
        crate::authoring::apply::verify_no_follow_ancestors(project, Some(path.clone()))?;
    }
    Ok(suite)
}

pub(crate) fn relative_to_project(project: &Path, component: &Path) -> Result<Option<PathBuf>> {
    let component = component
        .strip_prefix(project)
        .map_err(|_| invalid(component, "component is outside its project"))?;
    relative(component)
}

pub(crate) fn immediate_file(directory: &Path, path: &Path) -> bool {
    path.strip_prefix(directory)
        .is_ok_and(|relative| only_name(relative).is_some())
}

pub(crate) fn only_name(path: &Path) -> Option<&std::ffi::OsStr> {
    let mut parts = path.components();
    match (parts.next(), parts.next()) {
        (Some(Component::Normal(name)), None) => Some(name),
        _ => None,
    }
}

pub(crate) fn metadata(path: &Path) -> Result<Option<fs::Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => Ok(Some(metadata)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(KvistError::Io {
            operation: "inspect public-contract path",
            path: path.to_owned(),
            source,
        }),
    }
}

pub(crate) fn registered(
    project: &Path,
    component: &Path,
    manifest: &toml::Value,
) -> Result<Option<PathBuf>> {
    let mut targets = manifest
        .get("test")
        .and_then(toml::Value::as_array)
        .into_iter()
        .flatten()
        .filter(|target| target.get("name").and_then(toml::Value::as_str) == Some(TARGET));
    let Some(target) = targets.next() else {
        return Ok(None);
    };
    if targets.next().is_some() {
        return Err(invalid(
            component,
            format!("multiple Cargo test targets named `{TARGET}`"),
        ));
    }
    let root = root(project, component)?.ok_or_else(|| {
        invalid(component, "external suites require a component below the project root and outside its reserved tests/ directory")
    })?;
    let project_manifest = project.join("Cargo.toml");
    if crate::discovery::is_component_dir(project)?
        || (metadata(&project_manifest)?.is_some()
            && read_manifest(&project_manifest)?.get("package").is_some())
    {
        return Err(invalid(
            component,
            "the project root must not own component-local Cargo or component tests when external suites reserve tests/",
        ));
    }
    if crate::discovery::is_component_dir(&project.join(DIRECTORY))? {
        return Err(invalid(
            component,
            "the project's tests/ directory is reserved for external suites, not a component",
        ));
    }
    let depth = component
        .strip_prefix(project)
        .map_err(|_| invalid(component, "component is outside its project"))?
        .components()
        .filter(|part| matches!(part, Component::Normal(_)))
        .count();
    let expected = PathBuf::from("../".repeat(depth))
        .join(
            root.strip_prefix(project)
                .map_err(|_| invalid(&root, "suite escaped project"))?,
        )
        .join(ENTRY);
    if target
        .get("path")
        .and_then(toml::Value::as_str)
        .map(Path::new)
        != Some(expected.as_path())
        || target.get("required-features").is_some()
        || target.get("harness").and_then(toml::Value::as_bool) == Some(false)
        || target.get("test").and_then(toml::Value::as_bool) == Some(false)
    {
        return Err(invalid(
            component,
            format!(
                "register `{TARGET}` as an unconditional libtest target at `{}`",
                expected.display()
            ),
        ));
    }
    let entry = root.join(ENTRY);
    if !metadata(&entry)?
        .is_some_and(|meta| meta.is_file() && !crate::filesystem::is_link_like(&meta))
    {
        return Err(invalid(&entry, "entry must be a regular non-link file"));
    }
    Ok(Some(root))
}

pub(crate) fn required(project: &Path, component: &Path) -> Result<PathBuf> {
    let manifest = read_manifest(&component.join("Cargo.toml"))?;
    require_registration(project, component, &manifest)
}

fn require_registration(
    project: &Path,
    component: &Path,
    manifest: &toml::Value,
) -> Result<PathBuf> {
    registered(project, component, manifest)?
        .ok_or_else(|| invalid(component, format!("missing Cargo test target `{TARGET}`")))
}

#[derive(serde::Serialize)]
pub(crate) struct TargetAttribution {
    package: String,
    manifest: String,
    target: &'static str,
    entry: String,
}

pub(crate) fn attributed_target(
    project: &Path,
    component: &Path,
) -> Result<(PathBuf, TargetAttribution)> {
    let manifest = component.join("Cargo.toml");
    let relative = |path: &Path| {
        path.strip_prefix(project)
            .ok()
            .map(|relative| relative.components().collect::<PathBuf>())
            .and_then(|relative| relative.into_os_string().into_string().ok())
            .ok_or_else(|| invalid(path, "attribution path must be project-relative UTF-8"))
    };
    let contents = read_manifest(&manifest)?;
    let suite = require_registration(project, component, &contents)?;
    let package = contents
        .get("package")
        .and_then(|package| package.get("name"))
        .and_then(toml::Value::as_str)
        .filter(|name| !name.is_empty())
        .ok_or_else(|| {
            invalid(
                &manifest,
                "the registered test target has no Cargo package name",
            )
        })?;
    let entry = relative(&suite.join(ENTRY))?;
    let manifest = relative(&manifest)?;
    Ok((
        suite,
        TargetAttribution {
            package: package.into(),
            manifest,
            target: TARGET,
            entry,
        },
    ))
}

pub(crate) fn harness_brief(project: &Path, component: &Path) -> Result<String> {
    let manifest = read_manifest(&component.join("Cargo.toml"))?;
    let workspace_path = project.join("Cargo.toml");
    let workspace = (project != component && metadata(&workspace_path)?.is_some())
        .then(|| read_manifest(&workspace_path))
        .transpose()?;
    let lock = read_manifest(&project.join("Cargo.lock"))?;
    let package = manifest.get("package");
    let package_name = package
        .and_then(|table| table.get("name"))
        .and_then(toml::Value::as_str);
    let mut binaries = std::collections::BTreeSet::new();
    for binary in manifest
        .get("bin")
        .and_then(toml::Value::as_array)
        .into_iter()
        .flatten()
    {
        binaries.extend(binary.get("name").and_then(toml::Value::as_str));
    }
    if package
        .and_then(|table| table.get("autobins"))
        .and_then(toml::Value::as_bool)
        != Some(false)
        && metadata(&component.join("src/main.rs"))?.is_some_and(|meta| meta.is_file())
    {
        binaries.extend(package_name);
    }
    let implicit_library = (manifest.get("lib").is_some()
        || metadata(&component.join("src/lib.rs"))?.is_some_and(|meta| meta.is_file()))
    .then_some(package_name)
    .flatten();
    let library = manifest
        .get("lib")
        .and_then(|lib| lib.get("name"))
        .and_then(toml::Value::as_str)
        .or(implicit_library)
        .map(|name| name.replace('-', "_"));
    let inherited = workspace
        .as_ref()
        .unwrap_or(&manifest)
        .get("workspace")
        .and_then(|table| table.get("dependencies"));
    let dependencies = |key| {
        let mut entries = std::collections::BTreeMap::new();
        for (alias, spec) in manifest
            .get(key)
            .and_then(toml::Value::as_table)
            .into_iter()
            .flatten()
        {
            let spec = if spec.get("workspace").and_then(toml::Value::as_bool) == Some(true) {
                inherited.and_then(|deps| deps.get(alias)).unwrap_or(spec)
            } else {
                spec
            };
            let name = spec
                .get("package")
                .and_then(toml::Value::as_str)
                .unwrap_or(alias);
            let versions: std::collections::BTreeSet<_> = lock
                .get("package")
                .and_then(toml::Value::as_array)
                .into_iter()
                .flatten()
                .filter(|pkg| pkg.get("name").and_then(toml::Value::as_str) == Some(name))
                .filter_map(|pkg| pkg.get("version").and_then(toml::Value::as_str))
                .collect();
            entries.insert(alias, versions);
        }
        entries
    };
    // Host layout facts, derived from the registration rule itself:
    // the suite is `tests/<component>/contract.rs` relative to the
    // project root, registered from the component manifest as
    // `../`-repeated-per-depth + that path. The agent's `tests/`
    // view is a flat projection of this suite; stating the host
    // layout here is what stops agents rewriting the manifest to
    // match the projection.
    let host_suite = relative_to_project(project, component)
        .ok()
        .flatten()
        .and_then(|path| path.into_os_string().into_string().ok());
    let host_entry = host_suite
        .as_deref()
        .map(|suite| format!("{suite}/{ENTRY}"));
    let depth = component
        .strip_prefix(project)
        .map(|relative| {
            relative
                .components()
                .filter(|part| matches!(part, Component::Normal(_)))
                .count()
        })
        .unwrap_or(0);
    let manifest_target = host_entry.as_deref().map(|entry| {
        let mut path = PathBuf::from("../".repeat(depth));
        path.push(entry);
        path.into_os_string().into_string().unwrap_or_default()
    });
    let brief = serde_json::json!({
        "target": TARGET,
        "broker_entry": ENTRY,
        "library": library,
        "binaries": binaries,
        "dependencies": dependencies("dependencies"),
        "dev_dependencies": dependencies("dev-dependencies"),
        "host_suite": host_suite,
        "host_entry": host_entry,
        "manifest_target": manifest_target,
        "note": "Versions are candidates from Cargo.lock, not feature availability or proof of a public API. Use only APIs established by the published contract and reached prerequisites. The host suite lives at host_entry and is registered in the component Cargo.toml as manifest_target; your `tests/` view is a flat projection of it. Never edit Cargo.toml to match the projection.",
    }).to_string();
    if brief.len() > 8192 {
        return Err(invalid(
            component,
            "public-contract harness description exceeds 8 KiB",
        ));
    }
    Ok(brief)
}

fn read_manifest(path: &Path) -> Result<toml::Value> {
    let contents =
        crate::file_io::read_text_bounded(path, 1 << 20).map_err(|source| KvistError::Io {
            operation: "read Cargo metadata for public-contract tests",
            path: path.to_owned(),
            source,
        })?;
    toml::from_str(&contents).map_err(|error| {
        invalid(
            path,
            format!(
                "invalid Cargo metadata near byte {}",
                error.span().map_or(0, |span| span.start)
            ),
        )
    })
}

fn invalid(path: &Path, reason: impl std::fmt::Display) -> KvistError {
    KvistError::AgentEvidenceFailed {
        reason: format!("public-contract tests for `{}`: {reason}", path.display()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn harness_gives_binary_and_dependency_metadata_without_origins() {
        let project = tempfile::tempdir().unwrap();
        let component = project.path().join("demo");
        fs::create_dir_all(component.join("src")).unwrap();
        fs::write(component.join("src/lib.rs"), "private implementation").unwrap();
        fs::write(
            component.join("Cargo.toml"),
            r#"
[package]
name = "demo-app"
[[bin]]
name = "demo-cli"
path = "src/private_entry.rs"
[dev-dependencies]
renamed.workspace = true
"#,
        )
        .unwrap();
        fs::write(
            project.path().join("Cargo.toml"),
            r#"
[workspace.dependencies]
renamed = { package = "common", git = "https://example.test/private.git" }
"#,
        )
        .unwrap();
        fs::write(
            project.path().join("Cargo.lock"),
            r#"
[[package]]
name = "common"
version = "1.2.3"
source = "git+https://example.test/private.git"
"#,
        )
        .unwrap();
        let brief = harness_brief(project.path(), &component).unwrap();
        let json: serde_json::Value = serde_json::from_str(&brief).unwrap();
        assert_eq!(json["library"], "demo_app");
        assert_eq!(json["binaries"], serde_json::json!(["demo-cli"]));
        assert_eq!(
            json["dev_dependencies"]["renamed"],
            serde_json::json!(["1.2.3"])
        );
        // Host layout is stated so the flat `tests/` projection is
        // never mistaken for the registered suite location.
        assert_eq!(json["host_suite"], "tests/demo");
        assert_eq!(json["host_entry"], "tests/demo/contract.rs");
        assert_eq!(json["manifest_target"], "../tests/demo/contract.rs");
        assert!(!brief.contains("private") && !brief.contains("example.test"));
    }

    #[test]
    fn nested_contract_registration_preserves_full_path_and_refuses_root_package_overlap() {
        let project = tempfile::tempdir().unwrap();
        let root = project.path();
        let component = root.join("parent/child");
        let suite = root.join("tests/parent/child");
        fs::create_dir_all(&suite).unwrap();
        fs::write(suite.join(ENTRY), "").unwrap();
        let manifest = toml::from_str(
            "[[test]]\nname='kvist-contract'\npath='../../tests/parent/child/contract.rs'",
        )
        .unwrap();
        assert_eq!(
            registered(root, &component, &manifest).unwrap(),
            Some(suite)
        );
        assert!(registered(root, &root.join("other/child"), &manifest).is_err());
        assert!(registered(root, root, &manifest).is_err());
        fs::write(root.join("Cargo.toml"), "[package]\nname='root'").unwrap();
        assert!(
            registered(root, &component, &manifest)
                .unwrap_err()
                .to_string()
                .contains("reserve tests/")
        );
    }

    #[test]
    fn ambiguous_target_cannot_produce_attribution() {
        let project = tempfile::tempdir().unwrap();
        let root = project.path();
        let component = root.join("demo");
        fs::create_dir_all(&component).unwrap();
        fs::create_dir_all(root.join("tests/demo")).unwrap();
        fs::write(root.join("tests/demo/contract.rs"), "").unwrap();
        let target = "\n[[test]]\nname='kvist-contract'\npath='../tests/demo/contract.rs'\n";
        fs::write(
            component.join("Cargo.toml"),
            format!("[package]\nname='demo'\n{target}{target}"),
        )
        .unwrap();
        let Err(error) = attributed_target(root, &component) else {
            panic!("duplicate target must not produce attribution");
        };
        assert!(error.to_string().contains("multiple Cargo test targets"));
    }
}
