//! The terminal UI: setup, event loop, and teardown.

pub mod app;
mod diagnostics;
mod render;
mod startup;
pub mod theme;

pub(crate) use render::panel_top_edge;
pub use render::{render_in, render_observed_in};
pub use theme::file as theme_files;
pub use theme::{THEME_NAMES, Theme};

use std::io::IsTerminal;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::{Arc, mpsc};
use std::time::Duration;

use crossterm::event::{
    self, DisableMouseCapture, EnableMouseCapture, Event as CrosstermEvent, KeyEventKind,
    MouseButton, MouseEventKind,
};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode, size,
};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use sav::ReasoningEffort;

use self::app::{App, KeyAction};
use self::diagnostics::Diagnostics;
use self::startup::Job;
use crate::config::Config;
use crate::error::{Error, Result};
use crate::executor::SandboxExecutor;
use crate::host::HostExecutor;
use crate::run::{self, start_configured};
use crate::session::{AgentSession, Recorder, Skott, ToolExecutor};
use crate::session_transcript::SessionTranscript;
use crate::tools::ToolRegistry;

/// User-selected overrides applied over a loaded configuration.
#[derive(Clone)]
pub struct Overrides {
    /// The model id to select for this session.
    pub model: Option<String>,
    /// The thinking effort to select for this session.
    pub effort: Option<ReasoningEffort>,
    /// The working directory to select for this session.
    pub cwd: Option<PathBuf>,
    /// The language tool profile to select for this session.
    pub profile: Option<crate::tools::ToolProfile>,
    /// Directory for the session journal + transcript. `None` means the
    /// default (`.skott/runs` under the working directory).
    pub log_dir: Option<PathBuf>,
    /// Serving context override. `None` uses model configuration or discovery.
    pub context_limit: Option<usize>,
    /// Generation reserve override; absence uses model configuration/default.
    pub response_reserve: Option<u32>,
    /// Explicit intentional-output exception; tool protection and limits remain.
    pub disable_generation_loop_detection: bool,
    /// Disable durable session logging entirely.
    pub no_logs: bool,
    /// The resolved configuration path, shown in the help overlay.
    pub config_path: Option<PathBuf>,
    /// When true, the agent runs its commands on the host (no sandbox). Off by
    /// default: the agent is confined to the sandbox, multi-turn, and needs no
    /// acknowledgement.
    pub allow_host_execution: bool,
    /// Use ACP for shared Copilot and Gemini in explicit host scope.
    pub acp: bool,
    /// Optional successful result count for this invocation.
    pub max_results: Option<u32>,
    /// Optional native unattended turn allowance.
    pub max_turns: Option<u32>,
    /// A prefilled prompt that is auto-started when the session begins.
    pub prompt: Option<String>,
    /// Shared prompt and provider response limits.
    pub limits: crate::session::RunLimits,
    /// The UI theme, resolved from the `--theme` flag over the configuration's
    /// `theme` key. `None` falls back to the configured (or default dark)
    /// theme.
    pub theme: Option<Theme>,
    /// An explicit settings file location overriding the per-user default
    /// (`--settings`). `None` uses the per-user store. The override exists
    /// for scenarios that need an isolated or relocated store (unattended
    /// runs, tests); the default remains per user across projects and
    /// working directories.
    pub settings_path: Option<PathBuf>,
}

/// Runs the interactive UI to completion and returns the process exit code.
pub fn run(config: Config, overrides: Overrides) -> ExitCode {
    run_with_controls(config, overrides, false)
}

