//! Project-owned location and manifest registration for public-contract tests.

use std::{
    fs, io,
    path::{Component, Path, PathBuf},
};

use crate::{KvistError, Result};

const DIRECTORY: &str = "tests";
const TARGET: &str = "kvist-contract";
const ENTRY: &str = "contract.rs";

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

pub(crate) fn registered_files(suite: &Path) -> Result<Vec<PathBuf>> {
    let io = |source| KvistError::Io {
        operation: "list public-contract suite files",
        path: suite.to_owned(),
        source,
    };
    let mut files = Vec::new();
    for (index, entry) in fs::read_dir(suite).map_err(io)?.enumerate() {
        if index >= 4096 {
            return Err(invalid(
                suite,
                "suite directory exceeds the 4096-entry scan bound",
            ));
        }
        let entry = entry.map_err(io)?;
        let kind = entry.file_type().map_err(io)?;
        if kind.is_file() {
            files.push(entry.path());
        } else if !kind.is_dir() {
            return Err(invalid(
                &entry.path(),
                "suite entries must be regular files or descendant directories",
            ));
        }
    }
    Ok(files)
}

pub(crate) fn registered(
    project: &Path,
    component: &Path,
    manifest: &toml::Value,
) -> Result<Option<PathBuf>> {
    let target = manifest
        .get("test")
        .and_then(toml::Value::as_array)
        .into_iter()
        .flatten()
        .find(|target| target.get("name").and_then(toml::Value::as_str) == Some(TARGET));
    let Some(target) = target else {
        return Ok(None);
    };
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
    registered(project, component, &manifest)?
        .ok_or_else(|| invalid(component, format!("missing Cargo test target `{TARGET}`")))
}

fn read_manifest(path: &Path) -> Result<toml::Value> {
    use std::io::Read;
    if !metadata(path)?
        .is_some_and(|meta| meta.is_file() && !crate::filesystem::is_link_like(&meta))
    {
        return Err(invalid(
            path,
            "Cargo manifest must be a regular non-link file",
        ));
    }
    let result = (|| -> io::Result<String> {
        let mut contents = String::new();
        let file = fs::File::open(path)?;
        file.take((1 << 20) + 1).read_to_string(&mut contents)?;
        Ok(contents)
    })();
    let contents = result.map_err(|source| KvistError::Io {
        operation: "read Cargo manifest for public-contract tests",
        path: path.to_owned(),
        source,
    })?;
    if contents.len() > 1 << 20 {
        return Err(invalid(path, "Cargo manifest exceeds 1 MiB"));
    }
    toml::from_str(&contents)
        .map_err(|error| invalid(path, format!("invalid Cargo manifest: {error}")))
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
}
