//! Terminal-free sandboxed workspace execution. This is not the maerg broker.

use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;

use sav::{CancellationToken, ReasoningEffort};
use serde::Serialize;
use serde_json::json;

use crate::config::Config;
use crate::error::{Error, Result, io_error};
use crate::executor::SandboxExecutor;
use crate::session::{AgentSession, Event, EventSink, RunSummary, Skott};
use crate::session_transcript::SessionTranscript;
use crate::tools::ToolRegistry;
use crate::tui::Overrides;

struct Output {
    writer: std::io::Stdout,
    sequence: u64,
}

struct OutputSink {
    output: Mutex<Output>,
    json: bool,
}

impl OutputSink {
    fn emit<T: Serialize>(&self, event: &T) -> Result<()> {
        let mut output = self.output.lock().map_err(|_| Error::Recording {
            reason: "output lock poisoned".into(),
        })?;
        output.sequence += 1;
        let envelope = json!({"schema_version":1, "sequence":output.sequence, "event":event});
        serde_json::to_writer(&mut output.writer, &envelope).map_err(|error| Error::Recording {
            reason: format!("write event stream: {error}"),
        })?;
        output.writer.write_all(b"\n")?;
        output.writer.flush()?;
        Ok(())
    }
}

impl EventSink for OutputSink {
    fn send(&self, event: Event) -> Result<()> {
        if self.json {
            self.emit(&event)
        } else {
            let text = match event {
                Event::Note(text) | Event::Failed(text) => {
                    Some(crate::operational::printable(&text))
                }
                Event::ToolFailure {
                    description,
                    failure,
                    ..
                } => Some(crate::operational::failure_text(&description, &failure)),
                Event::PromptEnd { reason, .. } => Some(crate::operational::stop_text(reason).1),
                _ => None,
            };
            if let Some(text) = text {
                blad::presentation::write_stderr(format_args!("{text}"))?;
            }
            Ok(())
        }
    }
}

pub(crate) fn state_directory() -> Result<PathBuf> {
    let base = if let Some(state) = std::env::var_os("XDG_STATE_HOME") {
        PathBuf::from(state)
    } else if let Some(home) = std::env::var_os("HOME") {
        PathBuf::from(home).join(".local/state")
    } else {
        return Err(Error::Config {
            path: None,
            reason: "headless logging needs --log-dir, XDG_STATE_HOME or HOME".into(),
        });
    };
    if !base.is_absolute() {
        return Err(Error::Config {
            path: None,
            reason: "headless state directory must be absolute".into(),
        });
    }
    Ok(base.join("skott/runs"))
}

fn log_scope(log_dir: &Path, workdir: &Path) -> Result<PathBuf> {
    let absolute = if log_dir.is_absolute() {
        log_dir.to_owned()
    } else {
        std::env::current_dir()?.join(log_dir)
    };
    if absolute
        .components()
        .any(|component| matches!(component, Component::ParentDir | Component::CurDir))
    {
        return Err(Error::Config {
            path: None,
            reason: "log path must be canonical and contain no . or ..".into(),
        });
    }

    if absolute.starts_with(workdir) {
        return Err(Error::Config {
            path: None,
            reason: "headless logs must be outside the sandbox writable workspace".into(),
        });
    }
    Ok(absolute)
}

pub(crate) fn control_log_directory(log_dir: Option<&Path>, workdir: &Path) -> Result<PathBuf> {
    let directory = workspace_state_directory(log_dir, workdir)?;
    let mut ancestor = directory.as_path();
    while !ancestor.exists() {
        ancestor = ancestor.parent().ok_or_else(|| Error::Control {
            reason: "cannot resolve private control log location".into(),
        })?;
    }
    if ancestor.canonicalize()?.starts_with(workdir) {
        return Err(Error::Control {
            reason: "control logging must be outside the sandbox writable workspace".into(),
        });
    }
    Ok(directory)
}

pub(crate) fn workspace_state_directory(log_dir: Option<&Path>, workdir: &Path) -> Result<PathBuf> {
    log_scope(
        &match log_dir {
            Some(path) => path.to_owned(),
            None => state_directory()?,
        },
        workdir,
    )
}

