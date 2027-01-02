//! Read-only, deterministic discovery of Kvist component layouts.
//!
//! Content validation is deliberately outside this module: component intent
//! documents, `TODOS.yaml`, and `IMPL.md` are validated by their owning phases.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use crate::{KvistError, Result, artifacts::IMPLEMENTATION_RECORD_FILENAME};
use crate::{
    config::{DiscoveryLimits, TASK_SHELF_DIRECTORY, load_component_root},
    filesystem::is_link_like,
};

/// Maximum number of directory levels below the component root to traverse.
pub const MAX_COMPONENT_DEPTH: usize = 128;

/// Directory names that are outside the component hierarchy.
pub const IGNORED_DIRECTORY_NAMES: [&str; 6] = [
    ".git",
    ".hg",
    ".jj",
    "node_modules",
    "target",
    ".kvist-recovery",
];

/// The required adjacent artifacts for every component.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ComponentArtifact {
    /// The component's testable requirements.
    Requirements,
    /// The component's consumer-visible contract.
    Contract,
    /// The component's internal design.
    Design,
    /// The component's ordered implementation task queue.
    TaskQueue,
    /// The component's reverse-engineered implementation record.
    ImplementationRecord,
}

impl ComponentArtifact {
    /// Returns this artifact's required filename.
    pub const fn filename(self) -> &'static str {
        match self {
            Self::Requirements => "REQUIREMENTS.md",
            Self::Contract => "CONTRACT.md",
            Self::Design => "DESIGN.md",
            Self::TaskQueue => "TODOS.yaml",
            Self::ImplementationRecord => IMPLEMENTATION_RECORD_FILENAME,
        }
    }
}

pub(crate) const REQUIRED_ARTIFACTS: [ComponentArtifact; 5] = [
    ComponentArtifact::Requirements,
    ComponentArtifact::Contract,
    ComponentArtifact::Design,
    ComponentArtifact::TaskQueue,
    ComponentArtifact::ImplementationRecord,
];

/// The observed layout state of one adjacent component artifact.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArtifactStatus {
    /// A regular file exists at the expected path.
    Present,
    /// No filesystem entry exists at the expected path.
    Missing,
    /// An entry exists but cannot be used as an artifact.
    Invalid(InvalidArtifactKind),
}

/// Why an artifact path is invalid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InvalidArtifactKind {
    /// The expected file path is a directory.
    Directory,
    /// The expected file path is a symbolic link.
    SymbolicLink,
    /// The expected file path is another unsupported filesystem object.
    Other,
}

/// Aggregated layout state of a component.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ComponentStatus {
    /// All five required adjacent artifacts are regular files.
    Complete,
    /// One or more required artifacts are absent.
    Incomplete {
        /// Artifacts that are absent from the component directory.
        missing: Vec<ComponentArtifact>,
    },
    /// One or more artifact paths are not regular files.
    Invalid {
        /// Artifacts that have invalid filesystem entries.
        invalid: Vec<ComponentArtifact>,
    },
}

/// A component directory and the observed state of its adjacent artifacts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Component {
    /// Path relative to the discovered component root; `.` identifies the root.
    pub relative_path: PathBuf,
    artifact_statuses: [ArtifactStatus; 5],
}

impl Component {
    /// Returns the observed state for one required artifact.
    pub fn artifact_status(&self, artifact: ComponentArtifact) -> ArtifactStatus {
        self.artifact_statuses[artifact_index(artifact)]
    }

    /// Returns the component's aggregate layout status.
    pub fn status(&self) -> ComponentStatus {
        let invalid = REQUIRED_ARTIFACTS
            .iter()
            .copied()
            .filter(|artifact| {
                matches!(self.artifact_status(*artifact), ArtifactStatus::Invalid(_))
            })
            .collect::<Vec<_>>();
        if !invalid.is_empty() {
            return ComponentStatus::Invalid { invalid };
        }

        let missing = REQUIRED_ARTIFACTS
            .iter()
            .copied()
            .filter(|artifact| self.artifact_status(*artifact) == ArtifactStatus::Missing)
            .collect::<Vec<_>>();
        if !missing.is_empty() {
            return ComponentStatus::Incomplete { missing };
        }

        ComponentStatus::Complete
    }

