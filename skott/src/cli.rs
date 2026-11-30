//! Command-line interface for the skott binary.

use std::path::PathBuf;
use std::str::FromStr;

use clap::Parser;

/// A first-class, sandbox-integrated interactive agent runner shell.
#[derive(Debug, Parser)]
#[command(group(clap::ArgGroup::new("force_target").args(["setup", "vendor"])))]
#[command(
    name = "skott",
    version,
    about = "Talk to an AI coding agent that works inside a sandbox.",
    long_about = None,
)]
pub struct Cli {
    /// Explicitly provision locked Rust dependencies on the host and exit.
    /// Uses --cwd or the launch directory, without application configuration.
    #[arg(long, conflicts_with_all = [
        "config", "registry", "model", "effort", "profile", "theme",
        "init_config", "setup", "attach", "headless", "list_models", "prompt",
        "log_dir", "context_limit", "no_logs", "allow_control",
        "response_reserve", "disable_generation_loop_detection",
        "max_run_secs", "max_run_tokens", "max_turns",
        "allow_host_execution", "host_turns",
    ])]
    pub vendor: bool,

    /// Check canonical cached dependencies cheaply, or admit native Git/alternate
    /// sources through offline Cargo metadata without acquisition or compilation.
    #[arg(long, requires = "vendor", conflicts_with = "offline")]
    pub check: bool,

    /// Restrict explicit native cache provisioning to Cargo's existing material.
    /// This is Cargo's offline mode, not an OS sandbox.
    #[arg(long, requires = "vendor", conflicts_with = "check")]
    pub offline: bool,

    /// Inspect a shared live run journal without initializing models or tools.
    #[arg(long, value_name = "JOURNAL", conflicts_with_all = ["prompt", "headless", "list_models"])]
    pub attach: Option<PathBuf>,

    /// Follow appended diagnostic records when inspection output is not a terminal.
    #[arg(long, requires = "attach")]
    pub follow: bool,

    /// Explicit private control capability for the attached run.
    #[arg(long, requires = "attach", value_name = "SOCKET")]
    pub control: Option<PathBuf>,

    /// Request cancellation; does not undo already observed or unknown effects.
    #[arg(long, requires = "control", conflicts_with = "guide")]
    pub cancel_run: bool,

    /// Queue supplemental guidance; acknowledgement does not imply delivery.
    #[arg(long, requires = "control", value_name = "TEXT")]
    pub guide: Option<String>,

    /// Path to the TOML configuration file. Without this flag the
    /// configuration is resolved in order: `./skott.toml` in the
    /// current directory, then `$XDG_CONFIG_HOME/skott/config.toml`
    /// (or `$HOME/.config` when `XDG_CONFIG_HOME` is unset), then the
    /// `XDG_CONFIG_DIRS` system locations (default `/etc/xdg`).
    #[arg(short, long, value_name = "PATH")]
    pub config: Option<PathBuf>,

    /// Create a portable starter and exit, never overwriting an existing file.
    /// --config selects the destination (default skott.toml under --cwd or the
    /// current directory); --model NAME references a shared native profile.
    #[arg(long, conflicts_with_all = ["setup", "attach", "headless", "list_models", "prompt", "allow_host_execution", "allow_control"])]
    pub init_config: bool,

    /// Discover, qualify and save a shared provider profile without a Skott config.
    #[arg(long, conflicts_with_all = ["headless", "list_models"])]
    pub setup: bool,

    /// Explicit shared provider registry (also used by --setup/--init-config).
    #[arg(long, value_name = "PATH")]
    pub registry: Option<PathBuf>,

    /// Save an unqualified setup profile, or explicitly reconcile cached dependencies.
    #[arg(long, requires = "force_target", conflicts_with = "check")]
    pub force: bool,

    /// Select a configured model id, or a shared native profile for --init-config.
    #[arg(short, long, value_name = "ID")]
    pub model: Option<String>,

    /// Run one Copilot ACP prompt in a Galla sandbox with a local model.
    #[arg(long, requires_all = ["copilot_runtime", "copilot_sha256", "cwd", "log_dir", "model", "prompt"],
        conflicts_with_all = ["allow_host_execution", "allow_control", "no_logs", "setup",
            "vendor", "attach", "init_config", "list_models", "project_review", "effort", "profile",
            "context_limit", "response_reserve", "disable_generation_loop_detection",
            "max_run_tokens", "max_turns"])]
    pub sandboxed_copilot: bool,

    /// Installed Copilot ELF executable under /usr (not its package launcher).
    #[arg(long, requires = "sandboxed_copilot", value_name = "PATH")]
    pub copilot_runtime: Option<PathBuf>,

    /// Expected digest of the installed Copilot executable (sha256:HEX).
    #[arg(long, requires = "sandboxed_copilot", value_name = "DIGEST")]
    pub copilot_sha256: Option<String>,

    /// Set the thinking effort (none, minimal, low, medium, high, xhigh, max).
    #[arg(short = 'e', long, value_name = "LEVEL")]
    pub effort: Option<String>,

    /// Set the working directory (must exist).
    #[arg(long, value_name = "PATH")]
    pub cwd: Option<PathBuf>,

    /// Select a language tool profile (generic, python, rust, javascript, go, c).
    #[arg(short, long, value_name = "NAME")]
    pub profile: Option<String>,

    /// Select the UI theme (dark, light). Overrides the configuration's
    /// `theme` key for this run.
    #[arg(long, value_name = "NAME")]
    pub theme: Option<String>,

    /// Print the configured models and exit.
    #[arg(long)]
    pub list_models: bool,

    /// Directory for the session journal and transcript (default
    /// `.skott/runs` under the working directory).
    #[arg(long, value_name = "PATH")]
    pub log_dir: Option<PathBuf>,

    /// Context hint in tokens if the provider does not advertise serving capacity.
    #[arg(long, value_name = "TOKENS")]
    pub context_limit: Option<usize>,

    /// Do not write the durable session journal and transcript.
    #[arg(long)]
    pub no_logs: bool,

    /// Expose a private local cancellation/guidance socket; requires sandboxed
    /// execution and private durable logs. The operator receives its capability.
    #[arg(long, conflicts_with_all = ["no_logs", "allow_host_execution", "setup", "attach", "list_models"])]
    pub allow_control: bool,

    /// Run one sandboxed prompt without a terminal; requires durable logging.
    #[arg(long, requires = "prompt", conflicts_with_all = ["allow_host_execution", "host_turns", "no_logs", "list_models", "setup"])]
    pub headless: bool,

    /// Review and accept governed project documents.
    #[arg(long)]
    pub project_review: bool,

    /// Emit version-one NDJSON events rather than only the final answer.
    #[arg(long, requires = "headless")]
    pub json: bool,

    /// Output reserve (otherwise model config or up to 8192, window permitting).
    #[arg(long, value_parser = clap::value_parser!(u32).range(1..=1_048_576))]
    pub response_reserve: Option<u32>,

    /// Explicit native exception for intentional repetitive output. Tool
    /// protection, budgets and grants remain enabled; external agents do not
    /// support this native capability.
    #[arg(long)]
    pub disable_generation_loop_detection: bool,

    /// Optional whole-task wall limit, including requests, retries and tools.
    /// No default cutoff; new idle prompts start fresh budgets.
    #[arg(long, value_parser = clap::value_parser!(u64).range(1..))]
    pub max_run_secs: Option<u64>,

    /// Estimated input plus reserved output tokens across all model attempts.
    /// No default cumulative-token cutoff.
    #[arg(long, value_parser = clap::value_parser!(u64).range(1..))]
    pub max_run_tokens: Option<u64>,

    /// Optional sandboxed model turns without human intervention. Delivered
    /// guidance renews this allowance; no default turn ceiling.
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u32).range(1..), conflicts_with = "allow_host_execution")]
    pub max_turns: Option<u32>,

    /// An initial prompt to submit (optional).
    pub prompt: Option<String>,

    /// Bypass the Bubblewrap sandbox and run the agent's commands directly on
    /// the host. Never the default: without it the agent is confined to the
    /// sandbox, multi-turn, and needs no acknowledgement. With it, the agent
    /// runs with host privileges and is single-turn by default because a single
    /// prompt must not be able to drive an unbounded autonomous loop under those
    /// privileges; raise the cap with `--host-turns` only when that risk is
    /// accepted. This flag is only meaningful when host execution is requested.
    #[arg(long)]
    pub allow_host_execution: bool,

    /// Maximum autonomous turns a single prompt may drive, only when
    /// `--allow-host-execution` is set. Off by default (one turn), because the
    /// elevated privileges are the overuse concern. Valid when host execution is
    /// enabled.
    #[arg(long, value_name = "N", requires = "allow_host_execution")]
    pub host_turns: Option<u32>,
}

