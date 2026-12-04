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
const MAX_CONFIG_BYTES: usize = 65_536;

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

/// Load the system configuration first, then the user configuration; the
/// user layer overrides the system layer field by field. Absent files
/// preserve defaults, so zero-setup execution never fails.
pub(crate) fn load() -> io::Result<ConfigFile> {
    load_from(config_paths())
}

pub(crate) fn load_from(paths: impl IntoIterator<Item = PathBuf>) -> io::Result<ConfigFile> {
    let mut merged = ConfigFile::default();
    for path in paths {
        if let Some(bytes) = read_optional(&path)? {
            let file: ConfigFile = toml::from_slice(&bytes).map_err(|error| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "invalid configuration {} near byte {}",
                        path.display().to_string().escape_debug(),
                        error.span().map_or(0, |span| span.start)
                    ),
                )
            })?;
            merged = merged.merge(file);
        }
    }
    Ok(merged)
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

fn theme_paths_in(name: &str, user: Option<&Path>, system: &Path) -> Vec<PathBuf> {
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

    // Invalid TOML must surface as an explicit data error and never be
    // silently ignored when loading the XDG configuration (R-022).
    #[test]
    fn invalid_toml_is_an_explicit_data_error() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("config.toml");
        std::fs::write(&path, "[ui]\nbogus = true\n").unwrap();
        let Err(error) = load_from([path]) else {
            panic!("invalid configuration was accepted");
        };
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert!(error.to_string().contains("config.toml"), "{error}");
    }
}