    fn is_candidate(&self) -> bool {
        self.artifact_statuses
            .iter()
            .any(|status| *status != ArtifactStatus::Missing)
    }
}

/// Deterministically discovered components below a component root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Discovery {
    /// Components in lexical order by their path relative to the root.
    pub components: Vec<Component>,
}

/// Discovers components rooted at `component_root`.
///
/// Discovery refuses link-like roots and non-artifact descendants rather than
/// following them. It recursively examines only normal directories beneath
/// `component_root`, skips `IGNORED_DIRECTORY_NAMES`, and rejects layouts
/// beyond its limits rather than truncating them silently. The root is always
/// represented; descendants are represented only when at least one required
/// adjacent artifact exists.
pub fn discover(component_root: &Path) -> Result<Discovery> {
    discover_with_limits(component_root, DiscoveryLimits::default())
}

/// Discovers components using explicit resource limits.
///
/// This is used by project commands after loading `kvist.toml`; the public
/// [`discover`] API retains its deterministic default limits for direct users.
pub fn discover_with_limits(component_root: &Path, limits: DiscoveryLimits) -> Result<Discovery> {
    let component_root = crate::filesystem::normalize_relative_path(component_root);
    tracing::debug!(component_root = %component_root.display(), "starting component discovery");
    validate_component_root(&component_root)?;

    let ignore_rules = load_ignore_rules(&component_root);
    let mut context = ScanContext {
        limits,
        scanned_directories: 0,
        components: Vec::new(),
        ignore_rules,
    };
    // Only the `component_root` field drives workspace-namespace
    // classification. Reading it directly avoids coupling that decision to
    // the validity of unrelated configuration sections (agent, test_policy,
    // sandbox): a project whose `component_root = "."` is valid must be
    // classified as a workspace root even when another section is malformed.
    // Full configuration validation remains the caller's responsibility.
    let is_workspace_root = load_component_root(&component_root)
        .is_ok_and(|component_root| component_root == Some(PathBuf::from(".")));
    scan_directory(
        &component_root,
        Path::new(""),
        ScanPosition {
            depth: 0,
            is_workspace_root,
        },
        &mut context,
    )?;
    if context.components.is_empty() {
        let root_component = inspect_component(&component_root, Path::new(""))?;
        context.components.push(root_component);
    }
    context
        .components
        .sort_by(|left, right| left.relative_path.cmp(&right.relative_path));

    tracing::info!(
        component_root = %component_root.display(),
        components_found = context.components.len(),
        directories_scanned = context.scanned_directories,
        "completed component discovery"
    );

    Ok(Discovery {
        components: context.components,
    })
}

fn validate_component_root(component_root: &Path) -> Result<()> {
    let metadata = match fs::symlink_metadata(component_root) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(KvistError::ComponentRootNotFound {
                path: component_root.to_path_buf(),
            });
        }
        Err(source) => {
            return Err(KvistError::Io {
                operation: "inspect component root",
                path: component_root.to_path_buf(),
                source,
            });
        }
    };
    let file_type = metadata.file_type();

    if is_link_like(&metadata) {
        return Err(KvistError::ComponentRootIsSymlink {
            path: component_root.to_path_buf(),
        });
    }
    if !file_type.is_dir() {
        return Err(KvistError::ComponentRootNotDirectory {
            path: component_root.to_path_buf(),
        });
    }

    Ok(())
}

#[derive(Debug, Clone)]
pub(crate) struct GitIgnoreRule {
    pattern: String,
    anchored: bool,
    dir_only: bool,
    negated: bool,
}

