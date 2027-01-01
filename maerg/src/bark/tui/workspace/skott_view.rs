use std::io;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crossterm::event::KeyEvent;
use ratatui::{Frame, layout::Rect, style::Style, widgets::Paragraph};
use sav::runtime::{GuidanceId, GuidanceNotice, GuidanceState, ProgressTelemetry, TokenAccounting};
use serde_json::Value;
use skott::session::Event;
use skott::tui::app::{App, KeyAction};

use super::{ActivePane, Workspace};
use crate::workspace_feed::Reader;

pub(super) fn idle_app() -> App {
    let mut app = App::new(
        &[],
        None,
        sav::ReasoningEffort::Medium,
        None,
        80,
        24,
        skott::tui::Theme::dark(),
    );
    // The embedded view never touches the real per-user settings store
    // silently; the embedding host persists explicitly when it wants to.
    app.settings_path = None;
    app.execution_scope = skott::session_log::ExecutionScope::SandboxedWorkspace;
    app
}

pub(super) struct TaskView {
    pub app: App,
    pub shown: bool,
    pub feed: Option<Reader>,
    control: Option<PathBuf>,
    control_id: u64,
    stats: Option<TaskStats>,
    decision_stage: Option<String>,
    pub(super) model_active: bool,
    pub(super) sessions: Vec<String>,
}

struct TaskStats {
    id: String,
    component: Option<String>,
    started: Instant,
    turns: u64,
    attempts: u64,
    tools: u64,
    usage: sav::ModelUsage,
    missing_usage: bool,
    context: usize,
    limit: usize,
    capacity_source: &'static str,
    compactions: u64,
    rollovers: u64,
    timed_output: u64,
    decode_secs: f64,
    current_decode_secs: f64,
    streamed: bool,
    explicit_turns: bool,
}

impl TaskStats {
    fn new(id: String) -> Self {
        Self {
            id,
            component: None,
            started: Instant::now(),
            turns: 0,
            attempts: 0,
            tools: 0,
            usage: sav::ModelUsage {
                input_tokens: 0,
                output_tokens: 0,
                total_tokens: 0,
            },
            missing_usage: false,
            context: 0,
            limit: 0,
            capacity_source: "unavailable",
            compactions: 0,
            rollovers: 0,
            timed_output: 0,
            decode_secs: 0.0,
            current_decode_secs: 0.0,
            streamed: false,
            explicit_turns: false,
        }
    }

    fn counts(&self) -> String {
        let tokens = if self.attempts == 0 || self.missing_usage {
            "tokens unavailable".into()
        } else {
            format!(
                "{} in / {} out",
                self.usage.input_tokens, self.usage.output_tokens
            )
        };
        format!(
            "{} attempts | {} tools | {tokens}",
            self.attempts, self.tools
        )
    }
}

impl Default for TaskView {
    fn default() -> Self {
        let mut app = idle_app();
        app.status = "waiting for a supervised native task".into();
        app.model_discovery_pending = true;
        app.set_observed_effort(None);
        Self {
            app,
            shown: false,
            feed: None,
            control: None,
            control_id: 0,
            stats: None,
            decision_stage: None,
            model_active: false,
            sessions: Vec::new(),
        }
    }
}

impl TaskView {
    pub(super) fn active_task(&self) -> Option<String> {
        let stats = self.stats.as_ref()?;
        let component = stats.component.as_deref()?;
        let component = if component.is_empty() { "." } else { component };
        Some(format!("{component} / {}", stats.id))
    }

    pub(super) fn accepts_guidance(&self) -> bool {
        self.control.is_some()
    }

    pub(super) fn start_decision(&mut self) {
        self.stats = Some(TaskStats::new("decision support".into()));
        self.set_decision_stage("Checking decision inputs");
    }

    fn set_decision_stage(&mut self, stage: &str) {
        self.decision_stage = Some(stage.to_owned());
        self.app.running = true;
        self.app.running_since = Some(Instant::now());
        self.app.status = stage.to_owned();
        self.app.push_event(Event::Note(stage.to_owned()));
    }

