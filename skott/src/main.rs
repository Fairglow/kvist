//! Process entry point for the `skott` binary.
//!
//! Logging initialisation, configuration resolution, and dispatch to the
//! interactive terminal UI. All logic lives in the `skott` library;
//! this binary only wires the CLI to it and maps failures to exit codes.

use std::path::Path;
use std::process::ExitCode;

use clap::Parser;
use skott::{
    Cli, Error, RunLimits, ToolProfile, config::Config, init_logging, project_review, tui,
    tui::Overrides,
};

fn main() -> ExitCode {
    init_logging();
    match run() {
        Ok(code) => code,
        Err(error) => {
            eprintln!("{}", error.describe());
            ExitCode::from(error.exit_code())
        }
    }
}

fn run() -> skott::Result<ExitCode> {
    let cli = Cli::parse();
    if cli.vendor {
        let project = cli.cwd.clone().unwrap_or(std::env::current_dir()?);
        let cancellation = sav::CancellationToken::new();
        if !cli.check {
            eprintln!(
                "Explicit host Rust native-cache provisioning for `{}`. {} Cargo may read host configuration; no model, toolchain installation, or automatic replay.",
                skott::error::terminal_text(&project.to_string_lossy()),
                if cli.offline {
                    "Using Cargo's existing cache only (--offline --locked)."
                } else {
                    "Cargo may acquire locked dependencies from configured package sources (--locked)."
                },
            );
        }
        let report =
            skott::dependencies::run(&project, cli.check, cli.offline, cli.force, &cancellation)?;
        println!("{report}");
        return Ok(ExitCode::SUCCESS);
    }
    if cli.init_config {
        let project = cli.cwd.clone().unwrap_or(std::env::current_dir()?);
        let destination = cli
            .config
            .clone()
            .unwrap_or_else(|| project.join("skott.toml"));
        skott::config_init::create(
            &destination,
            &project,
            cli.model.as_deref(),
            cli.registry.as_deref(),
        )?;
        println!(
            "Created `{}` without overwriting existing files.",
            skott::error::terminal_text(&destination.to_string_lossy())
        );
        if cli.model.is_some() {
            println!(
                "References the selected shared native profile; workspace defaults to the launch directory. Use --config PATH if this is not your project or user config."
            );
        } else {
            println!(
                "Next: run `skott --setup`, then edit default_provider to match your native profiles, or fill in the commented [[models]] example. This starter is not yet a configured model."
            );
        }
        return Ok(ExitCode::SUCCESS);
    }
    if let Some(path) = cli.attach.as_deref() {
        skott::inspection::inspect(
            path,
            cli.follow,
            cli.control.as_deref(),
            cli.cancel_run,
            cli.guide.as_deref(),
        )?;
        return Ok(ExitCode::SUCCESS);
    }

    if cli.setup {
        let registry = cli
            .registry
            .clone()
            .or_else(sav::registry::default_registry_path)
            .ok_or_else(|| Error::Config {
                path: None,
                reason: "cannot resolve registry; set HOME or --registry".into(),
            })?;
        let cwd = cli.cwd.clone().unwrap_or(std::env::current_dir()?);
        let profile = sav::run_registry_setup(
            &mut std::io::BufReader::new(std::io::stdin().lock()),
            &mut std::io::stdout().lock(),
            &cwd,
            &registry,
            sav::SetupOptions {
                force: cli.force,
                ..Default::default()
            },
        )?;
        if matches!(&profile.profile.backend, sav::registry::Backend::ExternalAgent(agent)
            if agent.provider == sav::registry::ExternalProvider::Copilot)
        {
            println!(
                "The Copilot profile is available in the agent picker. Host execution defaults to prompt mode (add --acp to opt in to ACP) and uses Copilot's own sign-in. Galla needs a [hosted_acp.copilot] runtime pin and a provider-owned inference socket. The relay is built in; a Copilot subscription connector is not yet included."
            );
        }
        return Ok(ExitCode::SUCCESS);
    }

    // Resolve the configuration once so both `--config` and `--list-models`
    // share the same discovery rules and error messages.
    let config_path = skott::resolve_config_path(cli.config.clone())
        .map_err(|reason| Error::Config { path: None, reason })?;

    // Listing configured models is a read-only, non-interactive command.
    if cli.list_models {
        return list_models(&config_path, cli.registry.as_deref())
            .map_err(|reason| Error::Config { path: None, reason });
    }

    // Project document review is a standalone command that operates on
    // governed paths without requiring model configuration.
    if cli.project_review {
        let project_dir = match cli.cwd.clone() {
            Some(dir) => dir,
            None => std::env::current_dir().map_err(|e| Error::Io {
                operation: "resolve current directory".to_string(),
                path: None,
                source: e,
            })?,
        };

        println!("Project document review for: {}", project_dir.display());
        println!("Governed documents:");
        for doc in project_review::GOVERNED_DOCUMENTS {
            println!("  - {}", doc);
        }
        println!("ADR directory: {}", project_review::ADRS_DIR);
        println!();

        let documents = project_review::discover_governed_documents(&project_dir)?;
        println!("Discovered {} governed document(s):", documents.len());
        for doc in &documents {
            let status = if doc.exists { "exists" } else { "missing" };
            println!("  - {} ({})", doc.path, status);
        }
        println!();

        let statuses = project_review::list_acceptance_status(&project_dir, &documents)?;
        println!("Acceptance status:");
        for (path, status) in &statuses {
            match status {
                project_review::AcceptanceStatus::Accepted { receipt_id } => {
                    println!("  - {}: accepted ({})", path, receipt_id);
                }
                project_review::AcceptanceStatus::Pending => {
                    println!("  - {}: pending", path);
                }
                project_review::AcceptanceStatus::OptedOut { reason } => {
                    println!("  - {}: opted out ({})", path, reason);
                }
            }
        }
        println!();

        // Accept all existing governed documents.
        let existing_docs: Vec<_> = documents.iter().filter(|d| d.exists).cloned().collect();
        if !existing_docs.is_empty() {
            let receipt = project_review::accept_project_documents(
                &project_dir,
                &existing_docs,
                "project document review",
                None,
            )?;
            println!(
                "Accepted {} document(s) with receipt: {}",
                existing_docs.len(),
                receipt.id
            );
        } else {
            println!("No existing governed documents to accept.");
        }

        return Ok(ExitCode::SUCCESS);
    }

    let config = Config::load_with_registry(&config_path, cli.registry.as_deref())?;

    let effort = match &cli.effort {
        Some(value) => Some(
            skott::parse_effort(value).map_err(|_| Error::InvalidEffort {
                value: value.clone(),
            })?,
        ),
        None => None,
    };
    let profile = match &cli.profile {
        Some(name) => Some(ToolProfile::from_id(name).ok_or_else(|| {
            Error::Config { path:None, reason:format!(
                "unknown tool profile `{name}`; expected generic, python, rust, javascript, go, or c"
            ) }
        })?),
        None => None,
    };

    // The UI theme: the `--theme` flag overrides the configuration's `theme`
    // key. Unknown names fail here with the accepted list, so a typo in the
    // flag is caught before the terminal takes over. Looks in the themes
    // directory next to the resolved configuration file first, so a custom
    // theme there is selectable by name like a built-in.
    let themes_dir = skott::tui::theme_files::themes_dir_for_config(&config_path);
    let theme = match &cli.theme {
        Some(name) => Some(
            skott::tui::theme_files::load(name, themes_dir.as_deref())
                .map_err(|reason| Error::Config { path: None, reason })?,
        ),
        None => None,
    };

    let overrides = Overrides {
        model: cli.model.clone(),
        effort,
        cwd: cli.cwd.clone(),
        profile,
        log_dir: cli.log_dir.clone(),
        context_limit: cli.context_limit,
        response_reserve: cli.response_reserve,
        disable_generation_loop_detection: cli.disable_generation_loop_detection,
        no_logs: cli.no_logs,
        config_path: Some(config_path.clone()),
        allow_host_execution: cli.allow_host_execution,
        acp: cli.acp,
        max_results: cli.max_results,
        max_turns: cli.max_turns,
        prompt: cli.prompt.clone(),
        limits: RunLimits {
            wall_time: cli.max_run_secs.map(std::time::Duration::from_secs),
            max_tokens: cli.max_run_tokens,
            response_reserve: cli.response_reserve.unwrap_or(1024),
        },
        theme,
    };
    if let Some(profile) = cli
        .model
        .as_deref()
        .and_then(|id| config.shared_profile(id))
        && matches!(
            profile.profile.backend,
            sav::registry::Backend::ExternalAgent(_)
        )
        && config.external_session_id(Some(&profile.name)).is_none()
    {
        if cli.acp {
            return Err(Error::Config {
                path: None,
                reason: "selected external profile has no ACP session support".into(),
            });
        }
        return skott::external::run_profile(
            profile,
            &overrides,
            &config.working_directory,
            cli.headless,
        );
    }
    if cli.headless {
        let summary =
            skott::headless::run_with_controls(config, overrides, cli.json, cli.allow_control)?;
        if let Some(failure) = &summary.failure {
            eprintln!("{}", skott::error::terminal_text(failure));
        }
        Ok(ExitCode::from(if summary.success() {
            0
        } else if summary.cancelled {
            130
        } else {
            1
        }))
    } else {
        Ok(tui::run_with_controls(config, overrides, cli.allow_control))
    }
}

