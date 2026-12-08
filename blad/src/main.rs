//! Standalone document viewer with optional Skott session integration.

#[cfg(feature = "sessions")]
use blad::session;
use blad::{
    ColorDepth, DiagramCharset, MathMode, MermaidMode, MermaidTreeMode, RenderOptions, Theme,
    display,
};
use clap::{CommandFactory, Parser, ValueEnum};
use std::io::{self, IsTerminal, Write};
use std::path::PathBuf;

mod file_input;
mod theme_file;
mod xdg_config;

#[derive(Parser)]
#[command(
    name = "blad",
    about = "Terminal document viewer and streaming pager",
    version,
    propagate_version = true,
    subcommand_precedence_over_arg = true
)]
pub struct Cli {
    /// Directory containing skott session runs (default: .skott/runs)
    #[clap(long, global = true, value_name = "PATH")]
    #[cfg(feature = "sessions")]
    log_dir: Option<PathBuf>,

    /// Output without paging; plain unless --color always is explicit
    #[clap(long, global = true)]
    dump: bool,

    /// Show line numbers in interactive viewer
    #[clap(long, global = true)]
    line_numbers: bool,

    /// Override document syntax (e.g. rust, python, diff, log, markdown, text)
    #[clap(long, global = true, value_name = "SYNTAX")]
    syntax: Option<String>,

    /// Terminal appearance, or a custom theme name from the XDG theme
    /// directories; auto uses environment hints without querying stdin
    #[clap(long, global = true, value_name = "THEME")]
    theme: Option<String>,

    /// Load an explicit JSON theme/palette file (maximum 64 KiB)
    #[clap(long, global = true, value_name = "PATH")]
    theme_file: Option<PathBuf>,

    /// Color policy for viewing and dumps
    #[clap(long, global = true, value_enum, default_value = "auto")]
    color: ColorChoice,

    /// Project supported mathematics into Unicode, or preserve its source
    #[clap(long, global = true, value_enum, default_value = "unicode")]
    math: MathMode,

    /// Render admitted Mermaid diagrams as terminal text, or show source
    #[clap(long, global = true, value_enum, default_value = "text")]
    mermaid: MermaidMode,

    /// Blad's default diagram projection, or Merman's native output (debug only)
    #[clap(long, global = true, value_enum, default_value = "text")]
    mermaid_tree: MermaidTreeMode,

    /// Character set for text diagrams
    #[clap(long, global = true, value_enum, default_value = "unicode")]
    diagram_charset: DiagramCharset,

    /// Strip unsupported HTML markup, retaining its text contents
    #[clap(long, global = true)]
    strip_html: bool,

    /// Files in tab order; '-' reads redirected stdin (also used with no files)
    #[arg(value_name = "FILE", num_args = 1..)]
    files: Vec<PathBuf>,

    #[cfg(feature = "sessions")]
    #[clap(subcommand)]
    command: Option<Command>,
}

#[derive(Clone, Copy, ValueEnum)]
enum ThemeChoice {
    Auto,
    Dark,
    Light,
    Terminal,
}

impl std::str::FromStr for ThemeChoice {
    type Err = ();

    /// Accept only the built-in theme names; anything else is a custom XDG
    /// theme name resolved from the themes directories.
    fn from_str(name: &str) -> Result<Self, Self::Err> {
        match name {
            "auto" => Ok(Self::Auto),
            "dark" => Ok(Self::Dark),
            "light" => Ok(Self::Light),
            "terminal" => Ok(Self::Terminal),
            _ => Err(()),
        }
    }
}

#[derive(Clone, Copy, ValueEnum)]
enum ColorChoice {
    Auto,
    Always,
    Never,
}

/// Resolve the active appearance: the `--theme` name (built-in `auto`,
/// `dark`, `light`, `terminal`, or a custom XDG theme), then optional
/// XDG configuration, then environment-derived defaults. Explicit CLI
/// selections and the `--theme-file` palette always take precedence.
/// Returns the render options and the resolved `[ui] line_numbers`
/// preference.
fn render_options(cli: &Cli) -> std::io::Result<(RenderOptions, bool)> {
    render_options_in(cli, &xdg_config::config_paths(), &xdg_config::theme_paths)
}