    fn turn_line(&self) -> Option<String> {
        let s = self.stats.as_ref()?;
        if let Some(stage) = &self.decision_stage {
            return Some(format!(
                " {stage} | {:.0}s elapsed | {}",
                s.started.elapsed().as_secs_f64(),
                s.counts()
            ));
        }
        Some(format!(
            " Turn {} | {} | {:.1}s",
            s.turns,
            s.counts(),
            s.started.elapsed().as_secs_f64()
        ))
    }

    pub(super) fn draw(
        &mut self,
        frame: &mut Frame<'_>,
        mut area: Rect,
        cursor: bool,
        read_only: Option<&str>,
    ) {
        if area.height >= 6
            && let Some(turn) = self.turn_line()
        {
            frame.render_widget(
                Paragraph::new(turn).style(
                    Style::default()
                        .bg(self.app.theme.panel_bg)
                        .fg(self.app.theme.accent),
                ),
                Rect { height: 1, ..area },
            );
            area.y += 1;
            area.height -= 1;
        }
        if self.app.width != area.width || self.app.height != area.height {
            self.app.resize(area.width, area.height);
        }
        if let Some(reason) = read_only {
            skott::tui::render_observed_in(frame, &self.app, area, reason);
        } else {
            skott::tui::render_in(frame, &self.app, area, cursor);
        }
    }

    pub(super) fn guide(&mut self, text: &str) -> io::Result<()> {
        let path = self.control.as_deref().ok_or_else(|| {
            io::Error::other("no active native task accepts steering at this stage")
        })?;
        self.control_id = self.control_id.saturating_add(1);
        let reply = sav::observation::send_control(
            path,
            &sav::observation::ControlRequest::guide(self.control_id, text),
            Duration::from_millis(250),
        )
        .map_err(io::Error::other)?;
        if reply.status != "queued" {
            return Err(io::Error::other(
                reply
                    .message
                    .unwrap_or_else(|| "guidance was rejected".into()),
            ));
        }
        self.app
            .push_event(Event::Note("Guidance queued; delivery is pending.".into()));
        Ok(())
    }

    pub(super) fn finish(&mut self, elapsed: Option<f64>) -> Option<String> {
        self.control = None;
        self.model_active = false;
        let stats = self.stats.take()?;
        let (label, stats_label) = if self.decision_stage.take().is_some() {
            ("Decision command", "Decision statistics")
        } else {
            ("Task run", "Task statistics")
        };
        self.app.push_event(Event::Note(format!(
            "{label} ended. This session is read-only."
        )));
        self.app.running = false;
        self.app.running_since = None;
        self.app.status = format!("{label} ended");
        let elapsed = elapsed.unwrap_or_else(|| stats.started.elapsed().as_secs_f64());
        let report = format!(
            "\n\n**{stats_label} — {}:** {} turns | {} | {:.1}s\n\n",
            crate::presentation::literal(&stats.id),
            stats.turns,
            stats.counts(),
            elapsed
        );
        self.app.push_event(Event::Note(report.clone()));
        Some(report)
    }