impl GitIgnoreRule {
    pub(crate) fn parse(line: &str) -> Option<Self> {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            return None;
        }
        let (negated, line) = if let Some(rest) = trimmed.strip_prefix('!') {
            (true, rest)
        } else {
            (false, trimmed)
        };
        let (dir_only, line) = if let Some(rest) = line.strip_suffix('/') {
            (true, rest)
        } else {
            (false, line)
        };
        let (anchored, pattern) = if let Some(rest) = line.strip_prefix('/') {
            (true, rest)
        } else {
            (false, line)
        };
        Some(Self {
            pattern: pattern.to_owned(),
            anchored,
            dir_only,
            negated,
        })
    }

    fn matches(&self, rel_path: &Path, is_dir: bool) -> bool {
        if self.dir_only && !is_dir {
            return false;
        }
        let rel_str = rel_path.to_string_lossy();
        let file_name = rel_path
            .file_name()
            .map(|n| n.to_string_lossy())
            .unwrap_or_default();
        if self.anchored {
            glob_match(&self.pattern, &rel_str)
        } else {
            glob_match(&self.pattern, &file_name) || glob_match(&self.pattern, &rel_str)
        }
    }
}

fn glob_match(pattern: &str, text: &str) -> bool {
    let p_bytes = pattern.as_bytes();
    let t_bytes = text.as_bytes();
    let mut p_idx = 0;
    let mut t_idx = 0;
    let mut star_idx = None;
    let mut match_idx = 0;

    while t_idx < t_bytes.len() {
        if p_idx < p_bytes.len() && (p_bytes[p_idx] == b'?' || p_bytes[p_idx] == t_bytes[t_idx]) {
            p_idx += 1;
            t_idx += 1;
        } else if p_idx < p_bytes.len() && p_bytes[p_idx] == b'*' {
            star_idx = Some(p_idx);
            p_idx += 1;
            match_idx = t_idx;
        } else if let Some(star) = star_idx {
            p_idx = star + 1;
            match_idx += 1;
            t_idx = match_idx;
        } else {
            return false;
        }
    }

    while p_idx < p_bytes.len() && p_bytes[p_idx] == b'*' {
        p_idx += 1;
    }

    p_idx == p_bytes.len()
}

fn is_editor_lock_or_temp_file(name: &str) -> bool {
    name.starts_with(".#")
        || (name.starts_with('#') && name.ends_with('#'))
        || name.ends_with('~')
        || (name.starts_with('.') && (name.ends_with(".swp") || name.ends_with(".swo")))
}

fn load_ignore_rules(root: &Path) -> Vec<GitIgnoreRule> {
    let mut rules = Vec::new();
    let gitignore_path = root.join(".gitignore");
    if let Ok(content) = fs::read_to_string(&gitignore_path) {
        for line in content.lines() {
            if let Some(rule) = GitIgnoreRule::parse(line) {
                rules.push(rule);
            }
        }
    } else {
        let mut current = root.to_path_buf();
        for _ in 0..3 {
            if let Some(parent) = current.parent() {
                let parent_gi = parent.join(".gitignore");
                if let Ok(content) = fs::read_to_string(&parent_gi) {
                    for line in content.lines() {
                        if let Some(rule) = GitIgnoreRule::parse(line) {
                            rules.push(rule);
                        }
                    }
                    break;
                }
                current = parent.to_path_buf();
            } else {
                break;
            }
        }
    }
    rules
}

struct ScanContext {
    limits: DiscoveryLimits,
    scanned_directories: usize,
    components: Vec<Component>,
    ignore_rules: Vec<GitIgnoreRule>,
}

impl ScanContext {
    fn is_ignored(&self, rel_path: &Path, is_dir: bool) -> bool {
        ignored_by_rules(&self.ignore_rules, rel_path, is_dir)
    }
}

pub(crate) fn ignored_by_rules(rules: &[GitIgnoreRule], rel_path: &Path, is_dir: bool) -> bool {
    let mut ignored = false;
    for rule in rules {
        if rule.matches(rel_path, is_dir) {
            ignored = !rule.negated;
        }
    }
    ignored
}

struct ScanPosition {
    depth: usize,
    is_workspace_root: bool,
}

