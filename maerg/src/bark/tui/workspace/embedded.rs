use std::{
    io,
    sync::{Arc, Condvar, Mutex, MutexGuard},
    thread::{self, JoinHandle},
    time::Duration,
};

use crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers, MouseButton, MouseEventKind};
use ratatui::{Frame, layout::Rect};
use serde_json::{Value, json};
use skott::krona::{
    Activity, Boundary, Exit, Handoff, HandoffResult, LocalDocument, NativeView, ResultBinding,
    WorkspaceHost,
};

use crate::{
    bark,
    krona::{
        Project, command,
        journal::{self, Disposition, Journal, Record},
        project_at, queries,
    },
    presentation,
};

use super::{
    Overlay, Workspace,
    capture::{CommandCapture, RESULT_BYTES},
    render,
};

const RECOVERY_PREVIEW: [&str; 2] = ["recover", "--all"];
const RECOVERY_APPLY: [&str; 4] = ["recover", "--all", "--approve", "{approval}"];

struct Batch {
    plan: Handoff,
    record: Record,
    operator: String,
    next: usize,
    stopped: bool,
    input_detached: bool,
    approvals: [Option<String>; 8],
    agent_before_step: u64,
}

struct EmbeddedBark {
    scope: Project,
    managed: bool,
    directory: Project,
    workspace: Option<Workspace>,
    journal: Option<Journal>,
    batch: Option<Batch>,
    notification: Option<HandoffResult>,
    poisoned: bool,
    manual_directory: Option<std::path::PathBuf>,
    theme: bark::Theme,
    initialized: bool,
}

impl EmbeddedBark {
    fn new(scope: Project, directory: Project, managed: bool) -> Self {
        let theme = bark::Theme::resolve(&scope.root);
        Self {
            scope,
            managed,
            directory,
            workspace: None,
            journal: None,
            batch: None,
            notification: None,
            poisoned: false,
            manual_directory: None,
            theme,
            initialized: false,
        }
    }

    fn create_workspace(&mut self) -> io::Result<&mut Workspace> {
        if self.workspace.is_none() {
            self.check_scope()?;
            let storage = (!self.managed)
                .then(|| Journal::directory(&self.scope, false).map(|path| path.join("bark")))
                .transpose()?;
            let mut workspace = Workspace::new_in(&self.scope.root, storage)?;
            workspace.embedded = true;
            workspace.theme = self.theme;
            workspace.command_directory.clone_from(&self.directory.root);
            if self.managed {
                let project = crate::context::ProjectContext {
                    project_dir: self.scope.root.clone(),
                };
                if let Some(component) = bark::initial_component(&project, &self.directory.root) {
                    workspace.change_focus(Some(component))?;
                }
            }
            self.workspace = Some(workspace);
        }
        self.workspace
            .as_mut()
            .ok_or_else(|| io::Error::other("Bark session unavailable"))
    }

    fn journal(&mut self) -> io::Result<&Journal> {
        if self.journal.is_none() {
            self.check_scope()?;
            self.journal = Some(Journal::open(&self.scope, self.managed)?);
        }
        self.journal
            .as_ref()
            .ok_or_else(|| io::Error::other("Krona journal unavailable"))
    }

    fn check_scope(&self) -> io::Result<()> {
        self.directory.current()?;
        command::check_scope(&self.scope, self.managed)
    }

    fn check_arguments(&self, operator: &str, arguments: &[String]) -> io::Result<()> {
        let parsed = command::prepare(&self.scope, self.managed, operator, arguments)?;
        if matches!(
            parsed.and_then(|cli| cli.command),
            Some(
                crate::cli::Command::Shell { .. }
                    | crate::cli::Command::Utility(
                        bark::commands::UtilityCommand::Exit
                            | bark::commands::UtilityCommand::Cd { .. }
                    )
            )
        ) {
            return Err(io::Error::other(
                "Bark navigation is an operator control, not a handoff step",
            ));
        }
        Ok(())
    }

    fn persist(&mut self) -> io::Result<()> {
        let result = (|| {
            let record = &self
                .batch
                .as_ref()
                .ok_or_else(|| io::Error::other("No live handoff"))?
                .record;
            self.journal
                .as_ref()
                .ok_or_else(|| io::Error::other("No live handoff journal"))?
                .save(record)
        })();
        if let Err(error) = result {
            self.poisoned = true;
            return Err(io::Error::other(format!(
                "Handoff journal write failed; effects may be unknown. The Bark lane is fenced: {error}"
            )));
        }
        Ok(())
    }