/// Resolve render options against explicit configuration and theme search
/// roots; the isolated-roots seam used by the resolver regression test.
fn render_options_in(
    cli: &Cli,
    config_paths: &[PathBuf],
    theme_paths: &dyn Fn(&str) -> Vec<PathBuf>,
) -> std::io::Result<(RenderOptions, bool)> {
    // The explicit CLI theme name outranks any configured selection, while
    // the `--theme-file` palette always wins over custom theme palettes.
    let explicit_theme = cli.theme.as_deref();
    let mut theme_name = explicit_theme.map(str::to_string);
    let mut custom = None;
    let mut line_numbers = cli.line_numbers;
    match xdg_config::load_from(config_paths.iter().cloned()) {
        Ok(config) => {
            if theme_name.is_none() {
                theme_name = config.ui.theme;
            }
            // A configured custom theme is advisory: an unreadable one falls
            // back to defaults instead of breaking zero-setup execution.
            if let Some(name) = config.ui.custom_theme.as_deref() {
                custom = load_custom_theme(name, theme_paths).ok().flatten();
            }
            if config.ui.line_numbers == Some(true) {
                line_numbers = true;
            }
        }
        Err(error) if explicit_theme.is_none() => {
            // Invalid configuration is reported but never blocks zero-setup
            // execution; explicit theme selections still fail loudly.
            eprintln!(
                "Failed to load configuration: {}",
                error.to_string().escape_debug()
            );
        }
        Err(error) => return Err(error),
    }
    let mut theme_choice = ThemeChoice::Auto;
    let mut explicit_builtin = false;
    if let Some(name) = theme_name.as_deref() {
        match name.parse() {
            Ok(choice) => {
                theme_choice = choice;
                // An explicit built-in selection discards any configured
                // custom theme, palette included.
                explicit_builtin = explicit_theme.is_some();
            }
            // Custom theme names must resolve: an explicitly named theme is
            // an error, while a configured one falls back to defaults.
            Err(_) => match load_custom_theme(name, theme_paths) {
                Ok(file) => custom = file,
                Err(error) if explicit_theme.is_some() => return Err(error),
                Err(_) => {}
            },
        }
    }
    let file = match cli.theme_file.as_deref() {
        Some(path) => Some(theme_file::ThemeFile::load(path)?),
        None if explicit_builtin => None,
        None => custom,
    };
    let colorfgbg = std::env::var("COLORFGBG").unwrap_or_default();
    let theme = match theme_choice {
        ThemeChoice::Auto => file
            .as_ref()
            .and_then(|file| file.theme)
            .unwrap_or_else(|| match colorfgbg.split(';').next_back() {
                Some("7" | "15") => Theme::Light,
                _ => Theme::Dark,
            }),
        ThemeChoice::Dark => Theme::Dark,
        ThemeChoice::Light => Theme::Light,
        ThemeChoice::Terminal => Theme::Terminal,
    };
    let term = std::env::var("TERM").unwrap_or_default();
    let colorterm = std::env::var("COLORTERM")
        .unwrap_or_default()
        .to_ascii_lowercase();
    let no_color = std::env::var_os("NO_COLOR").is_some_and(|value| !value.is_empty());
    let color_depth = match cli.color {
        ColorChoice::Never => ColorDepth::None,
        ColorChoice::Auto if no_color || !std::io::stdout().is_terminal() || term == "dumb" => {
            ColorDepth::None
        }
        _ if colorterm == "truecolor" || colorterm == "24bit" => ColorDepth::TrueColor,
        _ if term.contains("256color") => ColorDepth::Ansi256,
        _ => ColorDepth::Ansi16,
    };
    let palette = file
        .map(|file| file.palette(blad::Palette::for_theme(theme)))
        .transpose()?;
    let options = RenderOptions {
        theme,
        color_depth,
        plain: (cli.dump || !std::io::stdout().is_terminal())
            && !matches!(cli.color, ColorChoice::Always),
        math: cli.math,
        mermaid: cli.mermaid,
        mermaid_tree: cli.mermaid_tree,
        diagram_charset: cli.diagram_charset,
        strip_html: cli.strip_html,
        palette,
    };
    Ok((options, line_numbers))
}

/// Load a named custom theme using `theme_paths` (user XDG themes directory
/// first, then the system themes directory; R-023). Names that are not
/// single path components and themes missing from both directories are
/// errors; callers decide whether a configured theme may fall back to
/// defaults.
fn load_custom_theme(
    name: &str,
    theme_paths: &dyn Fn(&str) -> Vec<PathBuf>,
) -> std::io::Result<Option<theme_file::ThemeFile>> {
    let paths = theme_paths(name);
    if paths.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "invalid theme name '{}': expected auto, dark, light, terminal or a theme file name",
                name.escape_debug()
            ),
        ));
    }
    for path in &paths {
        match theme_file::ThemeFile::load(path) {
            Ok(file) => return Ok(Some(file)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::NotFound,
        format!(
            "unknown theme '{}'; searched {}",
            name.escape_debug(),
            paths
                .iter()
                .map(|path| path.display().to_string())
                .collect::<Vec<_>>()
                .join(", ")
        ),
    ))
}