    pub(super) fn observe(&mut self, event: Value) -> Option<String> {
        let kind = event["type"].as_str()?;
        let data = &event["data"];
        match kind {
            "skott_event" => {
                self.observe_skott(data);
                return None;
            }
            "workspace_decision_stage" => {
                let stage = data.as_str()?;
                if self.decision_stage.is_some() {
                    self.set_decision_stage(stage);
                } else {
                    self.app.push_event(Event::Note(stage.to_owned()));
                }
                return None;
            }
            "workspace_task_start" => {
                let id = data["task"].as_str()?.to_owned();
                let component = data["component"].as_str()?.to_owned();
                let previous = self.finish(None);
                self.stats = Some(TaskStats {
                    component: Some(component),
                    ..TaskStats::new(id.clone())
                });
                self.app.model = None;
                self.app.set_observed_effort(None);
                self.app
                    .push_event(Event::Note(format!("Kvist task: {id}")));
                self.app.status = "waiting for model".into();
                return previous;
            }
            "workspace_task_end" => return self.finish(data["elapsed"].as_f64()),
            "workspace_control" => {
                self.control = data.as_str().map(PathBuf::from);
                self.app.push_event(Event::Note(
                    "The prompt sends guidance to the supervised runner.".into(),
                ));
                return None;
            }
            "workspace_end" => {
                self.control = None;
                self.model_active = false;
                let status = data.as_str().unwrap_or("ended");
                self.app
                    .push_event(Event::Note(format!("Model run: {status}")));
                if self.decision_stage.is_some() {
                    self.app.status = format!("model {status}; checking the result");
                } else {
                    self.app.status = format!("model {status}; Kvist is finishing the task");
                    self.app.running = false;
                    self.app.running_since = None;
                }
                if let Some(stats) = &mut self.stats {
                    stats.explicit_turns = false;
                }
                return None;
            }
            _ => {}
        }
        let s = self.stats.as_mut()?;
        match kind {
            "workspace_turn" => {
                s.turns = s.turns.saturating_add(1);
                s.explicit_turns = true;
            }
            "workspace_context" => {
                s.limit = data["limit"].as_u64().unwrap_or(0) as usize;
                s.capacity_source = match data["source"].as_str() {
                    Some("provider") => "provider",
                    Some("configured" | "configuration") => "configured",
                    Some("local" | "default") => "local",
                    Some("provisional") => "provisional",
                    _ => "unavailable",
                };
            }
            "model_request" => {
                self.model_active = true;
                self.app.running = true;
                self.app.running_since.get_or_insert_with(Instant::now);
                s.attempts = s.attempts.saturating_add(1);
                if !s.explicit_turns {
                    s.turns = s.turns.saturating_add(1);
                }
                s.context = data["estimated_input_tokens"].as_u64().unwrap_or(0) as usize;
                s.streamed = false;
                s.current_decode_secs = 0.0;
                let model = data["model"].as_str().unwrap_or("model").to_owned();
                self.app.model = Some(model.clone());
                self.app.set_observed_effort(
                    data["reasoning_effort"]
                        .as_str()
                        .and_then(sav::ReasoningEffort::parse_effort),
                );
                self.app.push_event(Event::TurnStart { model });
                self.progress(None, None, 0);
            }
            "workspace_decode" => {
                s.current_decode_secs = data["seconds"].as_f64().unwrap_or(0.0);
                self.progress(None, None, data["output"].as_u64().unwrap_or(0));
            }
            "text" | "reasoning" => {
                if self.decision_stage.is_some() {
                    return None;
                }
                let text = data.as_str()?.to_owned();
                if kind == "text" {
                    s.streamed = true;
                    self.app.push_event(Event::Text(text));
                } else {
                    self.app.push_event(Event::Reasoning(text));
                }
            }
            "model_result" => {
                if self.decision_stage.is_none()
                    && !s.streamed
                    && let Some(text) = data["text"].as_str()
                    && !text.is_empty()
                {
                    self.app.push_event(Event::Text(text.to_owned()));
                }
                let usage = serde_json::from_value::<sav::ModelUsage>(data["usage"].clone()).ok();
                let timings =
                    serde_json::from_value::<sav::ModelTimings>(data["timings"].clone()).ok();
                if let Some(performance) = data["performance"].as_str() {
                    self.app.push_event(Event::Note(performance.to_owned()));
                }
                if let Some(usage) = usage {
                    s.usage.input_tokens = s.usage.input_tokens.saturating_add(usage.input_tokens);
                    s.usage.output_tokens =
                        s.usage.output_tokens.saturating_add(usage.output_tokens);
                    s.usage.total_tokens = s.usage.total_tokens.saturating_add(usage.total_tokens);
                    s.context = usize::try_from(usage.total_tokens).unwrap_or(usize::MAX);
                } else {
                    s.missing_usage = true;
                }
                self.progress(usage, timings, 0);
            }
            "model_failure" => {
                s.missing_usage = true;
                let message = data["message"].as_str().unwrap_or("model request failed");
                self.app.push_event(Event::Note(message.to_owned()));
                self.progress(None, None, 0);
            }
            "workspace_tool_call" | "tool_result" => {
                let name = data["name"].as_str().unwrap_or("tool").to_owned();
                if kind == "workspace_tool_call" {
                    s.tools = s.tools.saturating_add(1);
                    self.app.push_event(Event::ToolCall {
                        description: data["description"].as_str().unwrap_or(&name).to_owned(),
                        name,
                        detail: None,
                    });
                } else {
                    let not_executed = data["not_executed"].as_bool() == Some(true);
                    self.app.push_event(Event::ToolResult {
                        description: if not_executed {
                            format!("{name} (not executed)")
                        } else {
                            name.clone()
                        },
                        name,
                        failed: not_executed || data["applied"].as_bool() == Some(false),
                    });
                }
            }
            "context_compaction" => {
                s.compactions = s.compactions.saturating_add(1);
                if let Some(notice) = data["notice"].as_str() {
                    self.app.push_event(Event::Note(notice.to_owned()));
                }
            }
            "context_rollover" => {
                s.rollovers = s.rollovers.saturating_add(1);
                if let Some(notice) = data["notice"].as_str() {
                    self.app.push_event(Event::Note(notice.to_owned()));
                }
            }
            "tool_recovery" | "task_refocus" | "capacity_rejected" => {
                let notice = data["notice"].as_str()?;
                self.app.push_event(Event::Note(notice.to_owned()));
            }
            "control" => {
                let id = GuidanceId(data["id"].as_u64()?);
                let state = match data["state"].as_str()? {
                    "accepted" => GuidanceState::Accepted,
                    "claimed" => GuidanceState::Claimed,
                    "delivered" => GuidanceState::Delivered,
                    "withdrawn" => GuidanceState::Withdrawn,
                    "dropped" => GuidanceState::Dropped,
                    _ => return None,
                };
                self.app
                    .push_event(Event::Control(GuidanceNotice { id, state }));
            }
            _ => {}
        }
        None
    }