    fn step(&mut self, attached: bool) -> io::Result<()> {
        if self.poisoned {
            return Ok(());
        }
        let Some(batch) = &self.batch else {
            return Ok(());
        };
        let index = batch.next;
        let Some(workspace) = &mut self.workspace else {
            return Err(io::Error::other("Live handoff lost its Bark session"));
        };
        if let Some(capture) = &mut workspace.delegated {
            if let Some(disposition) = capture.outcome {
                let mut result = capture.take_result();
                let disposition = if disposition != Disposition::Unknown
                    && (batch.input_detached
                        || (disposition == Disposition::Success
                            && (result["status"] == "cancelled"
                                || result["result"]["state"] == "cancelled")))
                {
                    Disposition::Cancelled
                } else {
                    disposition
                };
                if capture.operator_input {
                    result = json!({"omitted": "Result may reflect native operator input; inspect Bark"});
                } else {
                    let approval = if disposition == Disposition::Success {
                        preview_approval(&batch.plan.steps[index].arguments, &result)
                            .map(str::to_owned)
                    } else {
                        None
                    };
                    if let Some(token) = &approval {
                        let mut redactions = workspace.redactions.clone();
                        redactions.push(token.clone());
                        journal::redact_result(&mut result, &redactions);
                    } else {
                        journal::redact_result(&mut result, &workspace.redactions);
                    }
                    if serde_json::to_vec(&result)?.len() > RESULT_BYTES {
                        result = json!({"omitted": "Sanitized result exceeds the workspace bound; inspect Bark"});
                    }
                    if let Some(batch) = &mut self.batch {
                        batch.approvals[index] = approval;
                    }
                }
                return self.record_step(disposition, result);
            }
            if workspace.running.is_some() {
                if !attached
                    && workspace.needs_input
                    && let Some(batch) = &mut self.batch
                {
                    batch.input_detached = true;
                }
                return Ok(());
            }
            if workspace.overlay.is_some() || workspace.exclusive.is_some() {
                if attached {
                    return Ok(());
                }
                workspace.overlay.take();
                workspace.exclusive.take();
                return self.record_step(
                    Disposition::Cancelled,
                    json!({
                        "reason": "Native operator input is required; workspace is detached"
                    }),
                );
            }
            return self.record_step(
                Disposition::Cancelled,
                json!({
                    "reason": "Native operation did not start"
                }),
            );
        }
        let arguments = match materialize(batch, index).and_then(|arguments| {
            self.check_scope()?;
            self.check_arguments(&batch.operator, &arguments)?;
            Ok(arguments)
        }) {
            Ok(arguments) => arguments,
            Err(error) => {
                return self
                    .record_step(Disposition::Failure, json!({"reason": error.to_string()}));
            }
        };
        if let Some(batch) = &mut self.batch {
            batch.record.steps[index].disposition = Disposition::Running;
        }
        self.persist()?;
        let root = self.scope.root.clone();
        let workspace = self.create_workspace()?;
        let label = arguments
            .iter()
            .map(|arg| super::super::editor::quote(arg))
            .collect::<Vec<_>>()
            .join(" ");
        workspace.append(&format!(
            "\n\n---\n\n## Command · Krona\n\nScope: {}\n\n{}\n\n",
            presentation::literal(&root.display().to_string()),
            presentation::fence(&label, "text")
        ))?;
        workspace.delegated = Some(CommandCapture::default());
        workspace.notice.clear();
        workspace.command_directory = root;
        if let Err(error) = workspace.dispatch(arguments, None) {
            let disposition = if workspace.running.is_some() {
                Disposition::Unknown
            } else {
                Disposition::Failure
            };
            self.record_step(disposition, json!({"reason": error.to_string()}))?;
        }
        Ok(())
    }