fn scan_directory(
    directory: &Path,
    relative_path: &Path,
    position: ScanPosition,
    context: &mut ScanContext,
) -> Result<()> {
    context.scanned_directories += 1;
    if context.scanned_directories > context.limits.max_directories {
        return Err(KvistError::ComponentDiscoveryDirectoryLimitExceeded {
            path: directory.to_path_buf(),
            max_directories: context.limits.max_directories,
        });
    }

    let component = inspect_component(directory, relative_path)?;
    let is_root = position.depth == 0;
    let is_component = if is_root && !position.is_workspace_root {
        true
    } else {
        component.is_candidate()
    };
    if is_component {
        if context.components.len() == context.limits.max_components {
            return Err(KvistError::ComponentDiscoveryComponentLimitExceeded {
                path: directory.to_path_buf(),
                max_components: context.limits.max_components,
            });
        }
        tracing::debug!(
            component = %relative_path.display(),
            status = ?component.status(),
            "found component"
        );
        context.components.push(component);
    }

    let mut children = Vec::new();
    let read_entries = fs::read_dir(directory).map_err(|source| KvistError::Io {
        operation: "read component directory",
        path: directory.to_path_buf(),
        source,
    })?;
    let mut entries = Vec::new();
    for entry in read_entries {
        let entry = entry.map_err(|source| KvistError::Io {
            operation: "read component directory entry",
            path: directory.to_path_buf(),
            source,
        })?;
        if entries.len() == context.limits.max_entries_per_directory {
            return Err(KvistError::ComponentDiscoveryEntriesPerDirectoryExceeded {
                path: directory.to_path_buf(),
                max_entries: context.limits.max_entries_per_directory,
            });
        }
        entries.push(entry);
    }
    entries.sort_by_key(|entry| entry.file_name());

    for entry in entries {
        let name = entry.file_name();
        if is_artifact_name(&name) {
            continue;
        }
        let name_str = name.to_string_lossy();
        if is_editor_lock_or_temp_file(&name_str) {
            continue;
        }
        let child_relative_path = relative_path.join(&name);
        let entry_path = entry.path();
        let metadata = fs::symlink_metadata(&entry_path).map_err(|source| KvistError::Io {
            operation: "inspect component directory entry",
            path: entry_path.clone(),
            source,
        })?;
        let file_type = metadata.file_type();
        let is_dir = file_type.is_dir();

        if child_relative_path == Path::new(TASK_SHELF_DIRECTORY)
            || is_ignored_directory(&name)
            || context.is_ignored(&child_relative_path, is_dir)
        {
            continue;
        }

        if is_link_like(&metadata) {
            return Err(KvistError::ComponentDiscoveryLinkLikePath { path: entry_path });
        }
        if !is_dir {
            continue;
        }

        if child_relative_path.as_os_str().as_encoded_bytes().len()
            > context.limits.max_relative_path_bytes
        {
            return Err(KvistError::ComponentDiscoveryRelativePathTooLong {
                path: child_relative_path,
                max_bytes: context.limits.max_relative_path_bytes,
            });
        }
        children.push((entry_path, child_relative_path));
    }
    children.sort_by(|left, right| left.1.cmp(&right.1));

    if position.depth == context.limits.max_depth && !children.is_empty() {
        return Err(KvistError::ComponentDiscoveryDepthExceeded {
            path: directory.to_path_buf(),
            max_depth: context.limits.max_depth,
        });
    }

    for (child_directory, child_relative_path) in children {
        scan_directory(
            &child_directory,
            &child_relative_path,
            ScanPosition {
                depth: position.depth + 1,
                is_workspace_root: position.is_workspace_root,
            },
            context,
        )?;
    }

    Ok(())
}