#[cfg(feature = "sessions")]
#[derive(clap::Subcommand)]
pub enum Command {
    /// List recent skott sessions
    List {
        #[clap(long, default_value = "20")]
        limit: usize,
    },
    /// Read a session snapshot by ID, prefix or directory
    Session { session_id: String },
    /// Export a session to a combined markdown document
    Export {
        session_id: String,
        #[clap(long)]
        output: Option<PathBuf>,
    },
}

/// Report an I/O failure and exit with the contract's error code (1).
fn report_io(context: &str, result: std::io::Result<()>) {
    if let Err(error) = result.and_then(|()| std::io::stdout().flush()) {
        if error.kind() == std::io::ErrorKind::BrokenPipe {
            return;
        }
        eprintln!("Failed to {context}: {}", error.to_string().escape_debug());
        std::process::exit(1);
    }
}

/// Print an error to stderr and exit with the contract's error code (1).
///
/// Every failed lookup (missing file, unknown session, unreadable path) is an
/// error per the contract, not a soft success: callers of the CLI must be able
/// to distinguish them from a successful, empty result by the exit status.
fn fail(message: &str) -> ! {
    eprintln!("{message}");
    std::process::exit(1);
}

fn main() {
    blad::logging::init_logging();
    let mut cli = Cli::parse();
    #[cfg(feature = "sessions")]
    if cli.command.is_some() && !cli.files.is_empty() {
        fail("Files and session commands cannot be combined; use -- before command-like filenames");
    }
    #[cfg(feature = "sessions")]
    let has_command = cli.command.is_some();
    #[cfg(not(feature = "sessions"))]
    let has_command = false;
    if cli.files.is_empty() && !has_command {
        if std::io::stdin().is_terminal() {
            report_io(
                "print help",
                Cli::command().write_help(&mut std::io::stderr()),
            );
            std::process::exit(2);
        }
        cli.files.push(PathBuf::from("-"));
    }
    let (options, line_numbers) = render_options(&cli).unwrap_or_else(|error| {
        fail(&format!(
            "Failed to load theme: {}",
            error.to_string().escape_debug()
        ))
    });
    let line_numbers = cli.line_numbers || line_numbers;

    #[cfg(feature = "sessions")]
    if let Some(command) = &cli.command {
        report_io("read session", run_session_command(command, &cli, &options));
        return;
    }
    let syntax = cli.syntax.as_deref();
    let result = if cli.dump {
        display::dump_files_with_options(&cli.files, &options, syntax)
    } else {
        display::view_files_with_options(&cli.files, line_numbers, &options, syntax)
    };
    report_io("display document", result);
}