    fn record_step(&mut self, disposition: Disposition, result: Value) -> io::Result<()> {
        let Some(batch) = &mut self.batch else {
            return Err(io::Error::other("No live handoff to settle"));
        };
        let step = &mut batch.record.steps[batch.next];
        step.disposition = disposition;
        step.result = result;
        if let Some(workspace) = &self.workspace {
            if workspace.task_skott_id != batch.agent_before_step {
                step.sessions.clone_from(&workspace.task_skott.sessions);
            }
            batch.agent_before_step = workspace.task_skott_id;
        }
        batch.next += 1;
        let settle = batch.stopped
            || batch.next == batch.plan.steps.len()
            || disposition != Disposition::Success
            || matches!(batch.plan.boundary, Boundary::Command);
        if settle {
            if disposition != Disposition::Success || batch.stopped {
                for step in batch.record.steps.iter_mut().skip(batch.next) {
                    step.disposition = Disposition::Skipped;
                }
            }
            batch.record.settled = true;
            batch.record.pending_interpretation =
                !batch.stopped && disposition != Disposition::Unknown;
        }
        self.persist()?;
        if disposition == Disposition::Unknown {
            self.poisoned = true;
        }
        if let Some(workspace) = &mut self.workspace {
            workspace.delegated = None;
        }
        if settle && let Some(batch) = self.batch.take() {
            if let Some(directory) = self.manual_directory.take()
                && let Some(workspace) = &mut self.workspace
            {
                workspace.command_directory = directory;
            }
            if let Some(workspace) = &mut self.workspace
                && let Some(input) = workspace.parked_input.take()
            {
                workspace.input = input;
            }
            let skipped = batch.plan.steps.len() - batch.next;
            let state = match disposition {
                Disposition::Success => "succeeded",
                Disposition::Failure => "failed",
                Disposition::Cancelled => "was cancelled or needs input",
                Disposition::Unknown => "has an unconfirmed outcome",
                _ => "did not start",
            };
            let remaining = (matches!(batch.plan.boundary, Boundary::Command)
                && disposition == Disposition::Success && !batch.stopped)
                .then(|| batch.plan.steps[batch.next..].iter().map(|step| {
                    if step.binding.is_some() {
                        json!({"omitted": "A prior-batch binding cannot carry execution authority"})
                    } else {
                        let redactions: &[String] = self.workspace.as_ref().map_or(&[], |work| work.redactions.as_slice());
                        let arguments = step.arguments.iter().map(|arg| journal::redact_text(arg, redactions)).collect::<Vec<_>>();
                        if arguments == step.arguments && arguments.iter().all(|arg| !arg.starts_with("sha256:")) {
                            json!({"arguments": arguments})
                        } else {
                            json!({"omitted": "Sensitive remaining arguments omitted; ask the operator before changing the plan"})
                        }
                    }
                }).collect::<Vec<_>>());
            self.notification = Some(HandoffResult {
                id: batch.record.id.clone(),
                status: format!(
                    "Bark {state}; {skipped} remaining steps did not run. See Bark or handoff:{} for details.",
                    batch.record.id
                ),
                data: json!({
                    "request": batch.record.request,
                    "handoff": batch.record.id,
                    "boundary": batch.record.boundary,
                    "recap": batch.record.recap,
                    "steps": batch.record.steps,
                    "remaining": remaining,
                }),
                interpret: batch.record.pending_interpretation,
            });
        }
        Ok(())
    }

    fn pump(&mut self, attached: bool) -> io::Result<()> {
        if let Some(workspace) = &mut self.workspace
            && let Err(error) = workspace.pump()
        {
            if self.batch.is_some() && !self.poisoned {
                self.record_step(
                    Disposition::Unknown,
                    json!({"reason":"Native Bark supervision or output recording failed"}),
                )?;
            }
            return Err(error);
        }
        self.step(attached)?;
        if !self.managed
            && self.batch.is_none()
            && self
                .workspace
                .as_ref()
                .is_some_and(|work| work.running.is_none() && !work.last_failed)
            && project_at(&self.scope.root)
                .map_err(io::Error::other)?
                .is_some()
        {
            self.scope.current()?;
            self.initialized = true;
        }
        Ok(())
    }
}

fn dismissal_preview(arguments: &[String]) -> Option<(&str, &str)> {
    match arguments {
        [command, component, action, task] if command == "decision" && action == "dismiss" => {
            Some((component, task))
        }
        _ => None,
    }
}

fn preview_approval<'a>(arguments: &[String], result: &'a Value) -> Option<&'a str> {
    if result["status"] != "success" {
        return None;
    }
    let field = if result["command"] == "recover" && result["result"]["state"] == "preview" {
        &result["result"]["approval"]
    } else if result["command"] == "decision"
        && result["result"]["details"]["dismissed"] == false
        && result["result"]["details"]["task_id"]
            .as_str()
            .is_some_and(|observed| {
                dismissal_preview(arguments).is_none_or(|(_, expected)| observed == expected)
            })
    {
        &result["result"]["details"]["approval"]
    } else {
        return None;
    };
    field.as_str().filter(|token| {
        token.strip_prefix("sha256:").is_some_and(|digest| {
            digest.len() == 64 && digest.bytes().all(|byte| byte.is_ascii_hexdigit())
        })
    })
}

fn materialize(batch: &Batch, index: usize) -> io::Result<Vec<String>> {
    let planned = &batch.plan.steps[index];
    let mut arguments = planned.arguments.clone();
    if let Some(binding) = planned.binding {
        let (step, operation) = match binding {
            ResultBinding::RecoveryApproval { step } => (step, "recovery"),
            ResultBinding::DecisionDismissalApproval { step } => (step, "dismissal"),
        };
        let (Some(approval), Some(slot)) = (&batch.approvals[step], arguments.last_mut()) else {
            return Err(io::Error::other(format!(
                "No matching successful {operation} preview with a valid approval"
            )));
        };
        slot.clone_from(approval);
    }
    Ok(arguments)
}

