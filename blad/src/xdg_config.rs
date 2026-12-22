//! XDG configuration loading for standalone execution (R-022, R-023).
//!
//! Loading is read-only and optional: absent configuration preserves
//! defaults, the user layer overrides the system layer, and no run ever
//! writes configuration files.

use std::io;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::file_input::read_regular_file;

/// Configuration and custom theme size ceiling, mirroring the explicit
/// JSON theme limit enforced by [`crate::theme_file`].
const MAX_CONFIG_BYTES: usize = 131_072;

/// The `[ui]` section of `$XDG_CONFIG_HOME/kvist/config.toml`.
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct UiConfig {
    /// Built-in theme name (`auto`, `dark`, `light`, `terminal`).
    pub theme: Option<String>,
    /// Custom theme name resolved from the XDG themes directories.
    pub custom_theme: Option<String>,
    pub line_numbers: Option<bool>,
    pub wrap: Option<bool>,
    pub scrollbar: Option<bool>,
}

/// The Kvist unified configuration file.
#[derive(Default, Deserialize)]
#[serde(default)]
pub(crate) struct ConfigFile {
    pub ui: UiConfig,
}

/// The merged configuration plus one actionable diagnostic per skipped
/// unreadable or malformed layer (R-022). Diagnostics name the layer's path
/// and reason; a missing file is silent.
pub(crate) struct LoadedConfig {
    pub config: ConfigFile,
    pub issues: Vec<String>,
}

/// Load the system configuration first, then the user configuration; the
/// user layer overrides the system layer field by field. Absent files
/// preserve defaults, so zero-setup execution never fails. Each layer is
/// read and parsed independently: an unusable layer is ignored in full and reported
/// once in [`LoadedConfig::issues`], while every valid layer still applies.
pub(crate) fn load_from(paths: impl IntoIterator<Item = PathBuf>) -> LoadedConfig {
    let mut merged = ConfigFile::default();
    let mut issues = Vec::new();
    for path in paths {
        let bytes = match read_optional(&path) {
            Ok(Some(bytes)) => bytes,
            Ok(None) => continue,
            Err(error) => {
                issues.push(format!(
                    "Ignoring unreadable configuration {}: {error}",
                    path.display().to_string().escape_debug(),
                ));
                continue;
            }
        };
        match toml::from_slice::<ConfigFile>(&bytes) {
            Ok(file) => merged = merged.merge(file),
            Err(error) => issues.push(format!(
                "Ignoring malformed configuration {}: {}",
                path.display().to_string().escape_debug(),
                error.message(),
            )),
        }
    }
    LoadedConfig {
        config: merged,
        issues,
    }
}

impl ConfigFile {
    /// Overlay `overrides` (the user layer) onto `self` (the system layer).
    fn merge(self, overrides: ConfigFile) -> ConfigFile {
        ConfigFile {
            ui: UiConfig {
                theme: overrides.ui.theme.or(self.ui.theme),
                custom_theme: overrides.ui.custom_theme.or(self.ui.custom_theme),
                line_numbers: overrides.ui.line_numbers.or(self.ui.line_numbers),
                wrap: overrides.ui.wrap.or(self.ui.wrap),
                scrollbar: overrides.ui.scrollbar.or(self.ui.scrollbar),
            },
        }
    }
}

/// User configuration directory: `$XDG_CONFIG_HOME`, or `~/.config` when
/// the variable is unset or empty.
pub(crate) fn user_config_home() -> Option<PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .filter(|value| !value.is_empty())
                .map(|home| PathBuf::from(home).join(".config"))
        })
}

/// System configuration directory: `/etc`, overridable with
/// `$KVIST_SYSTEM_CONFIG_DIR` for isolated verification.
fn system_config_home() -> PathBuf {
    std::env::var_os("KVIST_SYSTEM_CONFIG_DIR")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/etc"))
}

/// `$XDG_CONFIG_HOME/kvist/config.toml` and `/etc/kvist/config.toml`, in
/// merge order: system first, user last.
pub(crate) fn config_paths() -> Vec<PathBuf> {
    let mut paths = vec![system_config_home().join("kvist").join("config.toml")];
    if let Some(home) = user_config_home() {
        paths.push(home.join("kvist").join("config.toml"));
    }
    paths
}

/// Custom theme search paths for `<name>.toml`: the user themes directory
/// first, then the system themes directory (R-023). The name must be a
/// single path component, never a traversal or an absolute path.
pub(crate) fn theme_paths(name: &str) -> Vec<PathBuf> {
    theme_paths_in(name, user_config_home().as_deref(), &system_config_home())
}

pub(super) fn theme_paths_in(name: &str, user: Option<&Path>, system: &Path) -> Vec<PathBuf> {
    let valid = !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains('/')
        && !name.contains('\\')
        && Path::new(name).file_name().is_some();
    if !valid {
        return Vec::new();
    }
    let file = format!("{name}.toml");
    let mut paths = Vec::new();
    if let Some(home) = user {
        paths.push(home.join("kvist").join("themes").join(&file));
    }
    paths.push(system.join("kvist").join("themes").join(file));
    paths
}