    fn observe_skott(&mut self, event: &Value) {
        let data = &event["data"];
        let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
        let observed = match event["type"].as_str().unwrap_or_default() {
            "run_start" => {
                self.app.model = data["model"].as_str().map(str::to_owned);
                self.model_active = true;
                self.app.running = true;
                self.app.running_since = Some(Instant::now());
                return;
            }
            "run_summary" => {
                self.model_active = false;
                self.app.running = false;
                self.app.running_since = None;
                self.app.status = text(&data["disposition"]);
                return;
            }
            "turn_start" => Event::TurnStart {
                model: text(&data["model"]),
            },
            "attempt_start" => Event::AttemptStart {
                attempt: data["attempt"].as_u64().unwrap_or(0).min(u32::MAX as u64) as u32,
            },
            "reasoning" => Event::Reasoning(text(data)),
            "text" => Event::Text(text(data)),
            "note" => Event::Note(text(data)),
            "failed" => Event::Failed(text(data)),
            "finished" => Event::Finished {
                message: text(&data["message"]),
            },
            "tool_call" => Event::ToolCall {
                name: text(&data["name"]),
                description: text(&data["description"]),
                detail: data["detail"].as_str().map(str::to_owned),
            },
            "tool_result" => Event::ToolResult {
                name: text(&data["name"]),
                description: text(&data["description"]),
                failed: data["failed"].as_bool().unwrap_or(true),
            },
            "progress" => {
                let count = |key: &str| data[key].as_u64().unwrap_or_default();
                let measurement = |key: &str| data[key].as_f64().unwrap_or_default();
                Event::Progress {
                    token_accounting: match data["token_accounting"].as_str() {
                        Some("provider") => TokenAccounting::Provider,
                        Some("estimated") => TokenAccounting::Estimated,
                        _ => TokenAccounting::Unavailable,
                    },
                    input_tokens: count("input_tokens"),
                    output_tokens: count("output_tokens"),
                    total_tokens: count("total_tokens"),
                    context_tokens: count("context_tokens") as usize,
                    context_limit: count("context_limit") as usize,
                    context_utilization: measurement("context_utilization"),
                    compaction_progress: measurement("compaction_progress"),
                    compactions: count("compactions"),
                    generation_tokens_per_sec: measurement("generation_tokens_per_sec"),
                    average_tokens_per_sec: measurement("average_tokens_per_sec"),
                    elapsed_secs: measurement("elapsed_secs"),
                    telemetry: ProgressTelemetry::default(),
                }
            }
            _ => return,
        };
        self.app.push_event(observed);
    }