/// The per-app configuration directory name under the XDG config directories.
const CONFIG_SUBDIR: &str = "skott";
/// The configuration file name inside the XDG configuration directory.
const CONFIG_FILE: &str = "config.toml";
/// The project-local configuration file name searched in the current directory.
const LOCAL_CONFIG_FILE: &str = "skott.toml";
/// The default XDG system configuration directory (per the XDG Base Directory
/// specification).
const DEFAULT_XDG_CONFIG_DIRS: &str = "/etc/xdg";

pub(crate) const CONFIG_CREATION_GUIDANCE: &str = "Create a starter with `skott --init-config` (or `skott --init-config --config PATH`). \
     Then run `skott --setup` to configure shared providers and set default_provider in the starter. \
     To reuse an existing native profile without copying project settings, use \
     `skott --init-config --model NAME --registry /path/to/providers.toml`.";

/// Resolves which configuration file to load, honouring an explicit `--config`
/// path first, then the project-local file in the current directory, then the
/// XDG Base Directory specification: `$XDG_CONFIG_HOME` (or `$HOME/.config`
/// when unset) followed by the `$XDG_CONFIG_DIRS` system locations (default
/// `/etc/xdg`). Only the current directory is searched for the project-local
/// file; subdirectories are never searched.
pub fn resolve_config_path(
    explicit: Option<PathBuf>,
) -> std::result::Result<std::path::PathBuf, String> {
    resolve_config_path_with(explicit, std::env::current_dir().ok(), |name| {
        std::env::var_os(name)
    })
}