/// Runs interactively with optional private operator-only IPC controls.
///
/// Owns the process terminal until it returns, routing stderr diagnostics to
/// the on-screen transcript. Do not run it alongside another terminal UI.
pub fn run_with_controls(
    config: Config,
    mut overrides: Overrides,
    allow_control: bool,
) -> ExitCode {
    if overrides.max_turns == Some(0) || overrides.max_results == Some(0) {
        blad::diagnostic!("turn and result limits must be positive");
        return ExitCode::from(2);
    }
    if allow_control && (overrides.no_logs || overrides.allow_host_execution) {
        blad::diagnostic!(
            "private controls require sandboxed execution and durable private logging"
        );
        return ExitCode::from(2);
    }
    if !std::io::stdin().is_terminal() {
        blad::diagnostic!(
            "{}",
            Error::NotInteractive {
                reason: "standard input is not a terminal".to_owned()
            }
            .describe()
        );
        return ExitCode::from(2);
    }

    if let Some(id) = overrides.model.as_deref()
        && !config.selection_ids().any(|available| available == id)
    {
        let available = config.selection_ids().map(str::to_owned).collect();
        blad::diagnostic!(
            "{}",
            Error::ModelNotFound {
                requested: id.to_owned(),
                available
            }
            .describe()
        );
        return ExitCode::from(2);
    }
    if let Err(error) = overrides.limits.validate() {
        blad::diagnostic!("{}", error.describe());
        return ExitCode::from(Error::from(error).exit_code());
    }

    let effort = overrides.effort.unwrap_or(config.default_thinking_effort);
    let working_directory = match crate::config::resolve_working_directory(
        overrides
            .cwd
            .as_deref()
            .unwrap_or(&config.working_directory),
    ) {
        Ok(path) => path,
        Err(error) => {
            blad::diagnostic!("{}", error.describe());
            return ExitCode::from(error.exit_code());
        }
    };
    if allow_control {
        match crate::headless::control_log_directory(
            overrides.log_dir.as_deref(),
            &working_directory,
        ) {
            Ok(path) => overrides.log_dir = Some(path),
            Err(error) => {
                blad::diagnostic!("{}", error.describe());
                return ExitCode::from(error.exit_code());
            }
        }
    }

    // Resolve the session-transcript directory once so both the worker and the
    // history overlay read and write the same location.
    let log_dir = overrides.log_dir.clone().unwrap_or_else(|| {
        working_directory
            .clone()
            .join(crate::session_log::DEFAULT_LOG_DIR)
    });

    let result_budget = overrides
        .max_results
        .map(|n| Arc::new(run::ResultBudget::new(n)));

    // Load the retained per-user settings once, so startup precedence is
    // explicit CLI override, then retained settings, then configuration
    // defaults, then built-in defaults. The store is per user: settings are
    // retained across projects, working directories, and invocations. A
    // missing or unreadable store leaves the defaults in place (never fatal):
    // broken settings can never block a run.
    let retained = match overrides
        .settings_path
        .clone()
        .or_else(crate::settings::Settings::path)
    {
        Some(path) => match crate::settings::Settings::load(&path) {
            Ok(retained) => retained,
            Err(error) => {
                blad::diagnostic!("{}", crate::error::terminal_text(&error.describe()));
                crate::settings::Settings::default()
            }
        },
        None => crate::settings::Settings::default(),
    };
    let (width, height) = size().unwrap_or((100, 30));
    let model_ids: Vec<String> = config.selection_ids().map(str::to_owned).collect();
    let themes_dir = overrides
        .config_path
        .as_deref()
        .and_then(theme_files::themes_dir_for_config)
        .or_else(theme_files::bundled_themes_dir);
    // The theme precedence: the --theme flag, then the retained per-user
    // setting (resolved through the themes directory so a custom theme is
    // selectable by name), then the configuration's theme key.
    let theme = overrides
        .theme
        .clone()
        .or_else(|| {
            retained
                .theme
                .as_deref()
                .and_then(|name| theme_files::load(name, themes_dir.as_deref()).ok())
        })
        .unwrap_or_else(|| config.theme.clone());
    let mut app = App::new(
        &model_ids,
        overrides.model.as_deref(),
        effort,
        overrides.config_path.clone(),
        width,
        height,
        theme,
    );
    // Restore the retained per-user presentation settings (show/hide state of
    // reasoning and tool output) and the last selected model, for everything
    // no explicit invocation override set.
    app.restore_settings(&retained);
    // The per-agent thinking effort: with no explicit --effort, the retained
    // preference for the selected agent applies automatically.
    if overrides.effort.is_none() {
        app.apply_retained_effort();
    }
    app.set_theme_catalog(themes_dir);
    // An explicit settings location (--settings) overrides the per-user
    // default store, so persistence follows the chosen location.
    if let Some(path) = overrides.settings_path.clone() {
        app.set_settings_path(path);
    }
    app.model_discovery_pending = overrides.model.is_none();
    // Point the history overlay at the same directory the worker logs to, so
    // "Session history" lists the transcripts this run contributes to.
    app.set_log_dir(log_dir);
    app.execution_scope = if overrides.allow_host_execution {
        crate::session_log::ExecutionScope::HostUnconfined
    } else {
        crate::session_log::ExecutionScope::SandboxedWorkspace
    };
    // Prefill and auto-start a caller-supplied prompt (for example one produced
    // by `kvist prompt`). The startup dispatch in `run_ui` sends the staged
    // text to the worker before the interactive loop begins.
    if let Some(prompt) = overrides.prompt.clone() {
        app.stage_initial_prompt(prompt);
    }

    if overrides.allow_host_execution {
        app.push_event(crate::session::Event::Note(
            "HOST UNCONFINED: tools run with host privileges".into(),
        ));
    }
    let builder = SessionBuilder {
        config,
        overrides,
        working_directory,
        result_budget,
        allow_control,
        native_tools: None,
    };
    let mut diagnostics = match Diagnostics::start() {
        Ok(diagnostics) => diagnostics,
        Err(error) => {
            let error = crate::error::io_error("capture interactive diagnostics", None, error);
            blad::diagnostic!("{}", error.describe());
            return ExitCode::from(error.exit_code());
        }
    };
    let result = Discovery::start(&builder)
        .and_then(|discovery| ui_loop(app, discovery, builder, &diagnostics));
    let restored = diagnostics
        .restore()
        .map_err(|error| crate::error::io_error("restore interactive diagnostics", None, error));
    if let Err(error) = &restored {
        diagnostics.report_error(&error.describe());
    }
    match result {
        Ok(()) if restored.is_err() => ExitCode::FAILURE,
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            diagnostics.report_error(&error.describe());
            ExitCode::from(error.exit_code())
        }
    }
}