    fn progress(
        &mut self,
        usage: Option<sav::ModelUsage>,
        timings: Option<sav::ModelTimings>,
        streaming_output: u64,
    ) {
        let Some(s) = &mut self.stats else { return };
        let timings = timings.unwrap_or_default();
        let provider_seconds = timings
            .generation_seconds
            .filter(|time| time.is_finite() && *time > 0.0);
        let seconds = provider_seconds.unwrap_or(s.current_decode_secs);
        let output = usage.map_or(streaming_output, |usage| usage.output_tokens);
        if usage.is_some() && seconds > 0.0 {
            s.timed_output = s.timed_output.saturating_add(output);
            s.decode_secs += seconds;
        }
        let live_seconds = if streaming_output > 0 { seconds } else { 0.0 };
        let total_seconds = s.decode_secs + live_seconds;
        // The one consolidated speed figure: session-wide generation
        // throughput over combined decode time (timed outputs plus the
        // current streaming estimate), the same basis as the standalone
        // Skott TUI, so `t/s` never changes basis between turns.
        let consolidated_output = s.timed_output.saturating_add(streaming_output);
        let speed = if total_seconds > 0.0 {
            consolidated_output as f64 / total_seconds
        } else {
            0.0
        };
        let context = s.context.saturating_add(streaming_output as usize);
        self.app.push_event(Event::Progress {
            token_accounting: if streaming_output > 0 {
                TokenAccounting::Estimated
            } else if s.missing_usage || s.usage.total_tokens == 0 {
                TokenAccounting::Unavailable
            } else {
                TokenAccounting::Provider
            },
            input_tokens: s.usage.input_tokens,
            output_tokens: s.usage.output_tokens.saturating_add(streaming_output),
            total_tokens: s.usage.total_tokens.saturating_add(streaming_output),
            context_tokens: context,
            context_limit: s.limit,
            context_utilization: if s.limit > 0 {
                context as f64 / s.limit as f64
            } else {
                0.0
            },
            compaction_progress: 0.0,
            compactions: s.compactions,
            elapsed_secs: s.started.elapsed().as_secs_f64(),
            generation_tokens_per_sec: speed,
            average_tokens_per_sec: speed,
            telemetry: ProgressTelemetry {
                context_observed: usage.is_some(),
                capacity_source: s.capacity_source,
                rollovers: s.rollovers,
                generation_provider: usage.is_some() && provider_seconds.is_some(),
                prompt_seconds: timings.prompt_seconds,
                cached_input_tokens: timings.cached_input_tokens,
                prompt_eval_tokens: timings.prompt_eval_tokens,
                generation_tokens: timings.generation_tokens,
            },
        });
    }
}

impl Workspace {
    pub(super) fn new_task_agent(&mut self) {
        let previous = std::mem::take(&mut self.task_skott);
        if self.embedded && self.task_skott_id != 0 {
            self.archived_skott
                .push_back((self.task_skott_id, previous));
            if self.archived_skott.len() > 8 {
                self.archived_skott.pop_front();
            }
        }
        self.task_skott_id = self.task_skott_id.saturating_add(1);
    }

    pub(super) fn free_app(&mut self) -> &mut App {
        self.skott
            .as_mut()
            .map_or(&mut self.free_skott, |session| &mut session.app)
    }

    pub(super) fn skott_app(&mut self) -> &mut App {
        if self.task_skott.shown {
            &mut self.task_skott.app
        } else {
            self.free_app()
        }
    }

    pub(super) fn prepare_skott_view(&mut self) {
        if !self.task_skott.shown {
            self.prepare_free_agent();
        }
    }