fn list_models(
    config_path: &Path,
    registry: Option<&Path>,
) -> std::result::Result<ExitCode, String> {
    let config =
        Config::load_with_registry(config_path, registry).map_err(|error| error.describe())?;

    println!("configured models:");
    if config.selection_ids().next().is_none() {
        println!("  (none)");
    } else {
        for model in &config.models {
            let marker = if model.is_default { "*" } else { " " };
            let id = format!("{marker}{}", skott::error::terminal_text(&model.id));
            println!(
                "  {:<12} {:<12} {}  {}  (deadline {}s)",
                id,
                match model.provider {
                    skott::ModelProvider::LlamaServer => "llama-server",
                    skott::ModelProvider::Ollama => "ollama",
                },
                skott::error::terminal_text(&model.base_url),
                skott::error::terminal_text(&model.model),
                model.deadline_secs
            );
        }
    }
    for (id, profile) in &config.external_acp {
        println!(
            "  {:<12} external-acp {}",
            skott::error::terminal_text(id),
            skott::error::terminal_text(&profile.executable.to_string_lossy())
        );
    }
    for profile in config.shared_profiles.values() {
        if let sav::registry::Backend::ExternalAgent(agent) = &profile.profile.backend {
            let scope = if config.hosted_acp.contains_key(agent.provider.as_str()) {
                "Galla: built-in relay, requires provider socket; --allow-host-execution: direct"
            } else if config.external_session_id(Some(&profile.name)).is_some() {
                "Galla requires a runtime pin and provider socket; explicit host execution available"
            } else {
                "explicit host execution only"
            };
            println!(
                "  {:<12} external-agent {}  {}  {} ({scope})",
                skott::error::terminal_text(&profile.name),
                agent.provider.as_str(),
                skott::error::terminal_text(&agent.executable),
                skott::error::terminal_text(agent.model.as_deref().unwrap_or("(provider default)")),
            );
        }
    }
    let default_label = match (config.default_model(), config.external_session_id(None)) {
        (Some(model), _) => format!("{} ({}'s default model)", model.id, config.default_provider),
        (None, Some(id)) => format!("{id} (sole selectable agent)"),
        (None, None) => format!(
            "(none — {} has no is_default model)",
            config.default_provider
        ),
    };
    println!(
        "\ndefault provider: {}\nfall-back model: {}",
        config.default_provider,
        skott::error::terminal_text(&default_label)
    );
    Ok(ExitCode::SUCCESS)
}