/// Resolves the thinking effort for one headless run: the explicit override,
/// then the retained per-agent preference from the settings store (the
/// explicit `--settings` location when supplied, else the per-user store, so
/// selecting the same agent again retains its preferred effort), then the
/// configuration default. The store is per user and shared across projects and
/// working directories; a missing or unreadable store leaves the fall-through
/// in place (never fatal).
fn retained_effort(
    settings_path: Option<&Path>,
    model_id: Option<&str>,
    overrides_effort: Option<ReasoningEffort>,
    config_default: ReasoningEffort,
) -> ReasoningEffort {
    if let Some(effort) = overrides_effort {
        return effort;
    }
    if let Some(id) = model_id
        && let Some(path) = settings_path
            .map(PathBuf::from)
            .or_else(crate::settings::Settings::path)
        && let Ok(retained) = crate::settings::Settings::load(&path)
        && let Some(effort) = retained.effort_for(id)
    {
        return effort;
    }
    config_default
}

/// Executes one prompt with mandatory private recording and explicit execution scope.
///
/// JSON writes ordered version-one NDJSON; plain mode writes only a successful
/// final answer. Startup failures use diagnostics rather than success events.
pub fn run(config: Config, overrides: Overrides, json_output: bool) -> Result<RunSummary> {
    run_with_controls(config, overrides, json_output, false)
}