    pub(super) fn prepare_free_agent(&mut self) {
        if !self.free_app().models.is_empty() || self.skott.is_some() {
            return;
        }
        match self.skott_config() {
            Ok(config) => {
                let model = config
                    .default_model()
                    .or_else(|| (config.models.len() == 1).then(|| &config.models[0]))
                    .map(|model| model.id.clone());
                let models: Vec<_> = config.models.iter().map(|model| model.id.clone()).collect();
                let themes_dir = skott::tui::theme_files::themes_dir_for_config(
                    &self.project.join("skott.toml"),
                );
                let app = self.free_app();
                let draft = app.editor.lines().join("\n");
                *app = App::new(
                    &models,
                    model.as_deref(),
                    config.default_thinking_effort,
                    None,
                    app.width,
                    app.height,
                    config.theme,
                );
                // The embedded view never touches the real per-user settings
                // store silently.
                app.settings_path = None;
                app.editor.insert_str(draft);
                app.execution_scope = skott::session_log::ExecutionScope::SandboxedWorkspace;
                app.set_theme_catalog(themes_dir);
                app.set_log_dir(config.working_directory.join(skott::DEFAULT_LOG_DIR));
                app.status = "ready".into();
            }
            Err(error) => {
                let app = self.free_app();
                app.model_discovery_pending = true;
                app.status = "Skott setup required".into();
                app.push_event(Event::Note(error.to_string()));
            }
        }
    }

    fn skott_config(&self) -> io::Result<skott::Config> {
        let config_path = self.project.join("skott.toml");
        skott::Config::load_for_workspace(&config_path, &self.project).map_err(|error| {
            io::Error::other(format!(
                "Skott configuration {}: {}; create one with `skott --init-config` or `skott --setup`",
                config_path.display(),
                error.describe()
            ))
        })
    }

    fn send_free_prompt(&mut self, prompt: &str, echo: bool) -> io::Result<()> {
        if self.running.is_some() {
            return Err(io::Error::other(
                "wait for the running Kvist command before starting free-form Skott work",
            ));
        }
        let model = self.free_app().model.clone();
        let effort = self.free_app().effort;
        let needs_worker = self.skott.as_ref().is_none_or(|session| {
            !session.is_running()
                || session.model_id() != model.as_deref()
                || session.effort() != effort
        });
        if needs_worker {
            if self.skott.as_ref().is_some_and(|session| session.is_busy()) {
                return Err(io::Error::other(
                    "wait for the active Skott turn or restore its model and effort to steer it",
                ));
            }
            let config = self.skott_config()?;
            let selected = match model.as_deref() {
                Some(id) => config.models.iter().find(|model| model.id == id),
                None => config
                    .default_model()
                    .or_else(|| (config.models.len() == 1).then(|| &config.models[0])),
            }
            .cloned()
            .ok_or_else(|| {
                io::Error::other(
                    "no matching model in the project's `skott.toml`; choose a model with Tab",
                )
            })?;
            let mut session = crate::skott_embedded::EmbeddedSkott::start_for_prompt(
                config, &selected, effort, prompt,
            )
            .map_err(io::Error::other)?;
            let app = self.free_app();
            app.model = Some(selected.id);
            std::mem::swap(app, &mut session.app);
            if let Some(id) = &session.retained_session {
                session
                    .app
                    .push_event(Event::Note(format!("Recorded session: session:{id}")));
            }
            self.skott = Some(session);
        }
        let session = self
            .skott
            .as_mut()
            .ok_or_else(|| io::Error::other("Skott worker failed to start"))?;
        session
            .send_prompt(prompt.to_owned(), echo)
            .map_err(io::Error::other)
    }

    pub(super) fn skott_key(&mut self, key: KeyEvent) -> io::Result<()> {
        self.agent_key(self.task_skott.shown, key)
    }

    fn agent_app(&mut self, task: bool) -> &mut App {
        if task {
            &mut self.task_skott.app
        } else {
            self.free_app()
        }
    }

    pub(super) fn agent_key(&mut self, task: bool, key: KeyEvent) -> io::Result<()> {
        self.agent_key_with_lane(task, key, false)
    }