fn inspect_component(directory: &Path, relative_path: &Path) -> Result<Component> {
    let artifact_statuses = [
        inspect_artifact(directory, ComponentArtifact::Requirements)?,
        inspect_artifact(directory, ComponentArtifact::Contract)?,
        inspect_artifact(directory, ComponentArtifact::Design)?,
        inspect_artifact(directory, ComponentArtifact::TaskQueue)?,
        inspect_artifact(directory, ComponentArtifact::ImplementationRecord)?,
    ];

    Ok(Component {
        relative_path: if relative_path.as_os_str().is_empty() {
            PathBuf::from(".")
        } else {
            relative_path.to_path_buf()
        },
        artifact_statuses,
    })
}

fn inspect_artifact(directory: &Path, artifact: ComponentArtifact) -> Result<ArtifactStatus> {
    let path = directory.join(artifact.filename());
    match fs::symlink_metadata(&path) {
        Ok(metadata) if is_link_like(&metadata) => {
            Ok(ArtifactStatus::Invalid(InvalidArtifactKind::SymbolicLink))
        }
        Ok(metadata) if metadata.file_type().is_file() => Ok(ArtifactStatus::Present),
        Ok(metadata) if metadata.file_type().is_dir() => {
            Ok(ArtifactStatus::Invalid(InvalidArtifactKind::Directory))
        }
        Ok(_) => Ok(ArtifactStatus::Invalid(InvalidArtifactKind::Other)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(ArtifactStatus::Missing),
        Err(source) => Err(KvistError::Io {
            operation: "inspect component artifact",
            path,
            source,
        }),
    }
}

pub(crate) fn is_ignored_directory(name: &std::ffi::OsStr) -> bool {
    name.to_str()
        .is_some_and(|name| name.starts_with(".kvist-recovery-"))
        || IGNORED_DIRECTORY_NAMES
            .iter()
            .any(|ignored_name| name == std::ffi::OsStr::new(ignored_name))
}

fn is_artifact_name(name: &std::ffi::OsStr) -> bool {
    REQUIRED_ARTIFACTS
        .iter()
        .any(|artifact| name == std::ffi::OsStr::new(artifact.filename()))
}

const fn artifact_index(artifact: ComponentArtifact) -> usize {
    match artifact {
        ComponentArtifact::Requirements => 0,
        ComponentArtifact::Contract => 1,
        ComponentArtifact::Design => 2,
        ComponentArtifact::TaskQueue => 3,
        ComponentArtifact::ImplementationRecord => 4,
    }
}

/// Finds the nearest ancestor directory of a component that is itself a Kvist component.
pub fn find_parent_component(
    component_root: &Path,
    relative_path: &Path,
) -> Result<Option<(PathBuf, PathBuf)>> {
    if relative_path.as_os_str().is_empty() || relative_path == Path::new(".") {
        return Ok(None);
    }
    let mut current = relative_path.to_path_buf();
    while let Some(parent) = current.parent() {
        if parent.as_os_str().is_empty() {
            break;
        }
        let parent_dir = component_root.join(parent);
        // Is it a component?
        if is_component_dir(&parent_dir)? {
            return Ok(Some((parent_dir, parent.to_path_buf())));
        }
        current = parent.to_path_buf();
    }
    if is_component_dir(component_root)? {
        Ok(Some((component_root.to_path_buf(), PathBuf::from("."))))
    } else {
        Ok(None)
    }
}

/// Finds the first ancestor directory of a component that is itself a Kvist component.
pub fn find_parent_component_dir(
    component_root: &Path,
    relative_path: &Path,
) -> Result<(PathBuf, PathBuf)> {
    if let Some(found) = find_parent_component(component_root, relative_path)? {
        Ok(found)
    } else {
        Ok((component_root.to_path_buf(), PathBuf::from(".")))
    }
}

pub(crate) fn is_component_dir(path: &Path) -> Result<bool> {
    for artifact in &REQUIRED_ARTIFACTS {
        let artifact_path = path.join(artifact.filename());
        match fs::symlink_metadata(&artifact_path) {
            Ok(_) => return Ok(true),
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(source) => {
                return Err(KvistError::Io {
                    operation: "inspect component artifact",
                    path: artifact_path,
                    source,
                });
            }
        }
    }
    Ok(false)
}
