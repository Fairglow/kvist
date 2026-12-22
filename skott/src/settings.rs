//! Per-user persistent settings for Skott, retained across projects, working
//! directories, attempts, prompts, sessions, and invocations of the tool.
//!
//! The store is a single TOML file under the user's XDG configuration
//! directory (`~/.config/skott/settings.toml`, or `$XDG_CONFIG_HOME/skott/`),
//! deliberately independent of any project configuration file: settings are
//! per user, not per project. Every user-facing setting is covered — the UI
//! theme, the show/hide presentation state of reasoning and tool output, the
//! selected model, and the preferred thinking effort per agent (model id).
//!
//! Precedence (highest wins, lower levels only fill what is unset):
//!
//! 1. an explicit CLI override for this invocation;
//! 2. the retained per-user settings;
//! 3. the project configuration file's defaults;
//! 4. the built-in defaults.
//!
//! Changes made in the TUI (theme cycling, thinking/tool presentation
//! cycling, effort selection, model selection) are written back to the store
//! immediately, so the next invocation of Skott — in any project or working
//! directory — restores them automatically and reliably. A write failure is
//! reported but never aborts the session; a corrupt or unreadable store is
//! ignored (defaults apply) rather than fatal, so broken settings can never
//! block a run.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use sav::ReasoningEffort;
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

/// The settings file name under the user's XDG configuration directory.
pub const SETTINGS_FILE: &str = "settings.toml";

/// The byte ceiling for the settings file, mirroring the configuration file's
/// bound: the store is user-owned text and stays small.
pub const MAX_SETTINGS_BYTES: u64 = 128 * 1024;

/// The retained per-user settings. Unknown fields are rejected on load so a
/// typo in the file is caught rather than silently ignored, but every field
/// defaults: a partial or empty store is valid.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    /// The UI theme name in effect (`dark`, `light`, `terminal`, or a custom
    /// theme file name). `None` falls through to the configuration's theme.
    #[serde(default)]
    pub theme: Option<String>,
    /// The show/hide presentation state of reasoning: `Some(true)` shows
    /// every reasoning run, `Some(false)` hides them, `None` follows the
    /// auto-compact default. Display-only; everything is always logged.
    #[serde(default)]
    pub show_reasoning: Option<bool>,
    /// The show/hide presentation state of tool output, in the same manner.
    #[serde(default)]
    pub show_tool_output: Option<bool>,
    /// The last model selected in the TUI. `None` falls through to the
    /// configuration's selection.
    #[serde(default)]
    pub model: Option<String>,
    /// The preferred thinking effort per agent (model id), so selecting the
    /// same agent again next time restores its preferred effort
    /// automatically. `None` falls through to the configuration's default.
    #[serde(default)]
    pub effort_by_model: BTreeMap<String, ReasoningEffort>,
}

impl Settings {
    /// The settings file path for the user: `$XDG_CONFIG_HOME/skott/` when
    /// that is an absolute directory, else `$HOME/.config/skott/`, else
    /// `None` when neither environment variable is usable (settings then
    /// simply do not persist rather than guessing a location).
    pub fn path() -> Option<PathBuf> {
        Self::path_with(|name| std::env::var_os(name))
    }

    /// The testable core of [`Settings::path`] with an injectable environment
    /// lookup.
    pub fn path_with(env: impl Fn(&str) -> Option<std::ffi::OsString>) -> Option<PathBuf> {
        match env("XDG_CONFIG_HOME").map(PathBuf::from) {
            Some(dir) if dir.is_absolute() => return Some(dir.join("skott").join(SETTINGS_FILE)),
            // A relative XDG_CONFIG_HOME violates the specification; fall
            // back to the $HOME/.config default rather than treating it as
            // a directory.
            Some(_) | None => {}
        }
        env("HOME").map(|home| {
            PathBuf::from(home)
                .join(".config")
                .join("skott")
                .join(SETTINGS_FILE)
        })
    }

    /// Loads the retained settings from `path`. A missing, unreadable, or
    /// over-large file yields the default settings (never a fatal error), so
    /// broken settings can never block a run.
    pub fn load(path: &Path) -> Result<Settings> {
        let metadata = match std::fs::metadata(path) {
            Ok(metadata) => metadata,
            Err(_) => return Ok(Settings::default()),
        };
        if metadata.len() > MAX_SETTINGS_BYTES {
            return Err(Error::Config {
                path: Some(path.display().to_string()),
                reason: format!(
                    "settings file is {} bytes, over the {MAX_SETTINGS_BYTES}-byte limit",
                    metadata.len()
                ),
            });
        }
        let contents = match std::fs::read_to_string(path) {
            Ok(contents) => contents,
            Err(_) => return Ok(Settings::default()),
        };
        // A parse error yields the defaults, never a fatal error: broken
        // settings can never block a run, and the next save restores a valid
        // store from the live settings.
        let settings = toml::from_str::<Settings>(&contents).unwrap_or_default();
        Ok(settings)
    }

