use std::io;
use std::path::Path;

use super::super::{process::Running, storage::Transcript};
use super::{Overlay, Screen, TerminalGuard, Workspace};
use crate::{bark, cli, presentation};

impl Workspace {
    pub(super) fn append_response(&mut self, value: serde_json::Value) -> io::Result<()> {
        self.append_prepared(&self.preference.document(&value, &self.redactions)?)
    }

    pub(super) fn submit(&mut self, terminal: Option<&mut Screen>) -> io::Result<()> {
        if let Some(run) = &mut self.running {
            let answer = self.input.text.trim();
            if answer.len() >= 4 {
                if self.answer_bytes + answer.len() > 64 * 1024 {
                    self.notice =
                        "Native answer limit reached; cancel or close the command input.".into();
                    return Ok(());
                }
                self.answer_bytes += answer.len();
                for stream in &mut self.streams {
                    stream.redact_answer(answer);
                }
            }
            if let Some(capture) = &mut self.delegated {
                capture.operator_input = true;
            }
            run.answer(&self.input.text)?;
            self.input.set("");
            return self
                .append("\n\n_Input supplied to the running command; answer not retained._\n\n");
        }
        let line = self.input.text.trim().to_owned();
        if line.is_empty() {
            return Ok(());
        }
        self.input.set("");
        self.history_index = None;
        self.prefill.begin_submission();
        if self.history.last() != Some(&line) {
            self.history
                .push(presentation::redact(&line, &self.redactions));
            while self.history.len() > 500
                || serde_json::to_string(&self.history)
                    .map_err(io::Error::other)?
                    .len()
                    > 2 * 1_048_576
            {
                self.history.remove(0);
            }
            self.transcript.save_history(&self.history)?;
        }
        self.append(&format!(
            "\n\n---\n\n## Command · operator\n\n{}\n\n",
            presentation::fence(&line, "text")
        ))?;
        self.notice.clear();
        self.last_failed = false;
        self.follow = true;
        let arguments = match bark::command_arguments(&line) {
            Ok(arguments) => arguments,
            Err(error) => {
                self.last_failed = true;
                return self.append_response(error.response());
            }
        };
        self.dispatch(arguments, terminal)
    }

    pub(super) fn dispatch(
        &mut self,
        arguments: Vec<String>,
        terminal: Option<&mut Screen>,
    ) -> io::Result<()> {
        use bark::commands::UtilityCommand;

        let parsed = match bark::parse_arguments(&arguments) {
            Ok(parsed) => parsed,
            Err(error) => {
                self.last_failed = error.exit_code() != 0;
                let response = crate::KvistError::from(error).response();
                if let Some(capture) = &mut self.delegated {
                    capture.observe_parser_response(&response, !self.last_failed);
                }
                return self.append_response(response);
            }
        };
        self.last_arguments = arguments.clone();
        let json = parsed.json;
        let command = parsed.command.map(cli::normalize_run_alias);
        match &command {
            Some(cli::Command::Utility(UtilityCommand::Exit)) => {
                self.request_quit();
                return Ok(());
            }
            Some(cli::Command::Utility(UtilityCommand::Cd { component })) => {
                let project = crate::context::ProjectContext {
                    project_dir: self.project.clone(),
                };
                let focus = match bark::commands::resolve_focus(&project, component.as_deref()) {
                    Ok(focus) => focus,
                    Err(error) => {
                        self.last_failed = true;
                        return self.append_response(error.response());
                    }
                };
                let output = bark::commands::focus_response(&focus);
                self.change_focus(focus.component.map(|path| path.display().to_string()))?;
                return self.append_response(output);
            }
            Some(cli::Command::AuthoringApply { .. }) => {
                return Err(io::Error::other(
                    "internal effect application is not a workspace command",
                ));
            }
            _ if bark::launches_terminal(command.as_ref(), json) => {
                if let Some(terminal) = terminal {
                    return self.foreground(&arguments, terminal);
                }
                self.exclusive = Some(arguments);
                self.notice =
                    "This command needs the foreground terminal. Enter to continue.".into();
                return Ok(());
            }
            _ => {}
        }
        if let Some(prompt) = command.as_ref().and_then(bark::destructive_gate) {
            self.overlay = Some(Overlay::Confirm {
                prompt: prompt.into(),
                arguments,
                scroll: 0,
            });
            return Ok(());
        }
        if let Some(cli::Command::Task {
            command: cli::TaskCommand::Run(run),
        }) = &command
        {
            self.ensure_can_start_command()?;
            let progress =
                match super::RunProgress::new(&self.project, run.component_dir(), run.task_id()) {
                    Ok(progress) => Some(progress),
                    Err(error) => {
                        self.append(&format!(
                            "\n\nTask progress unavailable: {}\n\n",
                            presentation::literal(&error.to_string())
                        ))?;
                        None
                    }
                };
            if !json {
                let project = crate::context::ProjectContext::resolve(Some(&self.project))
                    .map_err(io::Error::other)?;
                if let Some(approval) = crate::task_commands::prepare_run_policy_approval_multi(
                    &project,
                    run.component_dirs_ref(),
                    run.task_ids_ref(),
                )
                .map_err(io::Error::other)?
                {
                    let prompt = presentation::fence(&approval.prompt(), "text");
                    self.overlay = Some(Overlay::RunPolicy {
                        prompt,
                        approval: Box::new(approval),
                        arguments,
                        progress,
                        scroll: 0,
                    });
                    return Ok(());
                }
            }
            return self.start_task_run(arguments, progress);
        }
        if matches!(
            command,
            Some(
                cli::Command::Decision {
                    command: Some(
                        crate::task_commands::decisions::Action::Options { .. }
                            | crate::task_commands::decisions::Action::Discuss { .. }
                            | crate::task_commands::decisions::Action::Plan { .. }
                            | crate::task_commands::decisions::Action::Do { .. }
                            | crate::task_commands::decisions::Action::Apply { .. }
                    ),
                    ..
                } | cli::Command::Task {
                    command: cli::TaskCommand::Plan { .. }
                }
            )
        ) {
            let feed = crate::workspace_feed::Reader::new()?;
            self.start_command(arguments, Some(feed.path()))?;
            self.new_task_agent();
            self.task_skott.feed = Some(feed);
            self.task_skott.shown = true;
            self.task_skott.start_decision();
            return Ok(());
        }
        if matches!(command, Some(cli::Command::Prompt { .. })) {
            let feed = crate::workspace_feed::Reader::new()?;
            self.start_command(arguments, Some(feed.path()))?;
            self.new_task_agent();
            self.task_skott.feed = Some(feed);
            self.task_skott.shown = true;
            return Ok(());
        }
        self.start(arguments)
    }