/// Starts a session worker for `model` with `effort` on a background bootstrap
/// thread. Dropping its owner cancels discovery and joins the bootstrap.
fn spawn_bootstrap(
    builder: &SessionBuilder,
    model_id: &str,
    effort: ReasoningEffort,
) -> Result<Bootstrap> {
    let builder = builder.clone();
    let model_id = model_id.to_owned();
    let requested = model_id.clone();
    let job = Job::spawn("agent-bootstrap", move |token| {
        builder.start(&requested, effort, token)
    })?;
    Ok(Bootstrap {
        job,
        model_id,
        effort,
    })
}

struct Bootstrap {
    job: Job<Worker>,
    model_id: String,
    effort: ReasoningEffort,
}

struct Discovery {
    model: Option<Job<crate::config::Select>>,
    tools: Option<Job<NativeTools>>,
}

impl Discovery {
    fn start(builder: &SessionBuilder) -> Result<Self> {
        let model_config = builder.config.clone();
        let explicit = builder.overrides.model.clone();
        let tools = if !model_config.models.is_empty()
            && model_config
                .external_session_id(explicit.as_deref())
                .is_none()
        {
            let builder = builder.clone();
            Some(Job::spawn("toolchain-discovery", move |token| {
                builder.prepare_native_tools(token)
            })?)
        } else {
            None
        };
        let model = Job::spawn("model-discovery", move |token| {
            if let Some(id) = model_config.external_session_id(explicit.as_deref()) {
                return Ok(crate::config::Select::Explicit(id.into()));
            }
            let active = if explicit.is_some() {
                std::collections::BTreeMap::new()
            } else {
                crate::config::probe_active_models_cancellable(&model_config, token)
            };
            crate::executor::check_cancelled(token)?;
            Ok(crate::config::select_active_model(
                &model_config,
                explicit.as_deref(),
                &active,
            ))
        })?;
        Ok(Self {
            model: Some(model),
            tools,
        })
    }

    fn cancel(&self) {
        if let Some(job) = &self.tools {
            job.cancel();
        }
        if let Some(job) = &self.model {
            job.cancel();
        }
    }
}

fn apply_selection(app: &mut App, selection: crate::config::Select) {
    app.model_discovery_pending = false;
    if app.model.is_some() {
        return;
    }
    let (id, state) = match selection {
        crate::config::Select::Explicit(id) => (Some(id), "selected"),
        crate::config::Select::Active { model_id, .. } => (Some(model_id), "already active"),
        crate::config::Select::Single { model_id } => (Some(model_id), "selected"),
        crate::config::Select::Default { model_id, .. } => (Some(model_id), "default"),
        crate::config::Select::NeedsSelection => (None, "press Tab to choose"),
    };
    let label = id.as_deref().unwrap_or("none");
    app.push_event(crate::session::Event::Note(format!(
        "Model: {label} ({state})"
    )));
    app.model = id;
    // A discovered selection restores the agent's retained per-agent effort
    // preference automatically, and persists the selection per user.
    app.apply_retained_effort();
    app.persist_settings();
}