fn validate_binding(handoff: &Handoff, index: usize, binding: ResultBinding) -> io::Result<()> {
    let (step, operation) = match binding {
        ResultBinding::RecoveryApproval { step } => (step, "Recovery"),
        ResultBinding::DecisionDismissalApproval { step } => (step, "Decision dismissal"),
    };
    let consumer = &handoff.steps[index].arguments;
    let producer = if step < index {
        handoff
            .steps
            .get(step)
            .filter(|step| step.binding.is_none())
    } else {
        None
    };
    let matches = producer.is_some_and(|source| match binding {
        ResultBinding::RecoveryApproval { .. } => {
            source.arguments == RECOVERY_PREVIEW && consumer == &RECOVERY_APPLY
        }
        ResultBinding::DecisionDismissalApproval { .. } => {
            matches!(handoff.boundary, Boundary::Batch)
                && dismissal_preview(&source.arguments).is_some()
                && consumer.get(..4) == Some(source.arguments.as_slice())
                && consumer
                    .get(4..)
                    .is_some_and(|tail| tail == ["--approve", "{approval}"])
        }
    });
    if !matches {
        return Err(io::Error::other(format!(
            "{operation} approval binding does not match its fixed producer and argument slot"
        )));
    }
    Ok(())
}

impl EmbeddedBark {
    fn poll(&mut self) -> io::Result<Option<HandoffResult>> {
        Ok(self.notification.take())
    }

    fn admit(
        &mut self,
        operator: &str,
        previous: Option<&str>,
        handoff: Handoff,
    ) -> io::Result<String> {
        handoff.validate()?;
        if self.poisoned || self.activity().busy {
            return Err(io::Error::other(
                "Bark's dispatch lane is occupied or fenced",
            ));
        }
        for (index, step) in handoff.steps.iter().enumerate() {
            if let Some(binding) = step.binding {
                validate_binding(&handoff, index, binding)?;
            }
            self.check_arguments(operator, &step.arguments)?;
        }
        let workspace = self.create_workspace()?;
        workspace.ensure_can_start_command()?;
        let manual_directory = workspace.command_directory.clone();
        let redactions = workspace.redactions.clone();
        let labels = handoff
            .steps
            .iter()
            .map(|step| {
                step.arguments.first().map_or_else(String::new, |name| {
                    if name.starts_with('-') {
                        "public option".into()
                    } else {
                        name.clone()
                    }
                })
            })
            .collect();
        let record = self
            .journal()?
            .admit(operator, previous, &handoff, labels, &redactions)?;
        let workspace = self.create_workspace()?;
        workspace.candidates.clear();
        workspace.overlay = None;
        workspace.menu_stack.clear();
        workspace.pending_page = None;
        workspace.authored_prompt.take();
        workspace.parked_input = Some(std::mem::take(&mut workspace.input));
        let agent_before_step = workspace.task_skott_id;
        let id = record.id.clone();
        self.manual_directory = Some(manual_directory);
        self.batch = Some(Batch {
            plan: handoff,
            record,
            operator: operator.into(),
            next: 0,
            stopped: false,
            input_detached: false,
            approvals: Default::default(),
            agent_before_step,
        });
        Ok(id)
    }

    fn interpreted(&mut self, id: &str) -> io::Result<()> {
        let journal = self.journal()?;
        let mut record = journal
            .latest()?
            .filter(|record| record.id == id && record.settled && record.pending_interpretation)
            .ok_or_else(|| io::Error::other("No pending live Bark interpretation"))?;
        record.pending_interpretation = false;
        journal.save(&record)
    }

    fn stop(&mut self) -> io::Result<bool> {
        let Some(batch) = &mut self.batch else {
            return Ok(false);
        };
        batch.stopped = true;
        if let Some(workspace) = &mut self.workspace {
            if let Some(run) = &mut workspace.running {
                run.cancel()?;
                workspace.notice =
                    "Cancellation requested; remaining handoff steps will not run.".into();
                return Ok(true);
            }
            workspace.overlay.take();
            workspace.exclusive.take();
        }
        self.record_step(
            Disposition::Cancelled,
            json!({"reason":"Operator stopped the handoff"}),
        )?;
        Ok(true)
    }

    fn activity(&self) -> Activity {
        let Some(workspace) = &self.workspace else {
            return Activity {
                busy: self.poisoned,
                fenced: self.poisoned,
                ..Activity::default()
            };
        };
        let active = workspace.task_skott.active_task().or_else(|| {
            let progress = workspace.task_progress.as_ref()?.current()?;
            let id = progress
                .state
                .as_ref()
                .ok()
                .and_then(|state| state.active.as_ref());
            Some(id.map_or_else(
                || progress.component.clone(),
                |(_, id)| format!("{} / {id}", progress.component),
            ))
        });
        Activity {
            busy: self.batch.is_some()
                || self.poisoned
                || workspace.running.is_some()
                || workspace
                    .skott
                    .as_ref()
                    .is_some_and(|session| session.is_busy())
                || workspace.exclusive.is_some()
                || matches!(
                    workspace.overlay,
                    Some(Overlay::Confirm { .. } | Overlay::RunPolicy { .. })
                ),
            fenced: self.poisoned,
            task: active,
            input_needed: !self.poisoned
                && (workspace.exclusive.is_some()
                    || workspace.needs_input
                    || matches!(
                        workspace.overlay,
                        Some(Overlay::Confirm { .. } | Overlay::RunPolicy { .. })
                    )),
            agent_active: workspace.task_skott.model_active,
            free_agent_active: workspace
                .skott
                .as_ref()
                .is_some_and(|session| session.is_busy()),
            command_agent: (workspace.task_skott_id != 0).then_some(workspace.task_skott_id),
            quit_requested: workspace.quit,
        }
    }