    /// When a `recover` preview just finished (it shows an approval command but
    /// changed nothing), offer to apply it through the confirm overlay: the
    /// original arguments rerun with `--yes`, which approves the exact preview.
    pub(super) fn recover_preview_confirm(&self, label: Option<&str>) -> Option<Overlay> {
        let label = label?;
        if !label.starts_with("recover") {
            return None;
        }
        // Already applying, not previewing.
        if self
            .last_arguments
            .iter()
            .any(|argument| argument == "--yes" || argument == "--approve")
        {
            return None;
        }
        let segment = self.transcript.latest();
        let output = self.transcript.read(segment).ok()?;
        if !output.contains("To apply this recovery, run:") {
            return None;
        }
        let mut arguments = self.last_arguments.clone();
        arguments.push("--yes".to_owned());
        Some(Overlay::Confirm {
            prompt: format!("Apply the `{label}` recovery just shown? [y/N]"),
            arguments,
            scroll: 0,
        })
    }

    fn foreground(&mut self, arguments: &[String], terminal: &mut Screen) -> io::Result<()> {
        self.ensure_can_start_command()?;
        TerminalGuard::restore()?;
        let result = bark::run_foreground(&self.command_directory, arguments);
        TerminalGuard::activate()?;
        *terminal = Screen::new(ratatui::backend::CrosstermBackend::new(io::stdout()))?;
        let status = result?;
        self.last_failed = !status.success();
        self.refresh();
        self.append(&format!("\n\nForeground command: {status}\n\n"))
    }

    pub(super) fn start_task_run(
        &mut self,
        arguments: Vec<String>,
        progress: Option<super::RunProgress>,
    ) -> io::Result<()> {
        self.commit_frequency = Some(
            crate::config::load(&self.project)
                .map_err(io::Error::other)?
                .task_run
                .commit,
        );
        let feed = crate::workspace_feed::Reader::new()?;
        self.start_command(arguments, Some(feed.path()))?;
        self.new_task_agent();
        self.task_skott.feed = Some(feed);
        self.task_skott.shown = true;
        self.task_progress = progress;
        Ok(())
    }

    pub(super) fn start(&mut self, arguments: Vec<String>) -> io::Result<()> {
        self.start_command(arguments, None)
    }