/// Builds session workers for the selected model and effort. Each worker owns
/// its transport, conversation, context window, and durable log; switching the
/// model or the effort starts a fresh worker (the model's conversation context
/// restarts, which the UI announces). Cloned wholesale into the bootstrap
/// thread that starts the worker off the UI critical path.
#[derive(Clone)]
struct SessionBuilder {
    config: Config,
    overrides: Overrides,
    working_directory: PathBuf,
    allow_control: bool,
    result_budget: Option<Arc<run::ResultBudget>>,
    native_tools: Option<NativeTools>,
}

#[derive(Clone)]
struct NativeTools {
    executor: Arc<dyn ToolExecutor>,
    definitions: Vec<sav::ToolDefinition>,
    resource_notes: Vec<String>,
    startup_notes: Vec<String>,
}

/// One live session worker: the model loop thread plus its channels.
struct Worker {
    // Close both channels before the joining handle is dropped.
    prompt_tx: crate::run::PromptSender,
    rx: mpsc::Receiver<crate::session::Event>,
    handle: run::SessionHandle,
    model_id: String,
    effort: ReasoningEffort,
    notes: Vec<String>,
    control_path: Option<PathBuf>,
}

impl SessionBuilder {
    fn prepare_native_tools(&self, token: &sav::CancellationToken) -> Result<NativeTools> {
        let registry = if self.overrides.allow_host_execution {
            ToolRegistry::resolve(
                self.config.tool_policy.clone(),
                &self.config.tool_profiles,
                &crate::toolchain::HostProbe,
                self.overrides.profile,
            )?
            .with_host_unconfined()
        } else {
            ToolRegistry::resolve_for_workspace_cancellable(
                self.config.tool_policy.clone(),
                &self.config.tool_profiles,
                &crate::toolchain::HostProbe,
                self.overrides.profile,
                &self.working_directory,
                token,
            )?
        };
        crate::executor::check_cancelled(token)?;
        let resource_notes = registry.diagnostics().to_vec();
        let mut startup_notes = vec![format!("Toolchains: {}", registry.profiles().join(", "))];
        if let Some(rust) = registry.rust_environment() {
            startup_notes.push(rust.short_diagnostic());
        } else if !resource_notes.is_empty() {
            startup_notes.push("Rust unavailable (auto; not advertised)".into());
        }
        let definitions = registry.tool_definitions();
        let executor: Arc<dyn ToolExecutor> = if self.overrides.allow_host_execution {
            Arc::new(HostExecutor::new(registry, self.working_directory.clone()))
        } else {
            Arc::new(SandboxExecutor::new(
                registry,
                self.config.sandbox.clone(),
                self.working_directory.clone(),
            ))
        };
        Ok(NativeTools {
            executor,
            definitions,
            resource_notes,
            startup_notes,
        })
    }