    fn draw(&mut self, view: NativeView, frame: &mut Frame<'_>, area: Rect) -> io::Result<()> {
        let theme = skott::tui::Theme::embedded(&self.display());
        let workspace = self.create_workspace()?;
        match view {
            NativeView::Bark => {
                let width = area.width.saturating_sub(3).max(1);
                if workspace.width != width {
                    workspace.width = width;
                    workspace.dirty = true;
                }
                if workspace.dirty {
                    workspace.rendered = workspace.render_transcript()?;
                    workspace.dirty = false;
                }
                workspace.draw_in(frame, area)
            }
            NativeView::Skott => {
                workspace.prepare_free_agent();
                let app = workspace.free_app();
                app.use_host_theme(theme);
                if app.width != area.width || app.height != area.height {
                    app.resize(area.width, area.height);
                }
                skott::tui::render_in(frame, app, area, true);
                Ok(())
            }
            NativeView::CommandAgent(id) => {
                let live = id == workspace.task_skott_id && workspace.task_skott.feed.is_some();
                let Some(agent) = task_agent(workspace, id) else {
                    frame.render_widget(
                        ratatui::widgets::Paragraph::new(
                            "This Skott session has left the in-memory window.",
                        ),
                        area,
                    );
                    return Ok(());
                };
                let interactive = live && agent.accepts_guidance();
                agent.app.use_host_theme(theme);
                let read_only = (!interactive).then_some(if live {
                    "Read-only: native policy does not currently permit guidance."
                } else {
                    "Recorded view: the command ended; Ctrl+K opens free-form Skott."
                });
                agent.draw(frame, area, interactive, read_only);
                Ok(())
            }
        }
    }