    pub(super) fn ensure_can_start_command(&self) -> io::Result<()> {
        if self.running.is_some() {
            return Err(io::Error::other(
                "wait for the running command before starting another command",
            ));
        }
        if self.skott.as_ref().is_some_and(|skott| skott.is_busy()) {
            return Err(io::Error::other(
                "wait for the active free-form Skott turn or cancel it before starting a Kvist command",
            ));
        }
        Ok(())
    }

    fn start_command(&mut self, arguments: Vec<String>, feed: Option<&Path>) -> io::Result<()> {
        self.ensure_can_start_command()?;
        self.capture_failed = false;
        self.answer_bytes = 0;
        self.needs_input = false;
        self.input_feed = if self.embedded && feed.is_none() {
            Some(crate::workspace_feed::Reader::new()?)
        } else {
            None
        };
        let feed = feed.or_else(|| {
            self.input_feed
                .as_ref()
                .map(crate::workspace_feed::Reader::path)
        });
        self.follow = true;
        // The stream resolves the format per command: an explicit
        // `--format` in the typed line wins for that command only,
        // then `KVIST_FORMAT`, then the stored preference. A
        // malformed flag is a parse error the child reports as a
        // structured response; resolving here only picks the
        // presentation of whatever the child emits.
        let explicit_format = arguments
            .iter()
            .skip_while(|argument| argument.as_str() != "--format")
            .nth(1)
            .and_then(|value| crate::output_format::OutputFormat::parse(value).ok());
        let resolved = self
            .preference
            .resolve(explicit_format)
            .unwrap_or(self.preference);
        self.streams = std::array::from_fn(|index| {
            super::super::process::Stream::with_preference(
                self.redactions.clone(),
                index == 0,
                resolved,
            )
        });
        self.running = Some(Running::spawn_with_feed(
            &self.command_directory,
            &arguments,
            feed,
            self.authored_prompt.take(),
        )?);
        if self.embedded && self.parked_input.is_none() {
            self.parked_input = Some(std::mem::take(&mut self.input));
        }
        self.notice = if self.delegated.is_some() {
            "Running; Ctrl+C cancels.".into()
        } else {
            "Running; Ctrl+C cancels. Input answers the command (answers are not retained).".into()
        };
        Ok(())
    }

    pub(super) fn change_focus(&mut self, focus: Option<String>) -> io::Result<()> {
        if self.running.is_some() {
            return Err(io::Error::other(
                "wait for the running command before switching component",
            ));
        }
        let scope = match &focus {
            Some(component) => {
                let project = crate::context::ProjectContext {
                    project_dir: self.project.clone(),
                };
                let component = project
                    .resolve_component(Some(Path::new(component)))
                    .map_err(io::Error::other)?;
                project
                    .component_path(&component)
                    .map_err(io::Error::other)?
            }
            None => self.project.clone(),
        };
        let mut preferences = self.preferences.clone();
        if let Some(component) = &focus {
            preferences.visit(component);
        }
        if scope.join(".kvist/transcript") != self.transcript.directory {
            let transcript = Transcript::open(&scope)?;
            let history = transcript.history()?;
            let segment = transcript.latest();
            let source = transcript.read(segment)?;
            preferences.save(&self.project)?;
            self.transcript = transcript;
            self.history = history;
            self.segment = segment;
            self.source = source;
        } else {
            preferences.save(&self.project)?;
        }
        self.preferences = preferences;
        self.command_directory = scope;
        *self
            .focus
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = focus;
        self.prefill.begin_submission();
        self.input.set("");
        self.history_index = None;
        self.history_draft.clear();
        self.follow = true;
        self.scroll = 0;
        self.horizontal = 0;
        self.refresh();
        self.append(&format!(
            "\n\n# Focus: {}\n\n",
            presentation::literal(self.focus().as_deref().unwrap_or("(project)"))
        ))
    }

    pub(super) fn set_theme(&mut self, value: &str) -> io::Result<()> {
        if self.running.is_some() {
            return Err(io::Error::other(
                "wait for the running command before changing appearance settings",
            ));
        }
        super::super::storage::private_directory(&self.project.join(".kvist"))?;
        let theme = bark::commands::set_theme(&self.project, value).map_err(io::Error::other)?;
        self.theme = theme;
        self.dirty = true;
        self.append(&format!(
            "\n\n**Theme:** {}\n\n",
            presentation::literal(&theme.name())
        ))
    }
}

pub(super) fn view_help() -> String {
    super::bindings::help()
}