    /// Starts a session worker for `model` with `effort`.
    fn start(
        &self,
        id: &str,
        effort: ReasoningEffort,
        token: &sav::CancellationToken,
    ) -> Result<Worker> {
        crate::executor::check_cancelled(token)?;
        let overrides = &self.overrides;
        if self.config.external_session_id(Some(id)).is_some() {
            if self.allow_control {
                return Err(Error::Control {
                    reason: "external agents do not support the native guidance socket".into(),
                });
            }
            let agent = crate::external::Session::new(id, &self.config, overrides, effort)?;
            let transport = agent.transport();
            let (handle, rx, prompt_tx) = run::start_external(agent, self.result_budget.clone())?;
            return Ok(Worker {
                handle,
                rx,
                prompt_tx,
                model_id: id.into(),
                effort,
                notes: vec![format!(
                    "External agent ({transport}): live guidance is unavailable"
                )],
                control_path: None,
            });
        }
        let model = self.config.model(id).ok_or_else(|| Error::ModelNotFound {
            requested: id.into(),
            available: self.config.selection_ids().map(str::to_owned).collect(),
        })?;
        let budgets = model.resolve_budgets_cancellable(
            overrides.context_limit,
            overrides.response_reserve,
            overrides.limits,
            token,
        )?;
        crate::executor::check_cancelled(token)?;
        let tools = if let Some(tools) = &self.native_tools {
            tools.clone()
        } else {
            self.prepare_native_tools(token)?
        };
        let mut notes = if self.native_tools.is_some() {
            Vec::new()
        } else {
            tools.startup_notes
        };
        let transport = model.transport()?;
        // Derive the retry policy from the model's own settings so a turn that
        // is generation-bound recovers from transient failures with back-off.
        let retry = model.retry_policy();
        let session = AgentSession::new(
            model.clone(),
            effort,
            tools.definitions,
            if overrides.allow_host_execution {
                run::host_system_prompt(
                    &self.working_directory.to_string_lossy(),
                    &self.working_directory,
                )
            } else {
                run::system_prompt(&self.config.tool_policy.write_root)
            },
        );
        let context = budgets.context();
        let mut recorder = if overrides.no_logs {
            None
        } else {
            let dir = overrides.log_dir.clone().unwrap_or_else(|| {
                self.working_directory
                    .join(crate::session_log::DEFAULT_LOG_DIR)
            });
            Some(Box::new(
                SessionTranscript::open(&dir, format!("skott-{}", model.id), Some(&model.id))
                    .map_err(|source| {
                        crate::error::io_error(
                            "open private session log directory",
                            Some(&dir.to_string_lossy()),
                            source,
                        )
                    })?
                    .with_metadata(crate::session_log::SessionMetadata {
                        execution_scope: if overrides.allow_host_execution {
                            crate::session_log::ExecutionScope::HostUnconfined
                        } else {
                            crate::session_log::ExecutionScope::SandboxedWorkspace
                        },
                        working_directory: self.working_directory.clone(),
                        write_root: self.config.tool_policy.write_root.clone(),
                        policy_identity: self.config.tool_policy.identity(),
                        context_limit: budgets.context_limit,
                        context_source: budgets.context_source.into(),
                        response_reserve: budgets.limits.response_reserve,
                        response_source: budgets.response_source.into(),
                        max_run_tokens: overrides.limits.max_tokens,
                        max_run_secs: overrides.limits.wall_time.map(|time| time.as_secs()),
                    }),
            ) as Box<dyn Recorder>)
        };
        if let Some(log) = recorder.as_mut() {
            for note in &tools.resource_notes {
                log.notice(note)?;
            }
        }
        crate::executor::check_cancelled(token)?;
        let (handle, rx, prompt_tx) = start_configured(
            session,
            transport,
            tools.executor,
            context,
            recorder,
            Skott::with_retry(overrides.max_turns, retry)
                .with_generation_loop_detection(!overrides.disable_generation_loop_detection)
                .with_limits(budgets.limits)?,
            crate::session::ControlMailbox::default(),
            self.result_budget.clone(),
        )?;
        let control_path = if self.allow_control {
            let path = handle.enable_controls()?;
            run::validate_control_path(&path, &self.working_directory)?;
            Some(path)
        } else {
            None
        };
        notes.push(format!(
            "Context: {} tokens ({}); output: {} ({})",
            budgets.context_limit,
            budgets.context_source,
            budgets.limits.response_reserve,
            budgets.response_source,
        ));
        Ok(Worker {
            handle,
            rx,
            prompt_tx,
            model_id: model.id.clone(),
            effort,
            notes,
            control_path,
        })
    }
}

pub(crate) struct TerminalRestore(pub(crate) bool);

impl TerminalRestore {
    pub(crate) fn restore(&mut self) -> std::io::Result<()> {
        self.0 = false;
        let raw = disable_raw_mode();
        let screen = execute!(
            std::io::stdout(),
            LeaveAlternateScreen,
            DisableMouseCapture,
            crossterm::cursor::Show
        );
        raw.and(screen)
    }
}

impl Drop for TerminalRestore {
    fn drop(&mut self) {
        if self.0
            && let Err(error) = self.restore()
        {
            tracing::error!(%error, "terminal restoration failed");
        }
    }
}