    pub(super) fn agent_key_with_lane(
        &mut self,
        task: bool,
        key: KeyEvent,
        lane_busy: bool,
    ) -> io::Result<()> {
        let app = self.agent_app(task);
        let action = app.on_key(key);
        app.emit_pending_osc_52().map_err(io::Error::other)?;
        match action {
            KeyAction::Submit => {
                let Some(text) = self.agent_app(task).take_pending_prompt() else {
                    return Ok(());
                };
                let result = if task {
                    if self.running.is_some() {
                        self.task_skott.guide(&text)
                    } else {
                        Err(io::Error::other(
                            "this task has ended and no longer accepts input",
                        ))
                    }
                } else if lane_busy {
                    Err(io::Error::other(
                        "Wait for Bark's admitted work to settle before submitting a free-form prompt.",
                    ))
                } else {
                    self.send_free_prompt(&text, false)
                };
                if let Err(error) = result {
                    let app = self.agent_app(task);
                    app.status = "input not sent".into();
                    app.editor.insert_str(&text);
                    app.push_event(Event::Note(error.to_string()));
                }
            }
            KeyAction::Cancel if task => {
                if let Some(run) = &mut self.running {
                    run.cancel()?;
                }
            }
            KeyAction::Cancel => {
                if let Some(skott) = &mut self.skott {
                    skott.cancel();
                }
            }
            KeyAction::NewSession if task => {
                self.task_skott.app.push_event(Event::Note("This pane belongs to Kvist’s task runner; F7 returns to free-form Skott after it stops.".into()));
            }
            KeyAction::NewSession => {
                let (model, effort) = (self.free_app().model.clone(), self.free_app().effort);
                self.skott.take();
                self.free_skott = idle_app();
                self.prepare_free_agent();
                if model.is_some() {
                    self.free_skott.model = model;
                    self.free_skott.effort = effort;
                }
            }
            KeyAction::Quit => {
                self.agent_app(task).should_quit = false;
                self.select_pane(ActivePane::Kvist);
            }
            KeyAction::Idle => {}
        }
        Ok(())
    }

    pub(super) fn pump_task_view(&mut self) -> io::Result<bool> {
        let Some(feed) = &mut self.task_skott.feed else {
            return Ok(false);
        };
        match feed.drain() {
            Ok((events, more)) => {
                for event in events {
                    if event["type"] == "workspace_input"
                        && let Some(needed) = event["data"].as_bool()
                    {
                        if self.needs_input && !needed {
                            self.input.set("");
                        }
                        self.needs_input = needed;
                    } else if event["type"] == "workspace_session" {
                        self.observe_protected_session(&event["data"])?;
                    } else {
                        self.task_skott.observe(event);
                    }
                }

                Ok(more)
            }
            Err(error) => {
                self.task_skott.feed.take();
                self.task_skott.app.push_event(Event::Note(format!(
                    "Skott presentation feed unavailable: {error}"
                )));
                Ok(false)
            }
        }
    }