/// The testable core of [`resolve_config_path`] with an injectable current
/// directory and environment lookup.
pub fn resolve_config_path_with(
    explicit: Option<PathBuf>,
    cwd: Option<std::path::PathBuf>,
    env: impl Fn(&str) -> Option<std::ffi::OsString>,
) -> std::result::Result<std::path::PathBuf, String> {
    if let Some(path) = explicit {
        return Ok(path);
    }
    if let Some(workdir) = cwd {
        let local = workdir.join(LOCAL_CONFIG_FILE);
        if local.is_file() {
            return Ok(local);
        }
    }
    if let Some(dir) = xdg_user_config_dir(&env) {
        let candidate = dir.join(CONFIG_SUBDIR).join(CONFIG_FILE);
        if candidate.is_file() {
            return Ok(candidate);
        }
    }
    for dir in xdg_system_config_dirs(&env) {
        let candidate = dir.join(CONFIG_SUBDIR).join(CONFIG_FILE);
        if candidate.is_file() {
            return Ok(candidate);
        }
    }
    let user_dir = xdg_user_config_dir(&env).map(|dir| dir.join(CONFIG_SUBDIR).join(CONFIG_FILE));
    let locations = match user_dir {
        Some(path) => format!(
            "no configuration found; pass --config PATH, create {LOCAL_CONFIG_FILE} in the \n\
             current directory, or place {CONFIG_SUBDIR}/{CONFIG_FILE} at `{}`",
            path.display()
        ),
        None => format!(
            "no configuration found; pass --config PATH, create {LOCAL_CONFIG_FILE} in the \n\
             current directory, or place {CONFIG_SUBDIR}/{CONFIG_FILE} in an XDG config directory"
        ),
    };
    Err(format!("{locations}\n{CONFIG_CREATION_GUIDANCE}"))
}

/// The XDG user configuration directory: `$XDG_CONFIG_HOME` when set to an
/// absolute path (per the XDG Base Directory specification; a relative value
/// is treated as unset), otherwise `$HOME/.config`.
fn xdg_user_config_dir(
    env: &impl Fn(&str) -> Option<std::ffi::OsString>,
) -> Option<std::path::PathBuf> {
    match env("XDG_CONFIG_HOME").map(std::path::PathBuf::from) {
        Some(dir) if dir.is_absolute() => return Some(dir),
        // A relative XDG_CONFIG_HOME violates the specification; fall back to
        // the $HOME/.config default rather than treating it as a directory.
        Some(_) | None => {}
    }
    env("HOME").map(|home| std::path::PathBuf::from(home).join(".config"))
}