fn ui_loop(
    mut app: App,
    mut discovery: Discovery,
    mut builder: SessionBuilder,
    diagnostics: &Diagnostics,
) -> Result<()> {
    enable_raw_mode()?;
    let mut terminal_restore = TerminalRestore(true);
    let mut stdout = std::io::stdout();
    execute!(stdout, EnterAlternateScreen, EnableMouseCapture)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;
    let mut worker: Option<Worker> = None;
    let mut bootstrap: Option<Bootstrap> = None;

    let result = run_ui(
        &mut terminal,
        &mut app,
        &mut discovery,
        &mut builder,
        &mut worker,
        &mut bootstrap,
        diagnostics,
    );

    discovery.cancel();
    if let Some(job) = &bootstrap {
        job.job.cancel();
    }
    if let Some(current) = &worker {
        current.handle.shutdown();
    }
    let restore = terminal_restore.restore();
    if let Err(error) = &restore {
        tracing::error!(%error, "terminal restoration failed");
    }
    result.and(restore.map_err(Error::from))?;
    if let Some(budget) = &builder.result_budget
        && let Some(answer) = budget.take_final()?
    {
        use std::io::Write;
        writeln!(
            std::io::stdout().lock(),
            "{}",
            crate::error::terminal_text(&answer)
        )?;
    }
    Ok(())
}