/// Read a bounded regular file; a missing file is not an error.
fn read_optional(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match read_regular_file(path, MAX_CONFIG_BYTES) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // R-022: the system layer loads first and the user layer overrides it
    // field by field; absent files must preserve the defaults.
    #[test]
    fn user_layer_overrides_system_and_absent_files_preserve_defaults() {
        let system = toml::from_str::<ConfigFile>(
            "[ui]\ntheme = \"light\"\ncustom_theme = \"systemic\"\nline_numbers = true\n",
        )
        .unwrap();
        let user = toml::from_str::<ConfigFile>(
            "[ui]\ntheme = \"terminal\"\nline_numbers = false\nwrap = true\n",
        )
        .unwrap();
        let merged = system.merge(user);
        assert_eq!(merged.ui.theme.as_deref(), Some("terminal"));
        // The system custom theme survives when the user layer is silent.
        assert_eq!(merged.ui.custom_theme.as_deref(), Some("systemic"));
        assert_eq!(merged.ui.line_numbers, Some(false));
        assert_eq!(merged.ui.wrap, Some(true));
        assert_eq!(merged.ui.scrollbar, None);

        let empty = ConfigFile::default();
        assert_eq!(empty.ui.theme, None);
        assert_eq!(empty.ui.custom_theme, None);
        assert_eq!(empty.ui.line_numbers, None);
    }

    #[test]
    fn theme_names_reject_traversal_and_missing_files_are_not_errors() {
        assert!(theme_paths("../evil").is_empty());
        assert!(theme_paths("a/b").is_empty());
        assert!(theme_paths("").is_empty());
        assert_eq!(
            theme_paths_in(
                "midnight",
                Some(Path::new("/tmp/xdg-user-root")),
                Path::new("/tmp/xdg-system-root")
            ),
            vec![
                PathBuf::from("/tmp/xdg-user-root/kvist/themes/midnight.toml"),
                PathBuf::from("/tmp/xdg-system-root/kvist/themes/midnight.toml"),
            ]
        );

        let temp = tempfile::tempdir().unwrap();
        let missing = temp.path().join("kvist").join("config.toml");
        assert!(read_optional(&missing).unwrap().is_none());
        std::fs::create_dir_all(missing.parent().unwrap()).unwrap();
        std::fs::write(&missing, "[ui]\ntheme = \"dark\"\n").unwrap();
        assert!(read_optional(&missing).unwrap().is_some());
    }

    // R-022: a malformed layer is ignored in full and reported exactly once
    // with its path and parse reason, never silently accepted and never at
    // the cost of the other layers.
    #[test]
    fn malformed_system_layer_does_not_suppress_the_valid_user_layer() {
        let temp = tempfile::tempdir().unwrap();
        let system = temp.path().join("system.toml");
        let user = temp.path().join("user.toml");
        std::fs::write(&system, "[ui]\nbogus = true\n").unwrap();
        std::fs::write(&user, "[ui]\ntheme = \"light\"\n").unwrap();

        let loaded = load_from([system.clone(), user.clone()]);
        // The valid user layer stays effective despite the malformed system
        // layer, and exactly one diagnostic names the skipped layer.
        assert_eq!(loaded.config.ui.theme.as_deref(), Some("light"));
        assert_eq!(loaded.issues.len(), 1, "{:?}", loaded.issues);
        assert!(
            loaded.issues[0].contains(&system.display().to_string()),
            "{:?}",
            loaded.issues
        );
        assert!(loaded.issues[0].to_lowercase().contains("malformed"));
    }

    #[test]
    fn malformed_user_layer_does_not_suppress_the_valid_system_layer() {
        let temp = tempfile::tempdir().unwrap();
        let system = temp.path().join("system.toml");
        let user = temp.path().join("user.toml");
        std::fs::write(&system, "[ui]\nline_numbers = true\n").unwrap();
        // Unknown [ui] keys fail strict validation for this layer only.
        std::fs::write(&user, "[ui]\ntheme = \"dark\"\nbogus = true\n").unwrap();

        let loaded = load_from([system.clone(), user.clone()]);
        assert_eq!(loaded.config.ui.line_numbers, Some(true));
        assert_eq!(loaded.issues.len(), 1, "{:?}", loaded.issues);
        assert!(
            loaded.issues[0].contains(&user.display().to_string()),
            "{:?}",
            loaded.issues
        );
    }

    #[test]
    fn absent_layers_report_no_diagnostics() {
        let temp = tempfile::tempdir().unwrap();
        let loaded = load_from([temp.path().join("missing.toml")]);
        assert!(loaded.issues.is_empty(), "{:?}", loaded.issues);
        assert_eq!(loaded.config.ui.theme, None);
    }
}