/// The XDG system configuration directories from `$XDG_CONFIG_DIRS`
/// (colon-separated, default `/etc/xdg`), in priority order.
fn xdg_system_config_dirs(
    env: &impl Fn(&str) -> Option<std::ffi::OsString>,
) -> Vec<std::path::PathBuf> {
    let raw = env("XDG_CONFIG_DIRS")
        .map(|value| value.to_string_lossy().into_owned())
        .unwrap_or_else(|| DEFAULT_XDG_CONFIG_DIRS.to_owned());
    if raw.trim().is_empty() {
        return vec![std::path::PathBuf::from(DEFAULT_XDG_CONFIG_DIRS)];
    }
    raw.split(':')
        .filter(|entry| !entry.is_empty())
        .map(std::path::PathBuf::from)
        .collect()
}

/// Parses a thinking effort level for the CLI, with a descriptive error.
pub fn parse_effort(value: &str) -> std::result::Result<sav::ReasoningEffort, String> {
    sav::ReasoningEffort::from_str(value).map_err(|_| {
        format!("invalid thinking effort `{value}`; expected none, minimal, low, medium, high, xhigh, or max")
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;
    use std::path::Path;

    #[test]
    fn headless_is_terminal_free_but_has_no_host_or_recording_escape() {
        assert!(Cli::try_parse_from(["skott", "--headless", "--json", "inspect"]).is_ok());
        for flag in ["--allow-host-execution", "--host-turns", "--no-logs"] {
            let mut args = vec!["skott", "--headless", flag];
            if flag == "--host-turns" {
                args.push("2");
            }
            args.push("inspect");
            assert!(Cli::try_parse_from(args).is_err(), "{flag}");
        }
        assert!(Cli::try_parse_from(["skott", "--headless"]).is_err());
        assert!(Cli::try_parse_from(["skott", "--json", "inspect"]).is_err());
    }

    #[test]
    fn parses_model_effort_cwd_profile_overrides_and_prompt() {
        let cli = Cli::parse_from([
            "skott",
            "-m",
            "llama",
            "-e",
            "high",
            "--cwd",
            "/tmp/work",
            "-p",
            "rust",
            "do the thing",
        ]);
        assert_eq!(cli.model.as_deref(), Some("llama"));
        assert_eq!(cli.effort.as_deref(), Some("high"));
        assert_eq!(cli.cwd, Some(PathBuf::from("/tmp/work")));
        assert_eq!(cli.profile.as_deref(), Some("rust"));
        assert_eq!(cli.prompt.as_deref(), Some("do the thing"));
        assert!(!cli.list_models);
    }

    #[test]
    fn prompt_defaults_to_sandboxed_multi_turn() {
        // The sandbox is the safe default: a prompt runs multi-turn with no host
        // privileges and no explicit acknowledgement.
        let cli = Cli::try_parse_from(["skott", "explain this"]).expect("valid prompt");
        assert!(
            !cli.allow_host_execution,
            "host privileges require an explicit flag"
        );
        assert!(
            cli.host_turns.is_none(),
            "host turn cap is unset by default"
        );
        assert_eq!(cli.prompt.as_deref(), Some("explain this"));
        assert_eq!(cli.max_turns, None);
        assert_eq!(cli.max_run_secs, None);
        assert_eq!(cli.max_run_tokens, None);
    }

    #[test]
    fn optional_caps_allow_multi_day_runs_but_reject_zero_and_host_turn_override() {
        let cli = Cli::try_parse_from([
            "skott",
            "--max-turns",
            "10000",
            "--max-run-secs",
            "604800",
            "--max-run-tokens",
            "2000000000",
            "long task",
        ])
        .unwrap();
        assert_eq!(cli.max_turns, Some(10000));
        assert_eq!(cli.max_run_secs, Some(604800));
        assert_eq!(cli.max_run_tokens, Some(2_000_000_000));
        for flag in ["--max-turns", "--max-run-secs", "--max-run-tokens"] {
            assert!(Cli::try_parse_from(["skott", flag, "0", "task"]).is_err());
        }
        assert!(
            Cli::try_parse_from([
                "skott",
                "--allow-host-execution",
                "--max-turns",
                "2",
                "task"
            ])
            .is_err()
        );
    }

    #[test]
    fn allow_host_execution_requires_explicit_flag() {
        let cli = Cli::try_parse_from(["skott", "--allow-host-execution", "refactor this"])
            .expect("valid prompt");
        assert!(
            cli.allow_host_execution,
            "host privileges require an explicit flag"
        );
        assert_eq!(cli.prompt.as_deref(), Some("refactor this"));
    }

    #[test]
    fn host_turns_parses_only_with_allow_host_execution() {
        let cli = Cli::parse_from([
            "skott",
            "--allow-host-execution",
            "--host-turns",
            "5",
            "refactor this",
        ]);
        assert!(cli.allow_host_execution);
        assert_eq!(cli.host_turns, Some(5));
        assert_eq!(cli.prompt.as_deref(), Some("refactor this"));
    }

    #[test]
    fn host_turns_without_host_execution_is_rejected() {
        assert!(Cli::try_parse_from(["skott", "--host-turns", "5"]).is_err());
    }

    #[test]
    fn parses_list_models_and_session_flags() {
        let cli = Cli::parse_from([
            "skott",
            "--list-models",
            "--no-logs",
            "--context-limit",
            "4096",
            "--log-dir",
            "/tmp/logs",
        ]);
        assert!(cli.list_models);
        assert!(cli.no_logs);
        assert_eq!(cli.context_limit, Some(4096));
        assert_eq!(cli.log_dir, Some(PathBuf::from("/tmp/logs")));
    }

    #[test]
    fn parses_an_empty_cli_when_idle() {
        let cli = Cli::parse_from(["skott"]);
        assert!(cli.model.is_none());
        assert!(cli.effort.is_none());
        assert!(cli.cwd.is_none());
        assert!(cli.profile.is_none());
        assert!(cli.prompt.is_none());
        assert!(!cli.list_models);
        assert!(!cli.setup);
        assert!(cli.registry.is_none());
        assert!(!cli.allow_host_execution);
        assert!(cli.host_turns.is_none());
    }

    #[test]
    fn parses_setup_with_explicit_registry() {
        let cli = Cli::parse_from([
            "skott",
            "--setup",
            "--registry",
            "/workspace/providers.toml",
        ]);
        assert!(cli.setup);
        assert_eq!(
            cli.registry,
            Some(PathBuf::from("/workspace/providers.toml"))
        );
    }

    /// A fixed fake environment for the resolver tests (owned, so no lifetime
    /// is captured from a temporary slice).
    fn env_map(
        pairs: Vec<(&'static str, &'static str)>,
    ) -> impl Fn(&str) -> Option<std::ffi::OsString> {
        move |name| {
            pairs
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| (*value).into())
        }
    }

    fn no_env() -> impl Fn(&str) -> Option<std::ffi::OsString> {
        |_| None
    }

    #[test]
    fn resolve_config_path_prefers_an_explicit_path() {
        let explicit = PathBuf::from("/tmp/explicit.toml");
        let resolved = resolve_config_path_with(
            Some(explicit.clone()),
            Some(PathBuf::from("/tmp")),
            no_env(),
        )
        .expect("explicit path resolves");
        assert_eq!(resolved, explicit);
    }

    /// Creates the conventional layout under a temp root and returns the paths.
    fn config_tree() -> (tempfile::TempDir, PathBuf, PathBuf, PathBuf) {
        let root = tempfile::tempdir().expect("tempdir");
        let local = root.path().join("local");
        let user = root.path().join("xdg-user");
        let system = root.path().join("xdg-sys");
        for dir in [&local, &user.join("skott"), &system.join("skott")] {
            std::fs::create_dir_all(dir).expect("create dir");
        }
        let local_file = local.join(LOCAL_CONFIG_FILE);
        let user_file = user.join("skott").join("config.toml");
        let system_file = system.join("skott").join("config.toml");
        for file in [&local_file, &user_file, &system_file] {
            std::fs::write(file, "").expect("seed config file");
        }
        (root, local_file, user_file, system_file)
    }

    fn str_of(path: &Path) -> &'static str {
        Box::leak(Box::new(path.to_string_lossy().into_owned()))
    }

    #[test]
    fn resolve_config_path_prefers_the_local_file_over_xdg() {
        // The local file is honoured even when an XDG user config exists.
        let (_root, local_file, user_file, _) = config_tree();
        // XDG_CONFIG_HOME is the parent of the `skott` directory.
        let xdg = user_file
            .parent()
            .expect("skott dir")
            .parent()
            .expect("xdg dir");
        let env = env_map(vec![("XDG_CONFIG_HOME", str_of(xdg))]);
        let resolved = resolve_config_path_with(
            None,
            Some(local_file.parent().expect("parent").to_owned()),
            env,
        )
        .expect("local file resolves");
        assert_eq!(resolved, local_file);
    }

    #[test]
    fn resolve_config_path_uses_xdg_config_home_when_no_local_file() {
        let (_root, local_file, user_file, _) = config_tree();
        let local_dir = local_file.parent().expect("parent");
        // Remove the local file so the XDG user config is the first hit.
        let _ = std::fs::remove_file(&local_file);
        let xdg = user_file
            .parent()
            .expect("skott dir")
            .parent()
            .expect("xdg dir");
        let env = env_map(vec![("XDG_CONFIG_HOME", str_of(xdg))]);
        let resolved = resolve_config_path_with(None, Some(local_dir.to_owned()), env)
            .expect("xdg user config resolves");
        assert_eq!(resolved, user_file);
    }

    #[test]
    fn resolve_config_path_falls_back_to_home_dot_config() {
        let (root, _, user_file, _) = config_tree();
        let _ = std::fs::remove_file(user_file);
        let home = root.path().join("home");
        let home_config = home.join(".config").join("skott").join("config.toml");
        std::fs::create_dir_all(home_config.parent().expect("parent")).expect("create");
        std::fs::write(&home_config, "").expect("seed");
        let empty = root.path().join("empty");
        std::fs::create_dir_all(&empty).expect("create");
        let env = env_map(vec![("HOME", str_of(&home))]);
        let resolved =
            resolve_config_path_with(None, Some(empty), env).expect("HOME/.config resolves");
        assert_eq!(resolved, home_config);
    }

    #[test]
    fn resolve_config_path_treats_relative_xdg_config_home_as_unset() {
        // The XDG specification requires an absolute XDG_CONFIG_HOME; a
        // relative value must not be used as a directory.
        let (root, _, user_file, _) = config_tree();
        let _ = std::fs::remove_file(user_file);
        let home = root.path().join("home");
        let home_config = home.join(".config").join("skott").join("config.toml");
        std::fs::create_dir_all(home_config.parent().expect("parent")).expect("create");
        std::fs::write(&home_config, "").expect("seed");
        let empty = root.path().join("empty");
        std::fs::create_dir_all(&empty).expect("create");
        let env = env_map(vec![
            ("XDG_CONFIG_HOME", "relative/dir"),
            ("HOME", str_of(&home)),
        ]);
        let resolved =
            resolve_config_path_with(None, Some(empty), env).expect("falls back to HOME/.config");
        assert_eq!(resolved, home_config);
    }

    #[test]
    fn resolve_config_path_walks_xdg_config_dirs_in_order() {
        // When no local file and no XDG user config exist, the first
        // XDG_CONFIG_DIRS entry that has the file wins.
        let (root, local_file, user_file, system_file) = config_tree();
        let _ = std::fs::remove_file(&local_file);
        let _ = std::fs::remove_file(user_file);
        let system = system_file
            .parent()
            .expect("parent")
            .parent()
            .expect("parent");
        let empty = root.path().join("empty");
        std::fs::create_dir_all(&empty).expect("create");
        let env = env_map(vec![
            ("XDG_CONFIG_DIRS", str_of(system)),
            ("HOME", str_of(root.path())),
        ]);
        let resolved = resolve_config_path_with(None, Some(empty), env)
            .expect("first XDG_CONFIG_DIRS entry resolves");
        assert_eq!(resolved, system_file);
    }

    #[test]
    fn resolve_config_path_reports_when_nothing_exists() {
        let (root, local_file, user_file, system_file) = config_tree();
        let _ = std::fs::remove_file(local_file);
        let _ = std::fs::remove_file(user_file);
        let _ = std::fs::remove_file(system_file);
        let empty = root.path().join("empty");
        std::fs::create_dir_all(&empty).expect("create");
        let env = env_map(vec![("HOME", str_of(root.path()))]);
        let err = resolve_config_path_with(None, Some(empty), env)
            .expect_err("no config anywhere must fail");
        let conventional = root
            .path()
            .join(".config")
            .join("skott")
            .join("config.toml")
            .display()
            .to_string();
        assert!(
            err.contains(&conventional),
            "the error names the conventional location: {err}"
        );
        assert!(
            err.contains(LOCAL_CONFIG_FILE),
            "the error names the local file: {err}"
        );
    }
}