/// Runs headlessly with an explicitly enabled private operator control socket.
/// The capability is printed only to stderr and removed when execution ends.
pub fn run_with_controls(
    config: Config,
    overrides: Overrides,
    json_output: bool,
    allow_control: bool,
) -> Result<RunSummary> {
    if (allow_control && overrides.allow_host_execution)
        || overrides.no_logs
        || overrides.max_turns == Some(0)
        || overrides.max_results == Some(0)
    {
        return Err(Error::Config {
            path: None,
            reason:
                "headless execution requires recording, positive limits and sandboxed private controls"
                    .into(),
        });
    }
    overrides.limits.validate()?;
    let prompt = overrides.prompt.as_deref().ok_or_else(|| Error::Config {
        path: None,
        reason: "headless execution requires a prompt".into(),
    })?;
    if prompt.trim().is_empty() || prompt.len() > 64 * 1024 {
        return Err(Error::Config {
            path: None,
            reason: "prompt must be nonblank and at most 64 KiB".into(),
        });
    }
    if let Some(id) = config.external_session_id(overrides.model.as_deref()) {
        if allow_control {
            return Err(Error::Control {
                reason:
                    "external agents do not support the native guidance socket; cancel with Ctrl-C"
                        .into(),
            });
        }
        let effort = retained_effort(
            overrides.settings_path.as_deref(),
            Some(id),
            overrides.effort,
            config.default_thinking_effort,
        );
        let agent = crate::external::Session::new(id, &config, &overrides, effort)?;
        let sink = OutputSink {
            output: Mutex::new(Output {
                writer: std::io::stdout(),
                sequence: 0,
            }),
            json: json_output,
        };
        if json_output {
            sink.emit(&json!({"type":"run_start","data":{
                "model":id,"execution_scope":if overrides.allow_host_execution {
                    "host_unconfined"
                } else { "sandboxed_workspace" }, "canonical_evidence":false,
                "transport":agent.transport(),
            }}))?;
        }
        if overrides.allow_host_execution {
            blad::diagnostic!("HOST UNCONFINED: agent runs with host privileges");
        }
        sav::install_handler();
        let result = agent.run(prompt, &CancellationToken::new(), &sink);
        let summary = match &result {
            Ok(summary) => summary.clone(),
            Err(error) => RunSummary {
                failure: Some(error.describe()),
                stop_reason: Some(crate::session::StopReason::Failed),
                ..RunSummary::default()
            },
        };
        if let Some(message) = &summary.answer {
            sink.send(Event::Finished {
                message: message.clone(),
            })?;
        } else if let Some(reason) = &summary.failure {
            sink.send(Event::Failed(reason.clone()))?;
        }
        present_summary(&sink, &summary)?;
        return result;
    }
    let workdir = crate::config::resolve_working_directory(
        overrides
            .cwd
            .as_deref()
            .unwrap_or(&config.working_directory),
    )?;
    let logs = if allow_control {
        control_log_directory(overrides.log_dir.as_deref(), &workdir)?
    } else {
        log_scope(
            &match &overrides.log_dir {
                Some(path) => path.clone(),
                None => state_directory()?,
            },
            &workdir,
        )?
    };
    // Batch selection is pinned to explicit/configured defaults, never mutable
    // provider loading state. Active-model preference belongs to the terminal.
    let active = std::collections::BTreeMap::new();
    let selection =
        crate::config::select_active_model(&config, overrides.model.as_deref(), &active);
    let model_id = match &selection {
        crate::config::Select::Explicit(id) => id.clone(),
        crate::config::Select::Active {
            model_id, reason, ..
        } => {
            blad::diagnostic!("{}", crate::error::terminal_text(reason));
            model_id.clone()
        }
        crate::config::Select::Single { model_id } => model_id.clone(),
        crate::config::Select::Default {
            model_id, reason, ..
        } => {
            blad::diagnostic!("{}", crate::error::terminal_text(reason));
            model_id.clone()
        }
        // No active match and no single default model to fall back to: headless
        // cannot ask the user, so it fails fast before provider inference with
        // an actionable diagnostic.
        crate::config::Select::NeedsSelection => {
            let default_models: Vec<String> = config
                .default_provider_models()
                .iter()
                .map(|model| model.id.clone())
                .collect();
            let active_note: Vec<String> = active
                .iter()
                .map(|(base_url, loaded)| format!("`{loaded}` at {base_url}"))
                .collect();
            let mut reason = format!(
                "no active model and no unambiguous default to fall back to: {} configured \
                 model(s) for provider `{}` ({})",
                default_models.len(),
                config.default_provider,
                default_models.join(", ")
            );
            if !active_note.is_empty() {
                reason.push_str(&format!(
                    "; active provider model(s) found: {} — add a [[models]] entry for one",
                    active_note.join(", ")
                ));
            }
            reason.push_str(
                "; pass --model <id> to choose one, or mark one of the default provider's \
                 [[models]] with is_default = true",
            );
            return Err(Error::Config { path: None, reason });
        }
    };
    let model = config
        .model(&model_id)
        .ok_or_else(|| Error::ModelNotFound {
            requested: model_id,
            available: config.selection_ids().map(str::to_owned).collect(),
        })?;
    let budgets = model.resolve_budgets(
        overrides.context_limit,
        overrides.response_reserve,
        overrides.limits,
    )?;
    let budget_note = format!(
        "model budget: {} context tokens ({}), {} output tokens ({})",
        budgets.context_limit,
        budgets.context_source,
        budgets.limits.response_reserve,
        budgets.response_source
    );
    let transport = model.transport()?;
    let host = overrides.allow_host_execution;
    let registry = if host {
        ToolRegistry::resolve(
            config.tool_policy.clone(),
            &config.tool_profiles,
            &crate::toolchain::HostProbe,
            overrides.profile,
        )?
        .with_host_unconfined()
    } else {
        ToolRegistry::resolve_for_workspace(
            config.tool_policy.clone(),
            &config.tool_profiles,
            &crate::toolchain::HostProbe,
            overrides.profile,
            &workdir,
        )?
    };
    let resource_notes = registry.diagnostics().to_vec();
    let definitions = registry.tool_definitions();
    let scope = if host {
        blad::diagnostic!("HOST UNCONFINED: tools run with host privileges");
        crate::session_log::ExecutionScope::HostUnconfined
    } else {
        crate::session_log::ExecutionScope::SandboxedWorkspace
    };
    let executor: std::sync::Arc<dyn crate::session::ToolExecutor> = if host {
        std::sync::Arc::new(crate::host::HostExecutor::new(registry, workdir.clone()))
    } else {
        std::sync::Arc::new(SandboxExecutor::new(
            registry,
            config.sandbox.clone(),
            workdir.clone(),
        ))
    };
    let mut log = SessionTranscript::open(&logs, format!("skott-{}", model.id), Some(&model.id))
        .map_err(|source| {
            io_error(
                "open private headless journal",
                Some(&logs.to_string_lossy()),
                source,
            )
        })?
        .with_metadata(crate::session_log::SessionMetadata {
            execution_scope: scope,
            working_directory: workdir.clone(),
            write_root: config.tool_policy.write_root.clone(),
            policy_identity: config.tool_policy.identity(),
            context_limit: budgets.context_limit,
            context_source: budgets.context_source.into(),
            response_reserve: budgets.limits.response_reserve,
            response_source: budgets.response_source.into(),
            max_run_tokens: overrides.limits.max_tokens,
            max_run_secs: overrides.limits.wall_time.map(|time| time.as_secs()),
        });
    let mut session = AgentSession::new(
        model.clone(),
        retained_effort(
            overrides.settings_path.as_deref(),
            Some(&model.id),
            overrides.effort,
            config.default_thinking_effort,
        ),
        definitions,
        if host {
            crate::run::host_system_prompt(&workdir.to_string_lossy(), &workdir)
        } else {
            crate::run::system_prompt(&config.tool_policy.write_root)
        },
    );
    for note in &resource_notes {
        crate::session::Recorder::notice(&mut log, note)?;
        blad::diagnostic!("{}", crate::error::terminal_text(note));
    }
    crate::session::Recorder::on_prompt(&mut log, prompt)?;
    session.begin_task(prompt);
    let mut context = budgets.context();
    let sink = OutputSink {
        output: Mutex::new(Output {
            writer: std::io::stdout(),
            sequence: 0,
        }),
        json: json_output,
    };
    if json_output {
        sink.emit(&json!({"type":"run_start", "data":{
            "execution_scope":scope, "canonical_evidence":false,
            "working_directory":workdir, "policy_identity":config.tool_policy.identity(),
            "model":model.id, "context_limit":context.limit_tokens(),
            "context_source":budgets.context_source,
            "response_reserve":budgets.limits.response_reserve,
            "response_source":budgets.response_source,
            "max_run_tokens":overrides.limits.max_tokens,
            "max_run_secs":overrides.limits.wall_time.map(|time| time.as_secs()),
            "max_turns":overrides.max_turns,
        }}))?;
    }
    sink.send(Event::Note(budget_note))?;
    for note in resource_notes {
        if json_output {
            sink.send(Event::Note(note))?;
        }
    }
    sav::install_handler();
    let cancellation = CancellationToken::new();
    let controls = crate::ControlMailbox::default();
    let control_server = if allow_control {
        let server = sav::observation::bind_runtime_controls(&controls, &cancellation)?;
        crate::run::validate_control_path(server.path(), &workdir)?;
        blad::diagnostic!("private control socket: {}", server.path().display());
        Some(server)
    } else {
        None
    };
    let result = Skott::with_retry(overrides.max_turns, model.retry_policy())
        .with_generation_loop_detection(!overrides.disable_generation_loop_detection)
        .with_limits(budgets.limits)?
        .run_controlled(
            &mut session,
            &transport,
            &executor,
            &sink,
            &cancellation,
            &mut context,
            Some(&mut log),
            &controls,
        );
    controls.shutdown();
    drop(control_server);
    let summary = match &result {
        Ok(summary) => summary.clone(),
        Err(error) => {
            sink.send(Event::Failed(error.describe()))?;
            let mut summary = log
                .terminal_summary()
                .cloned()
                .unwrap_or_else(|| RunSummary {
                    failure: Some(error.describe()),
                    stop_reason: Some(match error {
                        Error::RunBudget { resource, .. } => {
                            crate::session::StopReason::Limit(*resource)
                        }
                        Error::ContextBudget { .. } => crate::session::StopReason::Limit(
                            crate::session::BudgetResource::Context,
                        ),
                        Error::Cancelled => crate::session::StopReason::Cancelled,
                        _ => crate::session::StopReason::Failed,
                    }),
                    ..RunSummary::default()
                });
            summary.failure = Some(error.describe());
            summary
        }
    };
    present_summary(&sink, &summary)?;
    result
}

fn present_summary(sink: &OutputSink, summary: &RunSummary) -> Result<()> {
    if sink.json {
        let mut value = serde_json::to_value(summary).map_err(|error| Error::Recording {
            reason: error.to_string(),
        })?;
        value["disposition"] = json!(summary.disposition());
        sink.emit(&json!({"type":"run_summary", "data":value}))?;
    } else if summary.success()
        && let Some(answer) = &summary.answer
    {
        blad::presentation::write_stdout(answer, crate::markdown::OUTCOME_MARKDOWN_FIELDS)?;
    }
    Ok(())
}