    fn observe_protected_session(&mut self, value: &Value) -> io::Result<()> {
        let locator = value.as_str().and_then(|path| {
            let path = std::path::Path::new(path)
                .strip_prefix(&self.project)
                .ok()?;
            let locator = format!("session:protected:{}", path.to_str()?);
            (locator.len() <= 512 && !locator.chars().any(char::is_control))
                .then_some((locator, path))
        });
        let Some((locator, path)) = locator else {
            self.task_skott.app.push_event(Event::Note(
                "Retained Skott session link is outside this workspace or unavailable.".into(),
            ));
            return Ok(());
        };
        if let Err(error) = crate::krona::queries::protected_session(&self.project, path) {
            self.task_skott.app.push_event(Event::Note(format!(
                "Retained Skott session link unavailable: {error}"
            )));
            return Ok(());
        }
        if self.task_skott.sessions.contains(&locator) {
            return Ok(());
        }
        if self.task_skott.sessions.len() == 8 {
            self.task_skott.sessions.remove(0);
        }
        self.task_skott.sessions.push(locator.clone());
        self.task_skott
            .app
            .push_event(Event::Note(format!("Recorded session: {locator}")));
        self.append(&format!(
            "\n\nSkott session: {} (open from F12 in Krona).\n\n",
            crate::presentation::literal(&locator)
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyCode, KeyModifiers};

    #[test]
    fn decision_activity_shows_stage_before_inference_and_not_raw_options() {
        let mut view = TaskView::default();
        view.start_decision();
        view.observe(serde_json::json!({
            "type":"workspace_decision_stage","data":"Reviewing the validated candidate"
        }));
        view.observe(serde_json::json!({
            "type":"model_result","data":{"text":"Unvalidated option"}
        }));
        let line = view.turn_line().unwrap();
        assert!(line.contains("Reviewing the validated candidate"));
        assert!(line.contains("elapsed"));
        assert_eq!(view.app.status, "Reviewing the validated candidate");
        assert!(view.finish(None).unwrap().contains("Decision statistics"));
        assert!(view.turn_line().is_none());
    }

    #[test]
    fn task_prompt_sends_multiline_guidance_to_the_private_control() {
        use sav::observation::{ControlAction, ControlReply, ControlServer};

        let project = tempfile::tempdir().unwrap();
        let mut workspace = Workspace::new(project.path()).unwrap();
        workspace.start(vec!["--help".into()]).unwrap();
        let (sent, received) = std::sync::mpsc::channel();
        let server = ControlServer::bind(move |request| match request.action {
            ControlAction::Guide { text } => {
                sent.send(text).unwrap();
                ControlReply::queued(request.id)
            }
            ControlAction::Cancel => ControlReply::rejected(request.id, "unexpected cancel"),
        })
        .unwrap();
        workspace.task_skott.shown = true;
        workspace.task_skott.control = Some(server.path().to_owned());
        workspace.task_skott.app.model = Some("fixture".into());
        workspace.select_pane(ActivePane::Skott);
        workspace.paste("Use option B.\nKeep the tests.");
        workspace
            .skott_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::CONTROL))
            .unwrap();
        assert_eq!(
            received.recv_timeout(Duration::from_secs(1)).unwrap(),
            "Use option B.\nKeep the tests."
        );
        assert!(!workspace.source.contains("Use option B."));
    }

    #[test]
    fn free_form_prompt_editor_reuses_the_conversation_after_a_view_change() {
        let dir = tempfile::tempdir().unwrap();
        let mut workspace = Workspace::new(dir.path()).unwrap();
        workspace.skott = Some(crate::skott_embedded::tests::start_stubbed().0);
        workspace.select_pane(ActivePane::Skott);
        let submit = KeyEvent::new(KeyCode::Enter, KeyModifiers::CONTROL);
        for text in ["first question\nsecond line", "follow-up question"] {
            workspace.paste(text);
            workspace.skott_key(submit).unwrap();
            let deadline = Instant::now() + Duration::from_secs(3);
            while workspace.skott.as_ref().unwrap().is_busy() {
                assert!(Instant::now() < deadline);
                workspace.pump().unwrap();
                std::thread::sleep(Duration::from_millis(5));
            }
            workspace.select_pane(ActivePane::Kvist);
            workspace.select_pane(ActivePane::Skott);
        }
        let app = workspace.skott_app();
        assert_eq!(
            app.history,
            ["first question\nsecond line", "follow-up question"]
        );
        assert_eq!(app.stats.unwrap().total_tokens, 30);
        assert!(!workspace.source.contains("follow-up question"));
    }

    #[test]
    fn free_form_prompt_steers_an_active_turn_across_layout_changes() {
        let project = tempfile::tempdir().unwrap();
        let mut workspace = Workspace::new(project.path()).unwrap();
        let (session, requests) = crate::skott_embedded::tests::start_steerable_stub();
        workspace.skott = Some(session);
        workspace.select_pane(ActivePane::Skott);
        let submit = KeyEvent::new(KeyCode::Enter, KeyModifiers::CONTROL);
        workspace.paste("Write an explanation");
        workspace.skott_key(submit).unwrap();
        let first = requests.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(
            first
                .messages
                .contains(&sav::ModelMessage::User("Write an explanation".into()))
        );

        workspace.select_pane(ActivePane::Kvist);
        assert!(workspace.start(vec!["status".into()]).is_err());
        workspace.select_pane(ActivePane::Skott);
        workspace.paste("Keep it brief");
        workspace.skott_key(submit).unwrap();
        let next = requests.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(
            next.messages
                .contains(&sav::ModelMessage::User("Write an explanation".into()))
        );
        assert!(
            next.messages
                .contains(&sav::ModelMessage::User("Keep it brief".into()))
        );
    }
}