    fn event(&mut self, view: NativeView, event: Event) -> io::Result<bool> {
        self.check_scope()?;
        let batch = self.batch.is_some();
        let poisoned = self.poisoned;
        let permit = match (&self.batch, &self.workspace, &event) {
            (Some(batch), Some(workspace), Event::Key(key))
                if view == NativeView::Bark && key.kind != KeyEventKind::Release =>
            {
                match &workspace.overlay {
                    Some(
                        Overlay::Confirm { arguments, .. } | Overlay::RunPolicy { arguments, .. },
                    ) if matches!(key.code, KeyCode::Char('y' | 'Y')) => {
                        Some(self.check_arguments(&batch.operator, arguments))
                    }
                    None if workspace.needs_input && key.code == KeyCode::Enter => Some(Ok(())),
                    _ => None,
                }
            }
            _ => None,
        };
        if let Some(permit) = permit {
            if poisoned {
                return Err(io::Error::other(
                    "Bark cannot accept input for a fenced handoff",
                ));
            }
            if let Err(error) = permit {
                if let Some(workspace) = &mut self.workspace {
                    workspace.overlay.take();
                }
                self.record_step(Disposition::Failure, json!({"reason": error.to_string()}))?;
                return Err(error);
            }
            self.persist()?;
        }
        let workspace = self.create_workspace()?;
        match event {
            Event::Key(key) if key.kind != KeyEventKind::Release => {
                if view == NativeView::Skott {
                    workspace.agent_key_with_lane(false, key, batch || poisoned)?;
                } else if let NativeView::CommandAgent(id) = view {
                    if id == workspace.task_skott_id && workspace.task_skott.accepts_guidance() {
                        workspace.agent_key(true, key)?;
                    } else if let Some(agent) = task_agent(workspace, id) {
                        agent.app.observer_key(key);
                    }
                } else if workspace.exclusive.is_some() {
                    match key.code {
                        KeyCode::Enter if poisoned => {
                            return Err(io::Error::other("Bark's dispatch lane is fenced"));
                        }
                        KeyCode::Enter => return Ok(true),
                        KeyCode::Esc => {
                            workspace.exclusive.take();
                        }
                        _ => {}
                    }
                } else if workspace.overlay.is_none()
                    && (poisoned
                        || (batch || workspace.running.is_some()) && !workspace.accepting_answers())
                {
                    match key.code {
                        KeyCode::Enter => {
                            workspace.notice =
                                "Bark's dispatch lane is busy or fenced; manual draft preserved."
                                    .into();
                        }
                        KeyCode::Esc => workspace.candidates.clear(),
                        KeyCode::PageUp | KeyCode::PageDown => workspace.key(key, None)?,
                        KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                            if let Some(run) = &mut workspace.running {
                                run.cancel()?;
                                workspace.notice = "Cancellation requested; observed effects remain for review/recovery".into();
                            }
                        }
                        KeyCode::F(1..=7) => workspace.key(key, None)?,
                        _ => {
                            if let Some(input) = &mut workspace.parked_input {
                                input.key(key);
                            } else {
                                workspace.input.key(key);
                            }
                        }
                    }
                } else {
                    workspace.key(key, None)?;
                }
            }
            Event::Paste(text) if view == NativeView::Bark => {
                if !workspace.accepting_answers()
                    && workspace.overlay.is_none()
                    && let Some(input) = &mut workspace.parked_input
                {
                    if !input.insert(&text) {
                        workspace.notice = "Manual draft exceeds the input limit.".into();
                    }
                } else {
                    workspace.paste(&text);
                }
            }
            Event::Paste(text) if view == NativeView::Skott => {
                workspace.free_app().editor.insert_str(&text);
            }
            Event::Paste(text)
                if view == NativeView::CommandAgent(workspace.task_skott_id)
                    && workspace.task_skott.accepts_guidance() =>
            {
                workspace.task_skott.app.editor.insert_str(&text);
            }
            Event::Mouse(mouse)
                if view == NativeView::Bark
                    && workspace.overlay.is_none()
                    && matches!(
                        mouse.kind,
                        MouseEventKind::Down(MouseButton::Left)
                            | MouseEventKind::Drag(MouseButton::Left)
                    ) =>
            {
                let area = workspace.history_area;
                if area.contains((mouse.column, mouse.row).into())
                    && mouse.column == area.right().saturating_sub(1)
                {
                    workspace.seek_history(
                        mouse.row.saturating_sub(area.y + 1),
                        area.height.saturating_sub(2),
                    )?;
                }
            }
            Event::Mouse(mouse)
                if matches!(
                    mouse.kind,
                    MouseEventKind::ScrollUp | MouseEventKind::ScrollDown
                ) =>
            {
                let up = mouse.kind == MouseEventKind::ScrollUp;
                match view {
                    NativeView::Bark => workspace.mouse_scroll(
                        up,
                        workspace
                            .skott_area
                            .contains((mouse.column, mouse.row).into()),
                    )?,
                    NativeView::Skott => workspace.free_app().observer_scroll(up),
                    NativeView::CommandAgent(id) => {
                        if let Some(agent) = task_agent(workspace, id) {
                            agent.app.observer_scroll(up);
                        }
                    }
                }
            }

            _ => {}
        }
        Ok(false)
    }

    fn foreground(&mut self) -> io::Result<Option<Exit>> {
        self.check_scope()?;
        if self.poisoned {
            return Err(io::Error::other("Bark's dispatch lane is fenced"));
        }
        let arguments = self
            .create_workspace()?
            .exclusive
            .take()
            .ok_or_else(|| io::Error::other("No native foreground command is pending"))?;
        if let Some(batch) = &self.batch
            && let Err(error) = self.check_arguments(&batch.operator, &arguments)
        {
            self.record_step(Disposition::Failure, json!({"reason": error.to_string()}))?;
            return Err(error);
        }
        if self.batch.is_some() {
            self.persist()?;
        }
        let workspace = self.create_workspace()?;
        workspace.notice.clear();
        let result = bark::run_foreground(&workspace.command_directory, &arguments);
        match result {
            Ok(status) => {
                workspace.append(&format!("\n\nForeground command: {status}\n\n"))?;
                if let Some(capture) = &mut workspace.delegated {
                    capture.observe(status, false, false);
                }
            }
            Err(error) => {
                if self.batch.is_some() {
                    self.record_step(
                        Disposition::Unknown,
                        json!({"reason":"Exclusive terminal command outcome is unconfirmed"}),
                    )?;
                }
                return Err(error);
            }
        }
        if !self.managed
            && project_at(&self.scope.root)
                .map_err(io::Error::other)?
                .is_some()
        {
            if self.batch.is_some() {
                self.step(true)?;
            }
            return Ok(Some(Exit::Initialized));
        }
        self.check_scope()?;
        Ok(None)
    }
}

fn task_agent(workspace: &mut Workspace, id: u64) -> Option<&mut super::TaskView> {
    if id == workspace.task_skott_id {
        Some(&mut workspace.task_skott)
    } else {
        workspace
            .archived_skott
            .iter_mut()
            .find(|(saved, _)| *saved == id)
            .map(|(_, agent)| agent)
    }
}

struct Owner {
    bark: EmbeddedBark,
    diagnostics: crate::logging::WorkspaceDiagnostics,
    attached: bool,
    fault: Option<io::Error>,
}

impl Owner {
    fn capture_diagnostics(&mut self) -> io::Result<()> {
        if let Some(workspace) = &mut self.bark.workspace {
            let diagnostic = self.diagnostics.drain();
            if !diagnostic.is_empty() {
                workspace.append(&format!(
                    "\n\n### Host diagnostics\n\n{}\n\n",
                    crate::presentation::fence(&diagnostic, "log")
                ))?;
            }
        }
        Ok(())
    }
}