#[cfg(feature = "sessions")]
fn run_session_command(
    command: &Command,
    cli: &Cli,
    options: &RenderOptions,
) -> std::io::Result<()> {
    let log_dir = cli
        .log_dir
        .as_deref()
        .unwrap_or_else(|| std::path::Path::new(".skott/runs"));
    match command {
        Command::List { limit } => {
            let sessions = session::list_sessions(log_dir, *limit)?;
            if sessions.is_empty() {
                writeln!(
                    std::io::stdout().lock(),
                    "No sessions found in {}",
                    log_dir.display().to_string().escape_debug()
                )?;
                return Ok(());
            }
            display::list_sessions(&sessions)
        }
        Command::Session { session_id } => {
            let loaded = if std::path::Path::new(session_id).is_dir() {
                session::load_session_by_path(std::path::Path::new(session_id))
            } else {
                session::load_session(log_dir, session_id)
            }?;
            display::show_session_with_options(&loaded, options)
        }
        Command::Export { session_id, output } => {
            let loaded = session::load_session(log_dir, session_id)?;
            display::export_session(&loaded, output.as_deref())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Cli, render_options_in, xdg_config};
    use std::path::Path;

    fn cli_from(args: &[&str]) -> Cli {
        clap::Parser::try_parse_from(args).unwrap()
    }

    /// R-021/R-022/R-023: isolated user and system XDG roots drive theme
    /// resolution; absent configuration preserves defaults and an explicit
    /// CLI theme outranks any configured or custom theme. No invocation
    /// writes configuration files.
    #[test]
    fn xdg_theme_resolution_preserves_defaults_and_explicit_override() {
        use blad::{Color, Theme};

        let user = tempfile::tempdir().unwrap();
        let system = tempfile::tempdir().unwrap();
        let user_config = user.path().join("kvist").join("config.toml");
        let system_config = system.path().join("kvist").join("config.toml");
        let config_paths = [system_config.clone(), user_config.clone()];
        let theme_paths =
            |name: &str| xdg_config::theme_paths_in(name, Some(user.path()), system.path());

        // With no configuration anywhere, zero-setup execution succeeds and
        // keeps the built-in defaults (R-021).
        let cli = cli_from(&["blad"]);
        let (options, line_numbers) = render_options_in(&cli, &config_paths, &theme_paths).unwrap();
        assert_eq!(options.theme, Theme::Dark);
        assert_eq!(options.palette, None);
        assert!(!line_numbers);

        // A configured custom XDG theme (R-023) applies its palette, while
        // the configured [ui] preference is honored.
        let midnight = user
            .path()
            .join("kvist")
            .join("themes")
            .join("midnight.toml");
        std::fs::create_dir_all(midnight.parent().unwrap()).unwrap();
        std::fs::write(
            &midnight,
            "theme = \"terminal\"\n[palette]\nheading = \"#ff00aa\"\n",
        )
        .unwrap();
        std::fs::create_dir_all(user_config.parent().unwrap()).unwrap();
        std::fs::write(
            &user_config,
            "[ui]\ncustom_theme = \"midnight\"\nline_numbers = true\n",
        )
        .unwrap();
        let cli = cli_from(&["blad"]);
        let (options, line_numbers) = render_options_in(&cli, &config_paths, &theme_paths).unwrap();
        assert_eq!(options.theme, Theme::Terminal);
        let palette = options.palette.expect("custom theme palette");
        assert_eq!(palette.heading, Color::Rgb(0xff, 0x00, 0xaa));
        assert!(line_numbers);

        // An explicit CLI theme takes precedence: a built-in selection
        // discards the configured custom theme entirely.
        let cli = cli_from(&["blad", "--theme", "light"]);
        let (options, _) = render_options_in(&cli, &config_paths, &theme_paths).unwrap();
        assert_eq!(options.theme, Theme::Light);
        assert_eq!(options.palette, None);

        // An explicitly named custom theme resolves from the XDG themes
        // directories; an unknown name is an error.
        let cli = cli_from(&["blad", "--theme", "midnight"]);
        let (options, _) = render_options_in(&cli, &config_paths, &theme_paths).unwrap();
        assert_eq!(options.theme, Theme::Terminal);
        assert_eq!(
            options.palette.expect("custom palette").heading,
            Color::Rgb(0xff, 0x00, 0xaa)
        );
        let cli = cli_from(&["blad", "--theme", "nope"]);
        let error = render_options_in(&cli, &config_paths, &theme_paths).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::NotFound);

        // A configured [ui] theme selection (R-022) is applied even though it
        // names a built-in appearance: the configured custom theme supplies
        // only its palette roles, mirroring an explicit CLI appearance choice.
        std::fs::write(
            &user_config,
            "[ui]\ntheme = \"light\"\ncustom_theme = \"midnight\"\n",
        )
        .unwrap();
        let cli = cli_from(&["blad"]);
        let (options, _) = render_options_in(&cli, &config_paths, &theme_paths).unwrap();
        assert_eq!(options.theme, Theme::Light);
        assert_eq!(
            options.palette.expect("configured palette").heading,
            Color::Rgb(0xff, 0x00, 0xaa)
        );

        // Resolution never creates configuration files in either root.
        for path in [user.path(), system.path()].into_iter().flat_map(walk) {
            assert!(
                path.is_dir() || path == midnight || path == user_config,
                "unexpected write: {}",
                path.display()
            );
        }
        assert!(!system_config.exists());
    }

    fn walk(root: &Path) -> Vec<std::path::PathBuf> {
        let mut entries = vec![root.to_path_buf()];
        if let Ok(children) = std::fs::read_dir(root) {
            for child in children.flatten() {
                entries.extend(walk(&child.path()));
            }
        }
        entries
    }

    #[test]
    fn xdg_config_resolution_rules() {
        use super::xdg_config;

        let user = tempfile::tempdir().unwrap();
        let system = tempfile::tempdir().unwrap();
        let system_config = system.path().join("kvist/config.toml");
        let user_config = user.path().join("kvist/config.toml");
        let paths = || [system_config.clone(), user_config.clone()];
        std::fs::create_dir_all(system.path().join("kvist")).unwrap();
        std::fs::write(
            &system_config,
            "[ui]\nline_numbers = true\ncustom_theme = \"systemic\"\n",
        )
        .unwrap();

        // Absent user configuration preserves the system layer.
        let config = xdg_config::load_from(paths()).unwrap();
        assert_eq!(config.ui.line_numbers, Some(true));
        assert_eq!(config.ui.custom_theme.as_deref(), Some("systemic"));
        assert_eq!(config.ui.theme, None);

        // The user layer overrides matching fields only.
        std::fs::create_dir_all(user.path().join("kvist")).unwrap();
        std::fs::write(
            &user_config,
            "[ui]\ntheme = \"light\"\nline_numbers = false\n",
        )
        .unwrap();
        let config = xdg_config::load_from(paths()).unwrap();
        assert_eq!(config.ui.theme.as_deref(), Some("light"));
        assert_eq!(config.ui.line_numbers, Some(false));
        assert_eq!(config.ui.custom_theme.as_deref(), Some("systemic"));
    }
}
