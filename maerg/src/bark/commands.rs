use std::path::{Path, PathBuf};

use clap::{Subcommand, ValueEnum};
use serde_json::json;

use crate::{
    KvistError, Result,
    cli::{CommandOutput, TaskStatusArgument},
    context::{ProjectContext, current_dir},
    presentation, task_commands, task_queue,
};

use super::{
    SessionJournal, TaskRow, Theme, journal, render_recent_runs, render_tasks, runs, style, theme,
};

/// Commands shared by the shell and direct invocation.
#[derive(Debug, Subcommand)]
pub enum UtilityCommand {
    /// Select a component in the current shell, or report its directory.
    Cd {
        /// Component to select; omit or use `-` to return to project scope.
        #[arg(value_name = "COMPONENT_DIR")]
        component: Option<PathBuf>,
    },
    /// Leave the current Kvist shell.
    #[command(visible_alias = "quit")]
    Exit,
    /// List ready tasks (or filter the complete list).
    Tasks {
        /// Component to list; defaults to the current component or project.
        #[arg(value_name = "COMPONENT_DIR")]
        component: Option<PathBuf>,
        /// Include tasks that are not ready.
        #[arg(long)]
        all: bool,
        /// Filter by durable task status.
        #[arg(long, value_enum)]
        status: Option<TaskStatusArgument>,
    },
    /// Show recent agent runs with token totals and log paths.
    Last {
        #[arg(default_value_t = 10)]
        count: usize,
    },
    /// Show recent commands from local shell history.
    History {
        #[arg(default_value_t = 20)]
        count: usize,
    },
    /// Show the local session journal and the transcript location.
    Journal,
    /// Preview available themes or set the project preference.
    Theme {
        #[command(subcommand)]
        action: Option<ThemeAction>,
    },
    /// Show the Bark output format, or persist a new one.
    Format {
        #[command(subcommand)]
        action: Option<FormatAction>,
    },
    /// Show where to configure Kvist settings.
    Settings,
    /// Inspect task locks, or remove stale (non-live) locks.
    Locks {
        #[arg(value_enum, conflicts_with = "clean")]
        action: Option<LockAction>,
        /// Remove stale locks.
        #[arg(long)]
        clean: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum ThemeAction {
    /// Preview available themes.
    List,
    /// Persist a theme name or theme file path.
    Set {
        #[arg(value_name = "THEME")]
        value: String,
    },
}

#[derive(Debug, Subcommand)]
pub enum FormatAction {
    /// Show the current output format and YAML Markdown projection.
    Show,
    /// Persist an output format (`json`, `yaml`, or `markdown`).
    Set {
        #[arg(value_enum, value_name = "FORMAT")]
        format: crate::output_format::OutputFormat,
        /// Render multi-line string values as Markdown when YAML
        /// is selected (the default).
        #[arg(long, action = clap::ArgAction::SetTrue)]
        multiline: bool,
        /// Keep multi-line string values literal in YAML output.
        /// Wins over `--multiline` when both are given.
        #[arg(long, action = clap::ArgAction::SetTrue)]
        no_multiline: bool,
    },
}

#[derive(Debug, Clone, ValueEnum)]
pub enum LockAction {
    Clean,
}

pub(super) struct Focus {
    pub(super) component: Option<PathBuf>,
    pub(super) directory: PathBuf,
}

/// Resolves the same `cd` target for either shell and for a direct invocation.
pub(super) fn resolve_focus(project: &ProjectContext, component: Option<&Path>) -> Result<Focus> {
    let Some(component) = component.filter(|path| *path != Path::new("-")) else {
        return Ok(Focus {
            component: None,
            directory: project.project_dir.clone(),
        });
    };
    let component = project.resolve_component(Some(component))?;
    let inspection = crate::project_state::inspect_artifacts(&project.project_dir)?;
    if let Some(reason) = inspection.discovery_error {
        return Err(KvistError::TaskQueueUnavailable {
            path: project.project_dir.clone(),
            reason,
        });
    }
    if !inspection
        .components
        .iter()
        .any(|entry| entry.path == component)
    {
        return Err(KvistError::TaskComponentNotCurrent {
            hint: crate::context::component_not_found_hint(&component),
            component,
            state: "not discovered".into(),
        });
    }
    let directory = project.component_path(&component)?;
    Ok(Focus {
        component: Some(component),
        directory,
    })
}

pub(super) fn focus_response(focus: &Focus) -> serde_json::Value {
    json!({
        "status": "success", "command": "cd",
        "result": {
            "component": focus.component.as_deref().map(Path::to_string_lossy),
            "directory": focus.directory.to_string_lossy()
        }
    })
}

fn focus_output(focus: &Focus, structured: bool) -> CommandOutput {
    if structured {
        return CommandOutput::message(focus_response(focus).to_string());
    }
    let label = focus
        .component
        .as_deref()
        .map_or_else(|| "(project)".into(), |path| path.display().to_string());
    CommandOutput::message(format!("Component: {label}"))
}

pub(crate) fn execute(command: UtilityCommand, structured: bool) -> Result<CommandOutput> {
    match command {
        UtilityCommand::Exit if structured => Ok(CommandOutput::message(
            json!({"status": "success", "command": "exit"}).to_string(),
        )),
        UtilityCommand::Exit => Ok(CommandOutput::none()),
        UtilityCommand::Cd { component } => {
            let project = ProjectContext::resolve(None)?;
            resolve_focus(&project, component.as_deref())
                .map(|focus| focus_output(&focus, structured))
        }
        UtilityCommand::Tasks {
            component,
            all,
            status,
        } => list_tasks(component.as_deref(), all, status, structured),
        UtilityCommand::Last { count } => {
            let project = ProjectContext::resolve(None)?;
            let runs = runs::scan_recent_runs(&project.project_dir, count);
            Ok(output(
                structured,
                "last",
                render_recent_runs(Theme::plain(), &runs, &project.project_dir),
                json!({"runs": runs}),
            ))
        }
        UtilityCommand::History { count } => {
            let project = ProjectContext::resolve(None)?;
            let history = super::tui::storage::command_history(&current_dir()?)
                .map_err(|source| KvistError::Io {
                    operation: "read shell history",
                    path: project.project_dir.clone(),
                    source,
                })?
                .unwrap_or_else(|| {
                    SessionJournal::new(&project.project_dir)
                        .entries()
                        .into_iter()
                        .map(|entry| entry.command)
                        .collect()
                });
            let items: Vec<_> = history.iter().rev().take(count).collect();
            let mut text = format!("Editor history ({} most recent):\n", items.len());
            for (index, line) in items.iter().enumerate() {
                use std::fmt::Write;
                let _ = writeln!(text, "  {}. {}", index + 1, presentation::sanitize(line));
            }
            Ok(output(
                structured,
                "history",
                text,
                json!({"commands": items}),
            ))
        }
        UtilityCommand::Journal => {
            let project = ProjectContext::resolve(None)?;
            let entries = SessionJournal::new(&project.project_dir).entries();
            let transcript = current_dir()?.join(".kvist/transcript");
            let text = format!(
                "{}\n\nWorkspace transcript directory (when available): {}",
                journal::render_journal(Theme::plain(), &entries),
                transcript.display(),
            );
            Ok(output(
                structured,
                "journal",
                text,
                json!({"entries": entries, "transcript": transcript}),
            ))
        }
        UtilityCommand::Theme { action } => match action {
            Some(ThemeAction::Set { value }) => {
                let project = ProjectContext::resolve(None)?;
                let name = set_theme(&project.project_dir, &value)?.name();
                Ok(output(
                    structured,
                    "theme",
                    format!("Theme set to: {name}"),
                    json!({"theme": name}),
                ))
            }
            Some(ThemeAction::List) | None => {
                let project = ProjectContext::resolve(None)?;
                let current = Theme::resolve(&project.project_dir);
                let width = style::terminal_size().map_or(100, |(width, _)| width);
                let text = if structured {
                    String::new()
                } else {
                    theme::render_theme_overview(current, width)
                };
                Ok(output(
                    structured,
                    "theme",
                    text,
                    json!({
                        "current": current.name(),
                        "available": theme::registered().into_iter().map(|(name, _, _)| name).collect::<Vec<_>>(),
                    }),
                ))
            }
        },
        UtilityCommand::Format { action } => match action {
            Some(FormatAction::Set {
                format,
                multiline,
                no_multiline,
            }) => {
                let project = ProjectContext::resolve(None)?;
                let current = super::response::OutputPreference::load(&project.project_dir);
                let yaml_markdown_multiline = if no_multiline {
                    false
                } else if multiline {
                    true
                } else {
                    current.yaml_markdown_multiline
                };
                let preference = crate::model_settings::OutputPreference {
                    format,
                    yaml_markdown_multiline,
                };
                crate::model_settings::set_output_preference(
                    &project.project_dir,
                    crate::model_settings::OutputPreference {
                        format: current.format,
                        yaml_markdown_multiline: current.yaml_markdown_multiline,
                    },
                    preference,
                )?;
                Ok(output(
                    structured,
                    "format",
                    format!(
                        "Output format set to: {} (YAML multi-line Markdown: {})",
                        format.as_str(),
                        if yaml_markdown_multiline { "on" } else { "off" }
                    ),
                    json!({
                        "format": format.as_str(),
                        "yaml_markdown_multiline": yaml_markdown_multiline,
                    }),
                ))
            }
            Some(FormatAction::Show) | None => {
                let project = ProjectContext::resolve(None)?;
                let current = super::response::OutputPreference::load(&project.project_dir);
                Ok(output(
                    structured,
                    "format",
                    format!(
                        "Output format: {} (YAML multi-line Markdown: {})",
                        current.format.as_str(),
                        if current.yaml_markdown_multiline {
                            "on"
                        } else {
                            "off"
                        }
                    ),
                    json!({
                        "format": current.format.as_str(),
                        "yaml_markdown_multiline": current.yaml_markdown_multiline,
                    }),
                ))
            }
        },
        UtilityCommand::Settings => {
            let text = "Use `kvist theme`, `kvist format` and `kvist agent role` to inspect settings, or press F2 in the full-screen workspace.";
            Ok(output(
                structured,
                "settings",
                text.into(),
                json!({"message": text}),
            ))
        }
        UtilityCommand::Locks { action, clean } => {
            let clean = clean || action.is_some();
            if clean
                && !super::confirm("confirm locks clean (removes stale task lock files)? [y/N] ")
            {
                return Ok(output(
                    structured,
                    "locks",
                    "Operation cancelled.".into(),
                    json!({"cancelled": true}),
                ));
            }
            let entries = super::locks::scan();
            let cleaned = if clean {
                super::locks::clean_stale()
            } else {
                Vec::new()
            };
            let text = if entries.is_empty() {
                "No task locks.".into()
            } else {
                super::render_locks(Theme::plain(), &entries, &cleaned, clean)
            };
            let locks: Vec<_> = entries
                .iter()
                .map(|entry| {
                    json!({
                        "path": entry.path, "task": entry.task_id, "pid": entry.pid,
                        "live": entry.live, "age_secs": entry.age_secs
                    })
                })
                .collect();
            Ok(output(
                structured,
                "locks",
                text,
                json!({"locks": locks, "cleaned": cleaned}),
            ))
        }
    }
}

pub(super) fn set_theme(project_dir: &Path, value: &str) -> Result<Theme> {
    theme::load_user_theme_file();
    let mut value = value.to_owned();
    let selected = match theme::match_preference(&value) {
        theme::Preference::Dark => Theme::dark(),
        theme::Preference::Light => Theme::light(),
        theme::Preference::Named(id) => Theme::by_id(id),
        theme::Preference::Path(path) => {
            let path = path.canonicalize().map_err(|source| KvistError::Io {
                operation: "locate theme file",
                path,
                source,
            })?;
            let selected = Theme::by_id(theme::load_theme_file(&path)?);
            value = path
                .to_str()
                .ok_or_else(|| KvistError::ThemePreferenceInvalid {
                    value: path.display().to_string(),
                })?
                .to_owned();
            selected
        }
    };
    theme::save_preference(project_dir, &value)?;
    Ok(selected)
}

fn list_tasks(
    component: Option<&Path>,
    all: bool,
    status: Option<TaskStatusArgument>,
    structured: bool,
) -> Result<CommandOutput> {
    let project = ProjectContext::resolve(None)?;
    let inspection = crate::project_state::inspect_artifacts(&project.project_dir)?;
    let directories = crate::context::task_directories(&inspection)?;
    let ready_only = !all && status.is_none();
    let status = status.map(Into::into);
    let component = if component.is_none() && current_dir()? == project.project_dir {
        directories
            .contains_key(Path::new("."))
            .then(|| PathBuf::from("."))
    } else {
        Some(project.resolve_component(component)?)
    };
    if let Some(component) = component {
        let directory =
            directories
                .get(&component)
                .ok_or_else(|| KvistError::TaskComponentNotCurrent {
                    hint: crate::context::component_not_found_hint(&component),
                    component: component.clone(),
                    state: "not discovered".into(),
                })?;
        let (text, data) = task_listing(&component, directory, ready_only, status)?;
        return Ok(output(structured, "tasks", text, data));
    }
    let mut texts = Vec::new();
    let mut listings = Vec::new();
    for (component, directory) in directories {
        let (text, data) = task_listing(&component, &directory, ready_only, status)?;
        texts.push(text);
        listings.push(data);
    }
    let text = if texts.is_empty() {
        "No components with task queues.".into()
    } else {
        texts.join("\n\n")
    };
    Ok(output(
        structured,
        "tasks",
        text,
        json!({"components": listings}),
    ))
}

fn task_listing(
    component: &Path,
    directory: &Path,
    ready_only: bool,
    status: Option<task_queue::TaskStatus>,
) -> Result<(String, serde_json::Value)> {
    let queue = task_commands::read_queue(directory)?;
    let tasks = &queue.tasks;
    let component = component.display().to_string();
    let visible = task_queue::current_phases(tasks);
    let total = visible.len();
    // The ready list is the dispatchable list: the same predicate
    // `status` and the drain use, so a row numbered here is a task
    // `kvist task run` would actually start. Held or
    // checkpoint-blocked dependency-ready tasks are listed only
    // with `--all`.
    let context = task_commands::TaskContext {
        project_dir: directory
            .ancestors()
            .find(|ancestor| ancestor.join("kvist.toml").is_file())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| directory.to_path_buf()),
        component_dir: directory.to_path_buf(),
        component_path: component.clone().into(),
    };
    let run = task_commands::inspect_run(&context, &queue, true);
    let ready_ids = task_commands::dispatchable_task_ids(&context, &queue, &run);
    let rows: Vec<_> = visible
        .into_iter()
        .filter(|task| {
            if ready_only {
                ready_ids.iter().any(|id| id == task.public_id())
            } else {
                status.is_none_or(|status| task.status == status)
            }
        })
        .map(|task| TaskRow {
            id: task.public_id().to_owned(),
            status: task.status,
            kind: task.kind,
            title: task.title.clone(),
            blocked_reason: task.blocked_reason.clone(),
            next: super::next_command_for(task, tasks, &component),
        })
        .collect();
    let next_ready = ready_ids.first().map(String::as_str);
    let text = render_tasks(
        Theme::plain(),
        &component,
        &rows,
        next_ready,
        total,
        ready_only,
    );
    Ok((
        text,
        json!({
            "component": component, "total": total, "ready_only": ready_only,
            "next_ready": next_ready, "tasks": rows
        }),
    ))
}

fn output(structured: bool, command: &str, text: String, data: serde_json::Value) -> CommandOutput {
    if structured {
        CommandOutput::message(
            json!({"status": "success", "command": command, "result": data}).to_string(),
        )
    } else {
        CommandOutput::message(text)
    }
}