type SessionState = (Mutex<Owner>, Condvar);

pub(crate) struct BarkSession {
    state: Arc<SessionState>,
    worker: Option<JoinHandle<io::Result<()>>>,
}

impl BarkSession {
    pub(crate) fn new(
        scope: Project,
        directory: Project,
        managed: bool,
        diagnostics: crate::logging::WorkspaceDiagnostics,
    ) -> Self {
        Self {
            state: Arc::new((
                Mutex::new(Owner {
                    bark: EmbeddedBark::new(scope, directory, managed),
                    diagnostics,
                    attached: true,
                    fault: None,
                }),
                Condvar::new(),
            )),
            worker: None,
        }
    }

    fn lock(&self) -> io::Result<MutexGuard<'_, Owner>> {
        self.state
            .0
            .lock()
            .map_err(|_| io::Error::other("Native Bark session owner failed"))
    }

    fn start_owner(&mut self) -> io::Result<()> {
        if self.worker.is_none() {
            let state = self.state.clone();
            let dispatch = tracing::dispatcher::get_default(Clone::clone);
            self.worker = Some(
                thread::Builder::new()
                    .name("bark-native-session".into())
                    .spawn(move || {
                        tracing::dispatcher::with_default(&dispatch, || serve_session(&state))
                    })?,
            );
        }
        Ok(())
    }
}

fn serve_session((lock, wake): &SessionState) -> io::Result<()> {
    let failed = |_| io::Error::other("Native Bark session owner failed");
    let mut owner = lock.lock().map_err(failed)?;
    loop {
        let active = (!owner.bark.poisoned && owner.bark.batch.is_some())
            || owner.bark.workspace.as_ref().is_some_and(|work| {
                work.running.is_some()
                    || work.skott.as_ref().is_some_and(|session| session.is_busy())
            });
        let attached = owner.attached;
        if !attached && !active {
            return match owner.fault.take() {
                Some(error) => Err(error),
                None => Ok(()),
            };
        }
        if active {
            if !attached
                && owner
                    .bark
                    .workspace
                    .as_ref()
                    .is_some_and(|work| work.needs_input)
                && let Some(batch) = &mut owner.bark.batch
            {
                batch.input_detached = true;
            }
            if !attached
                && let Some(run) = owner
                    .bark
                    .workspace
                    .as_mut()
                    .and_then(|work| work.needs_input.then_some(()).and(work.running.as_mut()))
            {
                run.close_input();
            }
            if let Err(error) = owner.bark.pump(attached) {
                owner.fault = Some(error);
                owner.bark.poisoned = true;
            }
            owner.capture_diagnostics()?;
            (owner, _) = wake
                .wait_timeout(owner, Duration::from_millis(40))
                .map_err(|_| io::Error::other("Native Bark session owner failed"))?;
        } else {
            owner = wake.wait(owner).map_err(failed)?;
        }
    }
}

impl WorkspaceHost for BarkSession {
    fn poll(&mut self) -> io::Result<Option<HandoffResult>> {
        let mut owner = self.lock()?;
        if let Some(error) = owner.fault.take() {
            return Err(error);
        }
        owner.capture_diagnostics()?;
        owner.bark.poll()
    }

    fn admit(
        &mut self,
        operator: &str,
        previous: Option<&str>,
        handoff: Handoff,
    ) -> io::Result<String> {
        self.start_owner()?;
        let result = self.lock()?.bark.admit(operator, previous, handoff);
        self.state.1.notify_one();
        result
    }

    fn interpreted(&mut self, id: &str) -> io::Result<()> {
        self.lock()?.bark.interpreted(id)
    }

    fn stop(&mut self) -> io::Result<bool> {
        let result = self.lock()?.bark.stop();
        self.state.1.notify_one();
        result
    }

    fn activity(&self) -> Activity {
        self.lock().map_or_else(
            |_| Activity {
                busy: true,
                fenced: true,
                ..Activity::default()
            },
            |owner| owner.bark.activity(),
        )
    }

    fn draw(&mut self, view: NativeView, frame: &mut Frame<'_>, area: Rect) -> io::Result<()> {
        self.lock()?.bark.draw(view, frame, area)
    }

    fn event(&mut self, view: NativeView, event: Event) -> io::Result<bool> {
        self.start_owner()?;
        let result = self.lock()?.bark.event(view, event);
        self.state.1.notify_one();
        result
    }

    fn foreground(&mut self) -> io::Result<Option<Exit>> {
        let result = self.lock()?.bark.foreground();
        self.state.1.notify_one();
        result
    }

    fn initialized(&self) -> bool {
        self.lock().is_ok_and(|owner| owner.bark.initialized)
    }

    fn detach(&mut self) -> io::Result<()> {
        self.lock()?.attached = false;
        self.state.1.notify_one();
        if let Some(worker) = self.worker.take() {
            worker.join().map_err(|_| {
                io::Error::other("Native Bark session owner stopped unexpectedly")
            })??;
        }
        Ok(())
    }