fn run_ui<M: std::io::Write>(
    terminal: &mut Terminal<CrosstermBackend<M>>,
    app: &mut App,
    discovery: &mut Discovery,
    builder: &mut SessionBuilder,
    worker: &mut Option<Worker>,
    bootstrap: &mut Option<Bootstrap>,
    diagnostics: &Diagnostics,
) -> Result<()> {
    // A prompt held while the session worker is starting (or being replaced
    // after a model/effort change or a new session); dispatched to the worker
    // as soon as it is installed, so a prompt never waits on the UI.
    let mut pending_submit = std::collections::VecDeque::new();
    let mut start_requested = true;
    // Automatic prompt replay: when a bootstrap (model load/switch) fails and a
    // prompt is held for it, the bootstrap is retried (up to this many times) so
    // the prompt is dispatched to a fresh worker once the model becomes ready —
    // the prompt is NOT lost and needs no manual resubmit. The model selection
    // is unchanged: a load/switch is retried, not a different model chosen.
    let mut replay_attempts: u32 = 0;
    const MAX_PROMPT_REPLAYS: u32 = 3;

    // Dispatch any prefilled, auto-started prompt (for example one supplied by
    // `kvist prompt`) through the same hold/send path, and clear the input so
    // the same text cannot be submitted again.
    if let Some(text) = app.take_pending_prompt() {
        app.editor.clear();
        pending_submit.push_back(text);
    }

    loop {
        diagnostics.display_pending(app);
        terminal.draw(|frame| render::render(frame, app))?;

        if let Some(result) = discovery.model.as_ref().and_then(Job::poll) {
            discovery.model = None;
            match result {
                Ok(selection) => apply_selection(app, selection),
                Err(error) => {
                    app.model_discovery_pending = false;
                    app.push_event(crate::session::Event::Failed(error.describe()));
                }
            }
            if app.model.is_none() {
                start_requested = !pending_submit.is_empty();
                app.status = "choose a model (Tab)".into();
            }
        }
        if let Some(result) = discovery.tools.as_ref().and_then(Job::poll) {
            discovery.tools = None;
            match result {
                Ok(tools) => {
                    for note in &tools.startup_notes {
                        app.push_event(crate::session::Event::Note(note.clone()));
                    }
                    builder.native_tools = Some(tools);
                }
                Err(error) => {
                    if builder
                        .config
                        .external_session_id(app.model.as_deref())
                        .is_some()
                    {
                        app.push_event(crate::session::Event::Note(error.describe()));
                    } else {
                        app.push_event(crate::session::Event::Failed(error.describe()));
                    }
                }
            }
        }
        if start_requested
            && worker.is_none()
            && bootstrap.is_none()
            && let Some(model) = app.model.as_deref()
            && (discovery.tools.is_none()
                || builder.config.external_session_id(Some(model)).is_some())
        {
            *bootstrap = Some(spawn_bootstrap(builder, model, app.effort)?);
            start_requested = false;
        }

        // Emit any staged OSC 52 clipboard escape before drawing, so the write
        // goes through this loop's stdout handle and the buffer is flushed each
        // iteration. Copying is a terminal-side convenience, so a failure here is
        // reported but never aborts the run.
        if let Err(error) = crate::tui::app::emit_pending_osc_52(app) {
            blad::diagnostic!("copy: {error}");
        }

        // Drain loop events without blocking.
        if let Some(current) = worker.as_ref() {
            app.pump(&current.rx)?;
            for event in current.handle.take_terminal_events()? {
                app.push_event(event);
            }
        }
        if app.should_quit
            || builder
                .result_budget
                .as_ref()
                .map(|limit| limit.exhausted())
                .transpose()?
                .unwrap_or(false)
        {
            // Persist the final settings state before leaving, so the next
            // invocation of Skott — in any project or working directory —
            // restores everything the user selected during this run.
            app.persist_settings();
            break;
        }

        // Install a finished session worker (initial start, a model/effort
        // change, or a new session) and dispatch any prompt held for it. A
        // failed bootstrap is reported, not fatal: the app stays usable, and the
        // next submit or new session starts a fresh bootstrap.
        if worker.is_none()
            && let Some(result) = bootstrap
                .as_ref()
                .and_then(|bootstrap| bootstrap.job.poll())
        {
            match result {
                Ok(new_worker) => {
                    *bootstrap = None;
                    if app.model.as_deref() != Some(&new_worker.model_id)
                        || app.effort != new_worker.effort
                    {
                        new_worker.handle.shutdown();
                        start_requested = true;
                        continue;
                    }
                    for note in &new_worker.notes {
                        app.push_event(crate::session::Event::Note(note.clone()));
                    }
                    if let Some(path) = &new_worker.control_path {
                        // Operator presentation only: never pass this capability
                        // through the runtime event sink or durable recorder.
                        app.push_event(crate::session::Event::Note(format!(
                            "private control socket: {}",
                            path.display(),
                        )));
                    }
                    app.reset_stats();
                    *worker = Some(new_worker);
                    if let Some(current) = worker.as_ref() {
                        for text in pending_submit.drain(..) {
                            if let Err(error) = current.prompt_tx.send(text.clone()) {
                                app.editor.insert_str(text);
                                app.push_event(crate::session::Event::Note(error.describe()));
                            }
                        }
                    }
                    replay_attempts = 0;
                    app.status = "ready".into();
                }
                Err(error) => {
                    // A failed bootstrap is reported, not fatal: the app stays
                    // usable. When a prompt is held for the failed worker, the
                    // bootstrap is replayed (up to a few attempts)
                    // so the prompt is dispatched to a fresh worker once the
                    // model becomes ready — the prompt is NOT lost and does not
                    // need a manual resubmit. The model selection is unchanged
                    // (a load/switch is retried, not a different model chosen).
                    *bootstrap = None;
                    app.push_event(crate::session::Event::Failed(error.describe()));
                    if !pending_submit.is_empty() {
                        if replay_attempts < MAX_PROMPT_REPLAYS {
                            replay_attempts += 1;
                            app.push_event(crate::session::Event::Note(format!(
                                "the model did not become ready in time; replaying the prompt \
                                     (attempt {replay_attempts}/{MAX_PROMPT_REPLAYS}) — the \
                                     prompt is dispatched once the model is ready"
                            )));
                            start_requested = true;
                        } else {
                            app.push_event(crate::session::Event::Note(
                                "the model did not become ready in time; the prompt is kept — \
                                 press Ctrl+Enter to replay it"
                                    .to_owned(),
                            ));
                        }
                    }
                }
            }
        }
        startup::update_status(
            app,
            worker.is_some(),
            bootstrap.is_some(),
            discovery.model.is_some() || discovery.tools.is_some(),
        );

        if event::poll(Duration::from_millis(30))? {
            match event::read()? {
                CrosstermEvent::Resize(width, height) => app.resize(width, height),
                CrosstermEvent::Key(key) if key.kind == KeyEventKind::Press => {
                    match app.on_key(key) {
                        KeyAction::Submit => {
                            if !pending_submit.is_empty() {
                                replay_attempts = 0;
                                start_requested = true;
                            }
                            let text = app.take_pending_prompt();
                            if let Some(text) = text {
                                replay_attempts = 0;
                                if let Some(current) = worker.as_ref() {
                                    let same_selection = app.model.as_deref()
                                        == Some(&current.model_id)
                                        && app.effort == current.effort;
                                    let receipt = if same_selection {
                                        current.prompt_tx.send(text.clone())
                                    } else {
                                        current.prompt_tx.steer(text.clone())
                                    };
                                    match receipt {
                                        Ok(receipt) => {
                                            if receipt.kind == crate::SubmissionKind::Guidance {
                                                app.status =
                                                    format!("guidance #{} accepted", receipt.id.0);
                                            }
                                            continue;
                                        }
                                        Err(error)
                                            if same_selection
                                                || current.handle.controls().is_active() =>
                                        {
                                            app.editor.insert_str(text);
                                            app.push_event(crate::session::Event::Note(
                                                error.describe(),
                                            ));
                                            continue;
                                        }
                                        // Idle work with an explicit changed selection
                                        // starts on the selected model, not the former one.
                                        Err(_) => {}
                                    }
                                }
                                if let Some(old) = worker.take() {
                                    old.handle.shutdown();
                                }
                                if bootstrap.as_ref().is_some_and(|current| {
                                    app.model.as_deref() != Some(&current.model_id)
                                        || app.effort != current.effort
                                }) {
                                    *bootstrap = None;
                                }
                                let pending_bytes: usize =
                                    pending_submit.iter().map(String::len).sum();
                                if pending_submit.len() >= 32
                                    || pending_bytes.saturating_add(text.len()) > 1024 * 1024
                                {
                                    app.editor.insert_str(text);
                                    app.push_event(crate::session::Event::Note(
                                        "pending startup queue is full; submission retained in the editor".into(),
                                    ));
                                    continue;
                                }
                                pending_submit.push_back(text);
                                start_requested = true;
                            }
                        }
                        KeyAction::Cancel => {
                            if let Some(current) = worker.as_ref() {
                                current.handle.cancel();
                            }
                            if bootstrap.is_some() || !pending_submit.is_empty() {
                                *bootstrap = None;
                                pending_submit.clear();
                                start_requested = false;
                                app.status = "cancelled".into();
                            }
                        }
                        KeyAction::NewSession => {
                            // A new session needs a selected model; deferred
                            // (no model) sessions just note that.
                            if app.model.is_none() {
                                app.push_event(crate::session::Event::Note(
                                    "no model selected — press Tab to choose one before \
                                         starting a new session"
                                        .to_owned(),
                                ));
                                continue;
                            }
                            // Replace whatever is live (a running turn is
                            // cancelled with the old worker) and start a fresh
                            // session for the selected model and effort.
                            if let Some(old) = worker.take() {
                                old.handle.shutdown();
                            }
                            *bootstrap = None;
                            pending_submit.clear();
                            replay_attempts = 0;
                            // Retain the current settings for the fresh
                            // session: every setting survives across
                            // attempts, prompts, and sessions.
                            app.persist_settings();
                            start_requested = true;
                        }
                        KeyAction::Quit => {
                            app.should_quit = true;
                        }
                        KeyAction::Idle => {}
                    }
                }
                CrosstermEvent::Key(_) => {}
                CrosstermEvent::Mouse(mouse) if mouse.kind == MouseEventKind::ScrollUp => {
                    app.scroll_up(3);
                }
                CrosstermEvent::Mouse(mouse) if mouse.kind == MouseEventKind::ScrollDown => {
                    app.scroll_down(3);
                }
                // A double-click on a transcript region toggles its
                // expand/collapse (display-only). Crossterm reports no built-in
                // double-click, so two left-button presses at the same position
                // within a short interval are read as one; the app records each
                // press and toggles on the second at the same spot.
                CrosstermEvent::Mouse(mouse)
                    if mouse.kind == MouseEventKind::Down(MouseButton::Left) =>
                {
                    app.handle_transcript_press(mouse.row, mouse.column);
                }
                _ => {}
            }
        }

        if app.should_quit {
            break;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn startup_working_directory_rejects_missing_and_regular_paths() {
        let dir = tempfile::tempdir().expect("directory");
        let regular = dir.path().join("file");
        std::fs::write(&regular, b"not a directory").expect("file");
        for path in [dir.path().join("missing"), regular] {
            assert!(crate::config::resolve_working_directory(&path).is_err());
        }
    }

    #[test]
    fn startup_working_directory_canonicalizes_relative_and_link_paths() {
        let current = std::env::current_dir().expect("current directory");
        assert_eq!(
            crate::config::resolve_working_directory(std::path::Path::new(".")).expect("relative"),
            current.canonicalize().expect("canonical")
        );
        let dir = tempfile::tempdir().expect("directory");
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&current, &link).expect("link");
        assert_eq!(
            crate::config::resolve_working_directory(&link).expect("linked directory"),
            current.canonicalize().expect("canonical")
        );
    }
}