    /// Writes the settings atomically to `path`: the new content is staged
    /// beside the file and renamed over it, so a crash mid-write never leaves
    /// a half-written store. Parent directories are created as needed.
    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent).map_err(|error| {
                io_error(
                    "create settings directory",
                    Some(path.display().to_string()),
                    error,
                )
            })?;
        }
        let encoded = toml::to_string_pretty(self).map_err(|error| Error::Config {
            path: Some(path.display().to_string()),
            reason: format!("settings could not be serialized: {error}"),
        })?;
        let staged = path.with_extension("toml.staged");
        std::fs::write(&staged, encoded.as_bytes()).map_err(|error| {
            io_error(
                "stage settings file",
                Some(staged.display().to_string()),
                error,
            )
        })?;
        std::fs::rename(&staged, path).map_err(|error| {
            io_error(
                "replace settings file",
                Some(path.display().to_string()),
                error,
            )
        })
    }

    /// The retained thinking effort for one model id, when the store holds a
    /// preference for it.
    pub fn effort_for(&self, model_id: &str) -> Option<ReasoningEffort> {
        self.effort_by_model.get(model_id).copied()
    }
}

/// Wraps a filesystem error into a configuration error.
fn io_error(action: &str, path: Option<String>, error: std::io::Error) -> Error {
    Error::Config {
        path,
        reason: format!("{action}: {error}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_follows_xdg_config_home_when_absolute() {
        let path = Settings::path_with(|name| match name {
            "XDG_CONFIG_HOME" => Some(std::ffi::OsString::from("/xdg/config")),
            "HOME" => Some(std::ffi::OsString::from("/home/user")),
            _ => None,
        });
        assert_eq!(
            path.as_deref(),
            Some(Path::new("/xdg/config/skott/settings.toml"))
        );
    }

    #[test]
    fn path_falls_back_to_home_config_for_relative_or_missing_xdg() {
        let path = Settings::path_with(|name| match name {
            "XDG_CONFIG_HOME" => Some(std::ffi::OsString::from("relative/config")),
            "HOME" => Some(std::ffi::OsString::from("/home/user")),
            _ => None,
        });
        assert_eq!(
            path.as_deref(),
            Some(Path::new("/home/user/.config/skott/settings.toml"))
        );
        let path = Settings::path_with(|_| None);
        assert!(
            path.is_none(),
            "no environment: settings simply do not persist"
        );
    }

    #[test]
    fn load_treats_missing_and_corrupt_files_as_defaults_not_fatal() {
        let dir = std::env::temp_dir().join("skott-settings-load-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // Missing file: defaults, no error.
        let settings = Settings::load(&dir.join("settings.toml")).unwrap();
        assert_eq!(settings, Settings::default());
        // Corrupt file: defaults, no error (settings never block a run).
        std::fs::write(dir.join("settings.toml"), "not valid toml [").unwrap();
        let settings = Settings::load(&dir.join("settings.toml")).unwrap();
        assert_eq!(settings, Settings::default());
        // An unknown field yields the defaults, never a fatal error.
        std::fs::write(dir.join("settings.toml"), "bogus = 1\n").unwrap();
        let settings = Settings::load(&dir.join("settings.toml")).unwrap();
        assert_eq!(settings, Settings::default());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_round_trips_every_setting_and_is_atomic() {
        let dir = std::env::temp_dir().join("skott-settings-save-test");
        let _ = std::fs::remove_dir_all(&dir);
        let settings = Settings {
            theme: Some("light".to_owned()),
            show_reasoning: Some(true),
            show_tool_output: Some(false),
            model: Some("local".to_owned()),
            effort_by_model: BTreeMap::from([("local".to_owned(), ReasoningEffort::High)]),
        };
        settings
            .save(&dir.join("skott").join("settings.toml"))
            .unwrap();
        let loaded = Settings::load(&dir.join("skott").join("settings.toml")).unwrap();
        assert_eq!(loaded, settings);
        // No staged file is left behind after a successful save.
        assert!(!dir.join("skott").join("settings.toml.staged").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn effort_for_reads_the_per_agent_preference() {
        let settings = Settings {
            effort_by_model: BTreeMap::from([("agent".to_owned(), ReasoningEffort::Max)]),
            ..Settings::default()
        };
        assert_eq!(settings.effort_for("agent"), Some(ReasoningEffort::Max));
        assert_eq!(settings.effort_for("other"), None);
    }
}