    fn validate_scope(&self) -> io::Result<()> {
        self.lock()?.bark.check_scope()
    }

    fn document(&self, locator: &str) -> io::Result<LocalDocument> {
        self.lock()?.bark.document(locator)
    }

    fn display(&self) -> blad::RenderOptions {
        self.lock().map_or_else(
            |_| blad::RenderOptions::plain(),
            |owner| owner.bark.display(),
        )
    }

    fn selected_profile(&self, name: &str) -> io::Result<sav::registry::ResolvedProfile> {
        let owner = self.lock()?;
        let bark = &owner.bark;
        bark.check_scope()?;
        crate::krona::profile::selected(bark.managed.then_some(bark.scope.root.as_path()), name)
    }

    fn query_catalogue(&self) -> Vec<Value> {
        crate::krona::queries::definitions()
    }

    fn model_text(&self, text: &str) -> String {
        match self.lock() {
            Ok(owner) => journal::redact_text(
                text,
                owner
                    .bark
                    .workspace
                    .as_ref()
                    .map_or(&[], |work| work.redactions.as_slice()),
            ),
            Err(_) => "[Context omitted: native Bark owner is unavailable]".into(),
        }
    }

    fn history(&self) -> io::Result<Vec<String>> {
        self.lock()?.bark.history()
    }

    fn save_history(&mut self, history: &[String]) -> io::Result<()> {
        self.lock()?.bark.save_history(history)
    }
}

impl Drop for BarkSession {
    fn drop(&mut self) {
        if self.worker.is_some()
            && let Err(error) = self.detach()
        {
            tracing::warn!(%error, "could not finish detached Bark work");
        }
    }
}

impl EmbeddedBark {
    fn document(&self, locator: &str) -> io::Result<LocalDocument> {
        self.check_scope()?;
        let source = if let Some(id) = locator.strip_prefix("handoff:") {
            let reader;
            let journal = if let Some(journal) = &self.journal {
                journal
            } else {
                if !Journal::directory(&self.scope, self.managed)?.exists() {
                    return Err(io::Error::new(
                        io::ErrorKind::NotFound,
                        "No retained Bark handoff in this workspace",
                    ));
                }
                reader = Journal::open(&self.scope, self.managed)?;
                &reader
            };
            let record = journal.read(id)?;
            LocalDocument {
                identity: format!("handoff:{id}"),
                name: format!("Recorded Bark handoff · {id}.json").into(),
                text: serde_json::to_string_pretty(&record)?,
                format: Some(blad::InputFormat::parse("json").map_err(io::Error::other)?),
            }
        } else {
            queries::open_local(&self.scope.root, locator)?
        };
        self.check_scope()?;
        Ok(source)
    }

    fn display(&self) -> blad::RenderOptions {
        let preference = self
            .workspace
            .as_ref()
            .map(|work| work.preference)
            .unwrap_or_default();
        render::display_options(
            self.workspace
                .as_ref()
                .map_or(self.theme, |work| work.theme),
            preference,
        )
    }

    fn history(&self) -> io::Result<Vec<String>> {
        self.check_scope()?;
        if !Journal::directory(&self.scope, self.managed)?.exists() {
            return Ok(Vec::new());
        }
        let journal = Journal::open(&self.scope, self.managed)?;
        let mut history = journal.load_history()?;
        if let Some(record) = journal.latest()? {
            let dispositions = record
                .steps
                .iter()
                .map(|step| format!("{:?}", step.disposition))
                .collect::<Vec<_>>()
                .join(", ");
            let sessions = record
                .steps
                .iter()
                .flat_map(|step| &step.sessions)
                .map(|session| format!(" `{session}`"))
                .collect::<String>();
            history.push(format!(
                "**Retained Bark handoff `handoff:{}`:** {}. {} Open the record from F12. No work was started on reopen.{}\n",
                record.id,
                dispositions,
                if record.pending_interpretation {
                    "Interpretation is pending."
                } else if record.settled {
                    "The recorded handoff settled."
                } else {
                    "Live status unobserved; inspect native evidence."
                },
                if sessions.is_empty() { String::new() } else { format!(" Recorded Skott sessions:{sessions}.") }
            ));
        }
        Ok(history)
    }

    fn save_history(&mut self, history: &[String]) -> io::Result<()> {
        let redactions = self
            .workspace
            .as_ref()
            .map(|work| work.redactions.clone())
            .unwrap_or_else(|| {
                crate::config::load(&self.scope.root)
                    .ok()
                    .into_iter()
                    .flat_map(|config| {
                        config
                            .agent
                            .roles
                            .into_values()
                            .chain([
                                config.agent.developer,
                                config.agent.architect,
                                config.agent.security_reviewer,
                            ])
                            .flat_map(|role| role.redaction_values)
                    })
                    .collect()
            });
        self.journal()?.save_history(history, &redactions)
    }
}
