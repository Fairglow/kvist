//! Kvist Interactive Workspace Shell implementation.
//!
//! The shell is a reedline line editor hosting a Kvist-specific completer.
//! Static completion (verbs, flags, enum literals) is derived from the same
//! clap command surface the parser uses, plus the shell builtins; dynamic
//! completion (component paths, task IDs, attempt IDs, model names, the
//! active branch) is resolved in memory from a [`DynamicState`] snapshot that
//! is refreshed after every command so completions always track the durable
//! project state.
//!
//! **Commands as Primary:** Standard user inputs are parsed directly as commands
//! (e.g. `task run`, `component validate`). No artificial prefix (like `/` or `:`)
//! is required.
//!
//! **Builtins:** `cd`, `tasks`, `run`, `help`, `last`, `history`, `journal`,
//! `locks`, and `exit`/`quit` are dispatched before a line is re-parsed by
//! clap. `cd` remembers the current component for the builtins, the prompt,
//! and completion ordering; `run` without a task executes the next ready task.
//!
//! **Prompt Authoring:** Raw prompt authoring is an explicit action: typing
//! `prompt <task_id>` opens an external editor (respecting `$VISUAL`/`$EDITOR`)
//! seeded with the task's context, then validates, displays, and submits the
//! result only after explicit confirmation.
//!
//! **Output Streaming & Link Replacement:** During sandboxed model execution,
//! transient progress is displayed on stderr alongside a progress spinner.
//! Once execution completes, ANSI escape sequences clear the raw progress line,
//! replacing it with:
//! 1. The prompt block
//! 2. A clickable link to the raw execution log (`Logs: ./.kvist/logs/...`)
//! 3. The clean, finalized command result
//!
//! **Terminal Output Pagination:** All output is passed through a pager wrapper
//! using the `minus` crate, ensuring large component trees, long logs, and complex
//! status tables are paginated cleanly without buffer overflows or color loss.
//!
//! **Session Journal:** The shell maintains an append-only session journal at
//! `.kvist/session.log` that records final command inputs, execution
//! results, and log links. Transient progress states are excluded. The editor
//! history is reedline's file-backed history at `.kvist/history`.

mod completion;
mod journal;
mod locks;
mod pager;
mod prefill;
mod prompt_editor;
mod runs;
mod scroll_pager;
mod state;
mod status;
mod stream;
mod style;
mod theme;
mod tree;
pub(crate) mod tui;

use std::borrow::Cow;
use std::io::{self, BufRead, IsTerminal, Write};
use std::path::{Component as PathComponent, Path, PathBuf};
use std::sync::{Arc, Mutex};

use reedline::{
    DefaultHinter, Emacs, Hinter, IdeMenu, KeyCode, KeyModifiers, MenuBuilder, Prompt,
    PromptEditMode, PromptHistorySearch, Reedline, ReedlineEvent, ReedlineMenu, Signal,
    default_emacs_keybindings,
};

use clap::Parser;

use crate::{
    KvistError, Result, cli, task_commands,
    task_queue::{self, TaskKind, TaskStatus},
};
use sav::split_raw_command;

use completion::KvistCompleter;
pub use journal::{JournalEntry, SESSION_JOURNAL, SessionJournal, display_session_status};
pub use pager::display_output;
use prefill::ComponentPrefill;
pub use prompt_editor::{
    build_prompt_seed, edit_prompt_with_seed, print_prompt_block, prompt_editor_command,
};
pub use runs::RecentRun;
pub use state::DynamicState;
pub use status::{StatusContext, key_hints, print_welcome_banner, short_prompt, status_bar_label};
pub use stream::{AgentFeedback, ProgressSpinner, StreamManager};
pub use style::{Theme, report_error, separator_rule};
pub use theme::Preference;
use tree::build_root;

/// Name of the completion menu registered with the line editor.
const COMPLETION_MENU: &str = "kvist_completion";

/// The visible columns reserved for the short prompt when sizing the
/// key-hint ghost text: covers `kvist <component>/ (<branch>) ✘ ❯ ` with a
/// long branch and component. The current status badge's width is subtracted
/// on top, so the hint ends before the badge and the badge is never hidden.
const KEY_HINT_PROMPT_RESERVE: usize = 30;

/// The shell prompt: a single separator rule between the output and the
/// input, then the status prompt; the key hints ride the input line as ghost
/// text (reedline renders nothing below the input, so the hints use the
/// standard placeholder position) and the status badge sits on the input
/// line's right edge.
struct KvistPrompt {
    theme: Theme,
    branch: Option<String>,
    component: Option<String>,
    failed: bool,
    status_label: String,
}

impl Prompt for KvistPrompt {
    fn render_prompt_left(&self) -> Cow<'_, str> {
        let width = style::terminal_size().map(|(width, _)| width).unwrap_or(80);
        Cow::Owned(format!(
            "{}\n{}",
            separator_rule(self.theme, width),
            short_prompt(
                self.theme,
                self.branch.as_deref(),
                self.component.as_deref(),
                self.failed,
            )
        ))
    }

    fn render_prompt_right(&self) -> Cow<'_, str> {
        Cow::Owned(self.status_label.clone())
    }

    fn render_prompt_indicator(&self, _mode: PromptEditMode) -> Cow<'_, str> {
        Cow::Borrowed("")
    }

    fn render_prompt_multiline_indicator(&self) -> Cow<'_, str> {
        Cow::Borrowed("")
    }

    fn render_prompt_history_search_indicator(
        &self,
        _history_search: PromptHistorySearch,
    ) -> Cow<'_, str> {
        Cow::Borrowed("")
    }

    /// The status badge belongs on the input line, not the separator rule.
    fn right_prompt_on_last_line(&self) -> bool {
        true
    }
}

/// The line editor's hint source: the default completion ghost, and — on an
/// empty buffer — the most important key hints, sized so they end before the
/// right-hand status badge (reedline drops the badge whenever it would
/// overlap the hint line), and always fit the line without truncation.
struct KvistHinter {
    theme: Theme,
    inner: DefaultHinter,
    badge_width: Arc<Mutex<usize>>,
}

impl Hinter for KvistHinter {
    fn handle(
        &mut self,
        line: &str,
        pos: usize,
        history: &dyn reedline::History,
        use_ansi_coloring: bool,
        cwd: &str,
    ) -> String {
        let hint = self
            .inner
            .handle(line, pos, history, use_ansi_coloring, cwd);
        if !hint.is_empty() {
            return hint;
        }
        if line.is_empty() {
            let width = style::terminal_size().map(|(width, _)| width).unwrap_or(80);
            let badge = *self
                .badge_width
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            return key_hints(
                self.theme,
                width
                    .saturating_sub(KEY_HINT_PROMPT_RESERVE)
                    .saturating_sub(badge),
            );
        }
        String::new()
    }

    fn complete_hint(&self) -> String {
        self.inner.complete_hint()
    }

    fn next_hint_token(&self) -> String {
        self.inner.next_hint_token()
    }
}

/// Truncates text to a maximum character count, adding an ellipsis if needed.
pub(crate) fn truncate(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        text.to_owned()
    } else {
        let mut truncated: String = text.chars().take(max_chars.saturating_sub(3)).collect();
        truncated.push_str("...");
        truncated
    }
}

/// The outcome of handling one shell line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LoopAction {
    /// Keep the REPL running.
    Continue,
    /// Leave the REPL.
    Exit,
}

/// Builds a journal entry for a command line and a result summary.
fn journal_entry(command: &str, result: &str) -> JournalEntry {
    JournalEntry {
        timestamp: chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string(),
        command: command.to_owned(),
        result: result.to_owned(),
    }
}

/// One interactive session: the project root, its append-only journal, the
/// stream manager, the resolved theme, the current-component focus shared
/// with completion, and the last command's exit state for the prompt.
pub(crate) struct Shell {
    project_dir: PathBuf,
    journal: SessionJournal,
    stream_manager: StreamManager,
    theme: Theme,
    /// The current component (via `cd`), shared with the completer so it can
    /// be reordered without rebuilding the line editor.
    focus: Arc<Mutex<Option<String>>>,
    /// Whether the last executed command failed; the next prompt shows the
    /// failure marker until a command succeeds.
    last_failed: bool,
}

impl Shell {
    /// Creates a shell session for one project directory.
    pub(crate) fn new(project_dir: &Path, focus: Arc<Mutex<Option<String>>>, theme: Theme) -> Self {
        Self {
            project_dir: project_dir.to_path_buf(),
            journal: SessionJournal::new(project_dir),
            stream_manager: StreamManager::new(project_dir, theme),
            theme,
            focus,
            last_failed: false,
        }
    }

    /// Records the exit state of the last handled line for the prompt.
    fn note(&mut self, failed: bool) {
        self.last_failed = failed;
    }

    /// The current component focus, when one is set.
    pub(crate) fn current_component(&self) -> Option<String> {
        self.focus.lock().ok().and_then(|guard| guard.clone())
    }

    /// Handles one shell line, never returning an error: every failure mode
    /// is reported to the user and the session continues.
    pub(crate) fn handle_line(
        &mut self,
        line: &str,
        history: &dyn reedline::History,
    ) -> LoopAction {
        // Pasted content arrives as a single Signal::Success with embedded
        // newlines. Split it into individual commands so each line is
        // processed separately rather than treating the whole paste as one
        // command (which would fail to parse or run partial commands).
        if line.contains('\n') {
            let mut result = LoopAction::Continue;
            for part in line.split('\n') {
                let part_line = part.trim().to_owned();
                if part_line.is_empty() {
                    continue;
                }
                // Recurse to handle each line; if any says exit, propagate.
                if self.handle_line(&part_line, history) == LoopAction::Exit {
                    result = LoopAction::Exit;
                    break;
                }
            }
            return result;
        }

        let line = line.trim().to_owned();
        if line.is_empty() {
            return LoopAction::Continue;
        }
        if line == "exit" || line == "quit" {
            return LoopAction::Exit;
        }

        let (program, arguments) = match split_raw_command(&line) {
            Ok(split) => split,
            Err(error) => {
                report_error(self.theme, &error.to_string());
                self.journal.append(journal_entry(&line, "syntax error"));
                self.note(true);
                return LoopAction::Continue;
            }
        };

        match program.as_str() {
            "settings" if arguments.is_empty() => {
                display_output(
                    "# Settings\n\nThe settings overlay requires the full-screen workspace. In this terminal use `theme`, `agent role`, and `cd` commands.",
                );
                self.journal
                    .append(journal_entry(&line, "settings guidance"));
                self.note(false);
            }
            "journal" => {
                display_session_status(self.theme, &self.journal);
                self.journal.append(journal_entry(&line, "shown"));
                self.note(false);
            }
            "history" => {
                self.handle_history(&arguments, &line, history);
            }
            "help" => match arguments.len() {
                0 => {
                    display_output(&render_help(self.theme));
                    self.journal.append(journal_entry(&line, "shown"));
                    self.note(false);
                }
                1 => {
                    let (text, failed) = crate::help::render_named(&arguments[0]);
                    if failed {
                        report_error(self.theme, &text);
                        self.journal.append(journal_entry(&line, "usage hint"));
                        self.note(true);
                    } else {
                        display_output(&text);
                        self.journal.append(journal_entry(&line, "shown"));
                        self.note(false);
                    }
                }
                _ => {
                    report_error(self.theme, "usage: help [concepts|lifecycle|task-states]");
                    self.journal.append(journal_entry(&line, "usage hint"));
                    self.note(true);
                }
            },
            "cd" => {
                self.handle_cd(&arguments, &line);
            }
            "tasks" => {
                self.handle_tasks(&arguments, &line);
            }
            "run" => {
                self.handle_run(&arguments, &line);
            }
            "last" => {
                self.handle_last(&arguments, &line);
            }
            "locks" if arguments.is_empty() || arguments == ["clean"] => {
                handle_locks(self.theme, !arguments.is_empty(), &self.journal);
                self.note(false);
            }
            "locks" => {
                report_error(self.theme, "usage: locks [clean]");
                self.journal.append(journal_entry(&line, "usage hint"));
                self.note(true);
            }
            "theme" => {
                let args: Vec<&str> = arguments.iter().map(String::as_str).collect();
                match args.as_slice() {
                    [] | ["list"] => {
                        let width = style::terminal_size()
                            .map(|(width, _)| width)
                            .unwrap_or(100);
                        display_output(&theme::render_theme_overview(self.theme, width));
                        self.journal.append(journal_entry(&line, "shown"));
                        self.note(false);
                    }
                    ["set", name] => {
                        self.handle_theme_set(name, &line);
                    }
                    _ => {
                        report_error(
                            self.theme,
                            "usage: theme | theme list | theme set <NAME|PATH> — previews all themes",
                        );
                        self.journal.append(journal_entry(&line, "usage hint"));
                        self.note(true);
                    }
                }
            }
            // In the interactive shell REPL, bare 'status' and 'overview'
            // display the human-friendly project overview; anything with
            // arguments is the real CLI command.
            "status" | "overview" if arguments.is_empty() => {
                self.handle_overview(&line);
            }
            // `prompt` is an explicit, high-signal authoring action and never
            // falls through to the CLI parser (an unknown task must not run
            // as prompt text).
            "prompt" => match arguments.len() {
                0 => {
                    report_error(
                        self.theme,
                        "usage: prompt <TASK_ID> — opens your editor seeded with the task context",
                    );
                    self.journal.append(journal_entry(&line, "usage hint"));
                    self.note(true);
                }
                1 => {
                    self.handle_prompt_authoring(&line, &arguments[0]);
                }
                _ => {
                    self.dispatch(&line);
                }
            },
            _ => {
                self.dispatch(&line);
            }
        }
        LoopAction::Continue
    }

    /// Shows the human-friendly project overview for bare `status`/`overview`.
    fn handle_overview(&mut self, line: &str) {
        let result = (|| {
            let inspection = crate::project_state::inspect(&self.project_dir)?;
            Ok::<String, KvistError>(crate::status::render_summary_markdown(&inspection, false))
        })();
        match result {
            Ok(text) => {
                display_output(&text);
                self.journal
                    .append(journal_entry(line, &truncate(&text, 100)));
                self.note(false);
            }
            Err(error) => {
                let _ = error.print();
                self.journal.append(journal_entry(line, "error"));
                self.note(true);
            }
        }
    }

    /// `theme set <NAME|PATH>`: switch the session theme and persist the
    /// preference to `.kvist/theme`. A path loads that spec file; a name
    /// resolves against the built-ins and the user theme file.
    fn handle_theme_set(&mut self, value: &str, line: &str) -> LoopAction {
        // Every preference variant resolves to a theme; a path preference
        // that cannot be loaded reports the error and continues the loop,
        // so the match below is total and needs no fallback.
        let new_theme = match theme::match_preference(value) {
            Preference::Dark => Theme::dark(),
            Preference::Light => Theme::light(),
            Preference::Named(id) => Theme::by_id(id),
            Preference::Path(path) => match theme::load_theme_file(&path) {
                Ok(id) => Theme::by_id(id),
                Err(error) => {
                    report_error(self.theme, &error.to_string());
                    self.journal
                        .append(journal_entry(line, "theme load failed"));
                    self.note(true);
                    return LoopAction::Continue;
                }
            },
        };
        if let Err(error) = theme::save_preference(&self.project_dir, value) {
            report_error(self.theme, &error.to_string());
            self.journal
                .append(journal_entry(line, "theme persist failed"));
            self.note(true);
            return LoopAction::Continue;
        }
        self.theme = new_theme;
        self.stream_manager.set_theme(new_theme);
        println!(
            "{}",
            new_theme.bold(&format!("Theme set to: {}", new_theme.name()))
        );
        println!(
            "{}",
            new_theme.dim("(persisted to .kvist/theme; `theme` previews all themes)")
        );
        self.journal
            .append(journal_entry(line, &format!("theme={}", new_theme.name())));
        self.note(false);
        LoopAction::Continue
    }

    /// `cd [COMPONENT_DIR]`: remember the current component for the builtins,
    /// the prompt, and completion ordering.
    fn handle_cd(&mut self, args: &[String], line: &str) -> LoopAction {
        let known = DynamicState::load(&self.project_dir).components().to_vec();
        match resolve_cd(args, &known) {
            CdOutcome::Project => {
                if let Ok(mut guard) = self.focus.lock() {
                    *guard = None;
                }
                println!("Component: {}", self.theme.bold("(project)"));
                self.journal.append(journal_entry(line, "(project)"));
                self.note(false);
            }
            CdOutcome::Set(component) => {
                if let Ok(mut guard) = self.focus.lock() {
                    *guard = Some(component.clone());
                }
                println!("Component: {}", self.theme.bold(&component));
                self.journal.append(journal_entry(line, &component));
                self.note(false);
            }
            CdOutcome::Unknown { requested, known } => {
                if known.is_empty() {
                    report_error(self.theme, "no components discovered in this project");
                } else {
                    report_error(
                        self.theme,
                        &format!(
                            "unknown component `{requested}`; known: {}",
                            known.join(", ")
                        ),
                    );
                }
                self.journal
                    .append(journal_entry(line, "unknown component"));
                self.note(true);
            }
            CdOutcome::Invalid(requested) => {
                report_error(
                    self.theme,
                    &format!(
                        "`{requested}` is not a valid component path (use a relative path or `.`)"
                    ),
                );
                self.journal
                    .append(journal_entry(line, "invalid component path"));
                self.note(true);
            }
            CdOutcome::Usage => {
                report_error(self.theme, "usage: cd [COMPONENT_DIR]");
                self.journal.append(journal_entry(line, "usage hint"));
                self.note(true);
            }
        }
        LoopAction::Continue
    }

    /// `tasks [COMPONENT_DIR] [--status STATUS]`: a compact task table.
    fn handle_tasks(&mut self, args: &[String], line: &str) -> LoopAction {
        let parsed = match parse_tasks_args(args) {
            Ok(parsed) => parsed,
            Err(message) => {
                report_error(self.theme, &message);
                self.journal.append(journal_entry(line, "usage hint"));
                self.note(true);
                return LoopAction::Continue;
            }
        };
        let hint = parsed.component.as_deref().and_then(|requested| {
            component_focus_hint(self.current_component().as_deref(), requested)
        });
        let component = parsed
            .component
            .or_else(|| self.current_component())
            .unwrap_or_else(|| ".".to_owned());
        if let Some(hint) = hint {
            println!("{}", self.theme.dim(&hint));
        }
        let state = DynamicState::load(&self.project_dir);
        if !state.components().iter().any(|c| c == &component) {
            let known = state.components().join(", ");
            if known.is_empty() {
                report_error(self.theme, "no components discovered in this project");
            } else {
                report_error(
                    self.theme,
                    &format!("unknown component `{component}`; known: {known}"),
                );
            }
            self.journal
                .append(journal_entry(line, "unknown component"));
            self.note(true);
            return LoopAction::Continue;
        }
        let Some(scope) = state.scopes.get(&component) else {
            println!("No readable task queue in `{component}`.");
            self.journal.append(journal_entry(line, "no queue"));
            self.note(false);
            return LoopAction::Continue;
        };
        let next_ready = task_queue::next_ready_task_id(&scope.tasks);
        let visible = task_queue::current_phases(&scope.tasks);
        let total = visible.len();
        let ready_ids = task_queue::ready_task_ids(&scope.tasks);
        // Ready tasks are the default view; `--all` or an explicit `--status`
        // lists the rest. The full count is always reported so hidden tasks are
        // never silently dropped.
        let ready_only = !parsed.all && parsed.status.is_none();
        let rows: Vec<TaskRow> = visible
            .into_iter()
            .filter(|task| {
                if ready_only {
                    ready_ids.iter().any(|id| id == task.public_id())
                } else {
                    parsed.status.is_none_or(|s| s == task.status)
                }
            })
            .map(|task| TaskRow {
                id: task.public_id().to_owned(),
                status: task.status,
                kind: task.kind,
                title: task.title.clone(),
                blocked_reason: task.blocked_reason.clone(),
                next: next_command_for(task, &scope.tasks, &component),
            })
            .collect();
        display_output(&render_tasks(
            self.theme,
            &component,
            &rows,
            next_ready.as_deref(),
            total,
            ready_only,
        ));
        self.journal
            .append(journal_entry(line, &format!("{} tasks", rows.len())));
        self.note(false);
        LoopAction::Continue
    }

    /// `run [COMPONENT_DIR [TASK_ID]]`: one task or continuous work.
    fn handle_run(&mut self, args: &[String], line: &str) -> LoopAction {
        let (requested_component, task) = match parse_run_args(args) {
            Ok(parsed) => parsed,
            Err(message) => {
                report_error(self.theme, &message);
                self.journal.append(journal_entry(line, "usage hint"));
                self.note(true);
                return LoopAction::Continue;
            }
        };
        let mut command = "task run".to_owned();
        if let Some(component) = requested_component {
            if let Some(hint) =
                component_focus_hint(self.current_component().as_deref(), &component)
            {
                println!("{}", self.theme.dim(&hint));
            }
            command.push(' ');
            command.push_str(&task_commands::decisions::shell_token(&component));
            if let Some(task) = task {
                command.push(' ');
                command.push_str(&task_commands::decisions::shell_token(&task));
            }
        }
        self.dispatch_labeled(&command, line);
        LoopAction::Continue
    }

    /// `last [COUNT]`: recent agent runs with tokens and log links.
    fn handle_last(&mut self, args: &[String], line: &str) -> LoopAction {
        let count = match parse_count("last", args, 10) {
            Ok(count) => count,
            Err(message) => {
                report_error(self.theme, &message);
                self.journal.append(journal_entry(line, "usage hint"));
                self.note(true);
                return LoopAction::Continue;
            }
        };
        let runs = runs::scan_recent_runs(&self.project_dir, count);
        display_output(&render_recent_runs(self.theme, &runs, &self.project_dir));
        self.journal
            .append(journal_entry(line, &format!("{} runs", runs.len())));
        self.note(false);
        LoopAction::Continue
    }

    /// `history [COUNT]`: the editor's own history (what up-arrow recalls).
    fn handle_history(
        &mut self,
        args: &[String],
        line: &str,
        history: &dyn reedline::History,
    ) -> LoopAction {
        let count = match parse_count("history", args, 20) {
            Ok(count) => count,
            Err(message) => {
                report_error(self.theme, &message);
                self.journal.append(journal_entry(line, "usage hint"));
                self.note(true);
                return LoopAction::Continue;
            }
        };
        let query = reedline::SearchQuery {
            direction: reedline::SearchDirection::Backward,
            start_time: None,
            end_time: None,
            start_id: None,
            end_id: None,
            limit: Some(count as i64),
            filter: reedline::SearchFilter::anything(None),
        };
        match history.search(query) {
            Ok(items) if items.is_empty() => {
                println!("Editor history: (empty)");
                self.journal.append(journal_entry(line, "empty"));
                self.note(false);
            }
            Ok(items) => {
                let mut text = format!("Editor history ({} most recent):\n", items.len());
                for (i, item) in items.iter().enumerate() {
                    text.push_str(&format!(
                        "  {}. {}\n",
                        self.theme.dim(&format!("{i}")),
                        item.command_line
                    ));
                }
                display_output(&text);
                self.journal
                    .append(journal_entry(line, &format!("{} lines", items.len())));
                self.note(false);
            }
            Err(error) => {
                report_error(
                    self.theme,
                    &format!("could not read editor history: {error}"),
                );
                self.journal.append(journal_entry(line, "history error"));
                self.note(true);
            }
        }
        LoopAction::Continue
    }

    /// Runs the `prompt <task_id>` editor flow without ever killing the
    /// session; submission requires explicit confirmation.
    fn handle_prompt_authoring(&mut self, line: &str, task_id: &str) -> LoopAction {
        let command = match prompt_editor_command(&self.project_dir, task_id) {
            Ok(Some(command)) => command,
            Ok(None) => {
                report_error(
                    self.theme,
                    &format!(
                        "no such task `{task_id}`. Try `tasks` to list tasks or `overview` for project status."
                    ),
                );
                self.journal.append(journal_entry(line, "no such task"));
                self.note(true);
                return LoopAction::Continue;
            }
            Err(error) => {
                let _ = error.print();
                self.journal.append(journal_entry(line, "editor error"));
                self.note(true);
                return LoopAction::Continue;
            }
        };

        // The prompt block is already displayed; running the agent still
        // needs explicit consent.
        if !confirm("Submit this prompt and start the agent run? [y/N] ") {
            println!("Prompt submission cancelled.");
            self.journal.append(journal_entry(line, "prompt cancelled"));
            self.note(false);
            return LoopAction::Continue;
        }

        let spinner = self.stream_manager.start_spinner("authoring prompt");
        self.stream_manager.print_prompt_stage(line);
        self.stream_manager.print_working_stage();
        let result = cli::execute(Some(command), false);
        spinner.stop();
        // A free prompt run records no trajectory, so there is nothing to correlate.
        self.stream_manager
            .print_result_stage(&result, &stream::FeedbackTarget::None);

        let summary = match &result {
            Ok(out) => truncate(&out.to_string(), 100),
            Err(err) => truncate(&err.to_string(), 100),
        };
        self.journal.append(journal_entry(line, &summary));
        self.note(result.is_err());
        LoopAction::Continue
    }

    /// Dispatches a command line through the CLI, handling streaming,
    /// paging, confirmation gates, and journaling. Total: every failure is
    /// reported and the session continues.
    fn dispatch(&mut self, line: &str) {
        self.dispatch_labeled(line, line);
    }

    /// Dispatches `command_line` while journaling `journal_line` (used by
    /// builtins that synthesize a CLI command, e.g. `run` → `task run`).
    fn dispatch_labeled(&mut self, command_line: &str, journal_line: &str) {
        let (program, arguments) = match split_raw_command(command_line) {
            Ok(split) => split,
            Err(error) => {
                report_error(self.theme, &error.to_string());
                self.journal
                    .append(journal_entry(journal_line, "syntax error"));
                self.note(true);
                return;
            }
        };

        let mut full_args: Vec<String> = vec!["kvist".to_owned(), program.clone()];
        full_args.extend(arguments.iter().cloned());

        let parsed = match cli::Cli::try_parse_from(&full_args) {
            Ok(parsed) => parsed,
            Err(error) => {
                let _ = error.print();
                self.journal
                    .append(journal_entry(journal_line, "syntax error"));
                self.note(true);
                return;
            }
        };
        let Some(mut cmd) = parsed.command else {
            println!("tip: run `help` for the command list, or `status` for where you stand");
            self.journal
                .append(journal_entry(journal_line, "empty command"));
            self.note(false);
            return;
        };

        if matches!(cmd, cli::Command::Shell { .. }) {
            println!("You are already in an active Kvist shell.");
            self.journal
                .append(journal_entry(journal_line, "already in shell"));
            self.note(false);
            return;
        }

        // The shell's `cd` focus stands in for an omitted COMPONENT_DIR so
        // that `cd maerg` followed by `task next` targets `maerg`, exactly
        // as `cd maerg && kvist task next` does in the regular CLI.
        inject_command_focus(&mut cmd, self.current_component().as_deref());

        // Destructive operations require an explicit in-shell confirmation.
        if let Some(gate) = destructive_gate(&cmd)
            && !confirm(&format!("confirm {gate}? [y/N] "))
        {
            println!("Operation cancelled.");
            self.journal
                .append(journal_entry(journal_line, "confirmation declined"));
            self.note(false);
            return;
        }

        if !parsed.json
            && cli::can_prompt_for_run_policy()
            && let cli::Command::Task {
                command:
                    cli::TaskCommand::Run {
                        component_dir,
                        task_id,
                        ..
                    },
            } = &cmd
        {
            let approval = crate::context::ProjectContext::resolve(Some(&self.project_dir))
                .and_then(|project| {
                    cli::confirm_run_policy(&project, component_dir.as_deref(), task_id.as_deref())
                });
            match approval {
                Ok(true) => {}
                Ok(false) => {
                    let message = KvistError::TaskRunApprovalDeclined.to_string();
                    println!("{message}");
                    self.journal.append(journal_entry(journal_line, &message));
                    self.note(false);
                    return;
                }
                Err(error) => {
                    let _ = error.print();
                    self.journal
                        .append(journal_entry(journal_line, &error.to_string()));
                    self.note(true);
                    return;
                }
            }
        }

        let streaming = is_streaming_command(&cmd);
        let interactive = is_interactive_command(&cmd);
        // Capture the run's task before moving the command, for feedback
        // correlation with the run's own trajectory.
        let run_task_id = match &cmd {
            cli::Command::Task {
                command: cli::TaskCommand::Run { task_id, .. },
            } => task_id.clone(),
            _ => None,
        };
        if streaming {
            if let cli::Command::Task {
                command: cli::TaskCommand::Run { ref mut stream, .. },
            } = cmd
            {
                *stream = true;
            }
            self.stream_manager.print_prompt_stage(command_line);
            self.stream_manager.print_working_stage();
        }

        // A spinner with elapsed time covers slow background work so it is
        // visibly progressing rather than hung. Interactive commands drive their
        // own prompt (a wizard here) and must not be covered by a spinner that
        // would imply a background agent run while the command waits for input.
        let spinner = if interactive || streaming {
            None
        } else {
            Some(self.stream_manager.start_spinner(&program))
        };
        let mut decision_headlines: Option<(
            String,
            Vec<task_commands::decisions::ResponseAction>,
        )> = None;
        let result = match cmd {
            cli::Command::Decision {
                component_dir,
                command,
            } => crate::context::ProjectContext::resolve(Some(&self.project_dir)).and_then(
                |project| {
                    let component = project.resolve_component(Some(&component_dir))?;
                    task_commands::decisions::execute(&project.project_dir, &component, command)
                        .map(|output| {
                            if !output.actions.is_empty() {
                                decision_headlines = Some((
                                    task_commands::decisions::component_argument(&component),
                                    output.actions,
                                ));
                            }
                            cli::CommandOutput::message(output.message)
                        })
                },
            ),
            cli::Command::Task {
                command:
                    cli::TaskCommand::Run {
                        component_dir,
                        task_id,
                        stream,
                        allow_control,
                    },
            } => crate::context::ProjectContext::resolve(Some(&self.project_dir)).and_then(
                |project| {
                    task_commands::run_selection(
                        &project,
                        component_dir.as_deref(),
                        task_id.as_deref(),
                        stream,
                        allow_control,
                    )
                    .map(|(_, message)| cli::CommandOutput::message(message))
                },
            ),
            cmd => cli::execute(Some(cmd), false),
        };
        if let Some(spinner) = spinner {
            spinner.stop();
        }

        if streaming {
            let feedback_target = match run_task_id.as_deref() {
                Some(task_id) => stream::FeedbackTarget::Task(task_id),
                None => stream::FeedbackTarget::None,
            };
            self.stream_manager
                .print_result_stage(&result, &feedback_target);
        } else {
            match &result {
                Ok(output) => {
                    display_output(&output.to_string());
                    if let Some((comp, actions)) = &decision_headlines {
                        println!(
                            "\n{}",
                            self.theme.bold(&format!(
                                "Numbered responses (run `decision {comp} do <NUMBER>`):"
                            ))
                        );
                        for action in actions {
                            println!(
                                "  {} {}",
                                self.theme.bold(&format!("[{}]", action.number)),
                                action.description
                            );
                        }
                    }
                }
                Err(error) => {
                    if matches!(
                        error,
                        KvistError::AgentSetupCancelled | KvistError::Sav(sav::Error::Cancelled)
                    ) {
                        println!("Operation cancelled.");
                    } else {
                        let _ = error.print();
                    }
                }
            }
        }

        let summary = match &result {
            Ok(out) => truncate(&out.to_string(), 100),
            Err(err) => err.to_string(),
        };
        self.journal.append(journal_entry(journal_line, &summary));
        // A cooperative cancellation is not a failure for the prompt state.
        self.note(matches!(
            &result,
            Err(error)
                if !matches!(
                    error,
                    KvistError::AgentSetupCancelled
                        | KvistError::Sav(sav::Error::Cancelled)
                )
        ));
    }
}

/// Lists live and stale task locks; `locks clean` removes the stale ones.
fn handle_locks(theme: Theme, clean: bool, journal: &SessionJournal) -> LoopAction {
    let command = if clean { "locks clean" } else { "locks" };
    // `locks clean` is in the declared destructive set, so it requires the
    // same explicit in-shell confirmation as every other state-removing
    // operation before it removes stale lock files.
    if let Some(gate) = destructive_gate(&cli::Command::Locks { clean })
        && !confirm(&format!("confirm {gate}? [y/N] "))
    {
        println!("Operation cancelled.");
        journal.append(journal_entry(command, "confirmation declined"));
        return LoopAction::Continue;
    }
    let entries = locks::scan();
    let cleaned = if clean {
        locks::clean_stale()
    } else {
        Vec::new()
    };
    if entries.is_empty() {
        println!("No task locks.");
        journal.append(journal_entry(command, "none"));
        return LoopAction::Continue;
    }
    display_output(&render_locks(theme, &entries, &cleaned, clean));
    journal.append(journal_entry(
        command,
        &format!("{} locks, {} cleaned", entries.len(), cleaned.len()),
    ));
    LoopAction::Continue
}

/// Renders the `locks` command output for the standalone CLI (no session
/// journal), mirroring the shell builtin's listing.
pub(crate) fn locks_command_output(clean: bool) -> String {
    let entries = locks::scan();
    let cleaned = if clean {
        locks::clean_stale()
    } else {
        Vec::new()
    };
    if entries.is_empty() {
        "No task locks.".to_owned()
    } else {
        render_locks(Theme::plain(), &entries, &cleaned, clean)
    }
}

/// Renders the task-lock listing (pure, so it is testable without user state).
fn render_locks(
    theme: Theme,
    entries: &[locks::LockEntry],
    cleaned: &[PathBuf],
    clean: bool,
) -> String {
    let mut text = format!(
        "{}\n",
        theme.bold(&format!("Task locks ({}):", entries.len()))
    );
    for entry in entries {
        let state = if entry.live {
            theme.green("[live]")
        } else {
            theme.red("[stale]")
        };
        let task = entry.task_id.as_deref().unwrap_or("<unknown>");
        let pid = entry
            .pid
            .map(|pid| pid.to_string())
            .unwrap_or_else(|| "<unknown>".to_owned());
        let age = locks::format_age(entry.age_secs);
        text.push_str(&format!(
            "  {state} task {task} · pid {pid} · {}\n",
            theme.dim(&format!("age {age}"))
        ));
    }
    for path in cleaned {
        text.push_str(&format!(
            "  {}\n",
            theme.dim(&format!("cleaned: {}", path.display()))
        ));
    }
    if clean && cleaned.is_empty() {
        text.push_str(&format!("  {}\n", theme.dim("no stale locks to clean")));
    }
    text
}

/// The outcome of resolving the `cd` builtin arguments.
enum CdOutcome {
    /// No argument or `-`: clear component focus.
    Project,
    /// A discovered component to make current.
    Set(String),
    /// The argument is not a discovered component.
    Unknown {
        requested: String,
        known: Vec<String>,
    },
    /// The argument is not a usable component path.
    Invalid(String),
    /// Too many arguments.
    Usage,
}

/// Resolves `cd` arguments against the discovered component set (pure).
fn resolve_cd(args: &[String], known: &[String]) -> CdOutcome {
    if args.len() > 1 {
        return CdOutcome::Usage;
    }
    let Some(arg) = args.first() else {
        return CdOutcome::Project;
    };
    if arg == "-" {
        return CdOutcome::Project;
    }
    let arg = arg.strip_prefix("./").unwrap_or(arg);
    if arg != "."
        && (Path::new(arg).is_absolute()
            || Path::new(arg)
                .components()
                .any(|c| matches!(c, PathComponent::ParentDir | PathComponent::CurDir)))
    {
        return CdOutcome::Invalid(arg.to_owned());
    }
    if known.iter().any(|c| c == arg) {
        CdOutcome::Set(arg.to_owned())
    } else {
        CdOutcome::Unknown {
            requested: arg.to_owned(),
            known: known.to_vec(),
        }
    }
}

/// One row of the `tasks` builtin table.
#[derive(Debug, Clone, PartialEq, Eq)]
struct TaskRow {
    id: String,
    status: TaskStatus,
    kind: TaskKind,
    title: String,
    blocked_reason: Option<String>,
    next: Option<String>,
}

/// The CLI spelling of a durable task status.
pub(crate) fn status_label(status: TaskStatus) -> &'static str {
    match status {
        TaskStatus::Pending => "pending",
        TaskStatus::InProgress => "in-progress",
        TaskStatus::Blocked => "blocked",
        TaskStatus::AwaitingDecision => "awaiting-decision",
        TaskStatus::Completed => "completed",
    }
}

/// The CLI spelling of a task lifecycle role.
fn kind_label(kind: TaskKind) -> &'static str {
    match kind {
        TaskKind::Test => "test",
        TaskKind::ContractTest => "contract-test",
        TaskKind::Implementation => "implementation",
        TaskKind::SourceReview => "source-review",
        TaskKind::SecurityAudit => "security-audit",
        TaskKind::ComplianceReview => "compliance-review",
    }
}

/// Parses a CLI status literal into a durable task status.
fn parse_task_status(value: &str) -> std::result::Result<TaskStatus, String> {
    match value {
        "pending" => Ok(TaskStatus::Pending),
        "in-progress" => Ok(TaskStatus::InProgress),
        "blocked" => Ok(TaskStatus::Blocked),
        "awaiting-decision" => Ok(TaskStatus::AwaitingDecision),
        "completed" => Ok(TaskStatus::Completed),
        other => Err(format!(
            "unknown status `{other}`; expected pending, in-progress, blocked, awaiting-decision, or completed"
        )),
    }
}

/// Parsed `tasks` builtin arguments.
#[derive(Debug)]
struct TasksArgs {
    component: Option<String>,
    status: Option<TaskStatus>,
    /// List every task rather than only the ready (schedulable) ones.
    all: bool,
}

/// Parses `tasks [COMPONENT_DIR] [--status STATUS] [--all]` (pure).
///
/// By default only ready tasks are shown; `--all` (or an explicit `--status`)
/// lists the rest. The full count is always reported so hidden tasks are never
/// silently dropped.
fn parse_tasks_args(args: &[String]) -> std::result::Result<TasksArgs, String> {
    let mut component = None;
    let mut status = None;
    let mut all = false;
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        if arg == "--status" {
            let Some(value) = args.get(i + 1) else {
                return Err(
                    "--status needs a value: pending, in-progress, blocked, awaiting-decision, or completed"
                        .to_owned(),
                );
            };
            status = Some(parse_task_status(value)?);
            i += 2;
        } else if let Some(value) = arg.strip_prefix("--status=") {
            status = Some(parse_task_status(value)?);
            i += 1;
        } else if arg == "--all" {
            all = true;
            i += 1;
        } else {
            if component.is_some() {
                return Err("usage: tasks [COMPONENT_DIR] [--status STATUS] [--all]".to_owned());
            }
            component = Some(arg.clone());
            i += 1;
        }
    }
    Ok(TasksArgs {
        component,
        status,
        all,
    })
}

/// Parsed `run` builtin arguments: an optional component and task.
type RunArgs = (Option<String>, Option<String>);

/// Parses `run [COMPONENT_DIR [TASK_ID]]` (pure).
fn parse_run_args(args: &[String]) -> std::result::Result<RunArgs, String> {
    match args {
        [] => Ok((None, None)),
        [component] => Ok((Some(component.clone()), None)),
        [component, task] => Ok((Some(component.clone()), Some(task.clone()))),
        _ => Err("usage: run [COMPONENT_DIR [TASK_ID]]".to_owned()),
    }
}

/// Resolves the next ready task (the first pending task whose recorded
/// dependencies are all completed) for a component from a snapshot, or
/// `None` when the component has no readable queue or no task is ready.
#[cfg(test)]
fn resolve_next_ready_task(state: &DynamicState, component: &str) -> Option<String> {
    let scope = state.scopes.get(component)?;
    task_queue::next_ready_task_id(&scope.tasks)
}

/// Builds a hint for when a command names a component that is not the current
/// focus, so the user is never surprised by which component a later bare
/// command will target. Returns `None` when the requested component matches the
/// focus (root and an unset focus compare equal). Pure: it never changes focus.
fn component_focus_hint(current: Option<&str>, requested: &str) -> Option<String> {
    let requested_focus = if requested.is_empty() || requested == "." {
        None
    } else {
        Some(requested)
    };
    let current_focus = match current {
        Some(c) if !c.is_empty() && c != "." => Some(c),
        _ => None,
    };
    if requested_focus == current_focus {
        return None;
    }
    Some(match current_focus {
        None => format!("note: no component focused (cd {requested} to switch)"),
        Some(current) => format!("note: still focused on {current} (cd {requested} to switch)"),
    })
}

/// Parses a `last [COUNT]` / `history [COUNT]` argument (pure).
fn parse_count(
    command: &str,
    args: &[String],
    default: usize,
) -> std::result::Result<usize, String> {
    match args.len() {
        0 => Ok(default),
        1 => match args[0].parse::<usize>() {
            Ok(0) => Ok(default),
            Ok(count) => Ok(count),
            Err(_) => Err(format!(
                "`{command}` expects a positive integer count, got `{}`",
                args[0]
            )),
        },
        _ => Err(format!("usage: {command} [COUNT]")),
    }
}

/// The colored spelling of a durable task status in the `tasks` table.
fn status_style(theme: Theme, status: TaskStatus) -> String {
    match status {
        TaskStatus::Pending => theme.dim(status_label(status)),
        TaskStatus::InProgress => theme.cyan(status_label(status)),
        TaskStatus::Blocked => theme.red(status_label(status)),
        TaskStatus::AwaitingDecision => theme.yellow(status_label(status)),
        TaskStatus::Completed => theme.green(status_label(status)),
    }
}

/// The exact next command for a non-current task row, so a blocked or paused
/// task never appears without the step that resolves it (same command logic
/// as the status report).
/// Builds the `kvist decision` analysis command for a paused task. A blocked
/// task is a decision point, not a dead end: the decision workflow offers an
/// analysis of the blocker and options for how to deal with it.
pub(crate) fn blocked_decision_command(component: &str, task_id: &str) -> String {
    let component = if component
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '/' | '.' | '_' | '-'))
        && !component.starts_with('-')
    {
        component.to_owned()
    } else {
        crate::task_commands::decisions::component_argument(std::path::Path::new(component))
    };
    format!(
        "kvist decision {component} show {}",
        crate::task_commands::decisions::shell_token(task_id)
    )
}

pub(crate) fn next_command_for(
    task: &task_queue::Task,
    tasks: &[task_queue::Task],
    component: &str,
) -> Option<String> {
    match task.status {
        TaskStatus::Blocked => {
            let reopen = if task_queue::dependencies_completed(task, tasks) {
                format!(
                    "kvist task transition {component} {} pending",
                    task.public_id()
                )
            } else {
                let n = task_queue::incomplete_dependency_count(task, tasks);
                let unit = if n == 1 { "task" } else { "tasks" };
                format!(
                    "kvist task transition {component} {} pending ({} dependency {unit} incomplete)",
                    task.public_id(),
                    n
                )
            };
            Some(format!(
                "{reopen}; or analyze options: {}",
                blocked_decision_command(component, task.public_id())
            ))
        }
        TaskStatus::AwaitingDecision => {
            let component = crate::task_commands::decisions::component_argument(
                std::path::Path::new(component),
            );
            Some(format!(
                "human decision needed; kvist decision {component} show {} (see 'kvist help task-states')",
                crate::task_commands::decisions::shell_token(task.public_id())
            ))
        }
        _ => None,
    }
}

/// The first nonblank line of a recorded reason (table rows are single-line).
fn first_nonblank_line(value: &str) -> &str {
    value
        .lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("")
}

/// Renders the `tasks` table (pure, so it is testable without a terminal).
///
/// In `ready_only` mode the rows are the schedulable tasks, numbered in queue
/// order so the first row is the next task and `run N` executes row N. The full
/// count is always shown so hidden tasks are never silently dropped. In `--all`
/// mode every task is listed with its status.
fn render_tasks(
    theme: Theme,
    component: &str,
    rows: &[TaskRow],
    next_ready: Option<&str>,
    total: usize,
    ready_only: bool,
) -> String {
    if ready_only {
        if rows.is_empty() {
            return format!(
                "No ready tasks in `{component}` ({} task{} total). `tasks --all` lists them all.",
                total,
                if total == 1 { "" } else { "s" }
            );
        }
        let hidden = total - rows.len();
        let mut text = format!(
            "{}\n",
            theme.bold(&format!(
                "Tasks in `{component}` — {} of {} ready:",
                rows.len(),
                total
            ))
        );
        text.push_str(&format!(
            "{}\n",
            theme.dim(&format!(
                "run N executes the Nth row; tasks --all lists the other {}.",
                hidden
            ))
        ));
        for (index, row) in rows.iter().enumerate() {
            text.push_str(&format!(
                "{:>4}  {:<28} {:<16} {}\n",
                theme.bold(&format!("{}", index + 1)),
                truncate(&row.id, 28),
                kind_label(row.kind),
                truncate(&row.title, 60)
            ));
        }
        return text;
    }
    if rows.is_empty() {
        return format!("No tasks in `{component}` match the filter.");
    }
    let mut text = format!(
        "{}\n",
        theme.bold(&format!("Tasks in `{component}` ({} shown):", rows.len()))
    );
    for row in rows {
        let marker = if next_ready.is_some_and(|n| n == row.id) {
            theme.yellow("★ ")
        } else {
            "  ".to_owned()
        };
        text.push_str(&format!(
            "{}{:<28} {} {:<16} {}\n",
            style::pad_right(&marker, 2),
            truncate(&row.id, 28),
            style::pad_right(&status_style(theme, row.status), 12),
            kind_label(row.kind),
            truncate(&row.title, 60)
        ));
        if let Some(reason) = &row.blocked_reason {
            text.push_str(&format!(
                "   {}\n",
                theme.dim(&format!(
                    "blocked: {}",
                    truncate(first_nonblank_line(reason), 100)
                ))
            ));
        }
        if let Some(next) = &row.next {
            text.push_str(&format!("   {}\n", theme.dim(&format!("next:    {next}"))));
        }
    }
    if let Some(next) = next_ready {
        text.push_str(&format!(
            "{} {}\n",
            theme.dim("next ready:"),
            theme.bold(next)
        ));
    }
    text
}

/// Renders the `last` builtin run table (pure, so it is testable).
fn render_recent_runs(theme: Theme, runs: &[RecentRun], project_root: &Path) -> String {
    if runs.is_empty() {
        return "No agent runs recorded yet.".to_owned();
    }
    let mut text = format!(
        "{}\n",
        theme.bold(&format!("Recent agent runs ({}):", runs.len()))
    );
    for run in runs {
        let component = run.component.as_deref().unwrap_or(".");
        let task = run.task_id.as_deref().unwrap_or("<unknown>");
        let status = match run.success {
            Some(true) => theme.green("success"),
            Some(false) => theme.red("failed"),
            None => theme.dim("unknown"),
        };
        let tokens = match (run.tokens_input, run.tokens_output) {
            (Some(input), Some(output)) => format!("{input}/{output}"),
            _ => "-".to_owned(),
        };
        let timestamp = theme.dim(run.timestamp.as_deref().unwrap_or("-"));
        text.push_str(&format!(
            "  {task:<28} {component:<14} {} {} {tokens:<12} {timestamp}\n",
            style::pad_right(&status, 8),
            theme.dim("tokens")
        ));
        let link = run.record_path.as_ref().or(run.trajectory_path.as_ref());
        if let Some(path) = link
            && let Ok(rel) = path.strip_prefix(project_root)
        {
            let kind = if run.record_path.as_ref() == Some(path) {
                "record"
            } else {
                "trajectory"
            };
            text.push_str(&format!(
                "    {}\n",
                theme.dim(&format!("{kind}: ./{rel}", rel = rel.display()))
            ));
        }
    }
    text
}

/// Renders the `help` builtin text (pure, so it is testable).
fn render_help(theme: Theme) -> String {
    let mut text = String::new();
    text.push_str(&format!("{}\n", theme.bold("Kvist shell — builtins:")));
    text.push_str(
        "  cd [COMPONENT]                 select a component; no argument returns to project scope\n",
    );
    text.push_str(
        "  tasks [COMPONENT] [--status S] list tasks; S: pending, in-progress, blocked, awaiting-decision, completed\n",
    );
    text.push_str("  run [COMPONENT [TASK]]         run one task, one component, or the project\n");
    text.push_str("  last [COUNT]                   recent agent runs with tokens and log links\n");
    text.push_str("  history [COUNT]                recent editor history lines\n");
    text.push_str("  journal                        the append-only session journal\n");
    text.push_str("  locks [clean]                  inspect live/stale task locks; clean removes stale ones\n");
    text.push_str("  prompt TASK                    author a prompt in your editor for a task\n");
    text.push_str(
        "  theme | theme set NAME         preview themes; switch (dark, light, user spec)\n",
    );
    text.push_str(
        "  status                       human-friendly project overview and next steps\n",
    );
    text.push_str(
        "  repair [OPTIONS]               plan preservation-first recovery; Tab lists options\n",
    );
    text.push_str(
        "  help [TOPIC]               this list; topics: concepts, lifecycle, task-states\n",
    );
    text.push_str(
        "                               (same content as `kvist help [TOPIC]`: states, transitions, lifecycle)\n",
    );
    text.push_str("  exit | quit                    leave the shell\n");
    text.push_str(
        "\nKey bindings: Tab complete · arrows navigate · Ctrl+C cancel command · Ctrl+D exit\n",
    );
    text.push_str("\nWorkflow commands (after `cd COMPONENT`, omit the component argument):\n");
    text.push_str("  task next                show the next ready task\n");
    text.push_str("  task run [COMPONENT [TASK]] run one task, one component, or the project\n");
    text.push_str(
        "  decision COMPONENT       inspect/discuss/plan; actions lists exact responses, do NUMBER invokes one\n",
    );
    text.push_str("  task log TASK            inspect an execution log\n");
    text.push_str("  task transition TASK STATUS  record a status transition\n");
    text.push_str("  component validate       validate component intent documents\n");
    text.push_str(
        "  component accept         accept changed intent documents (records the baseline)\n",
    );
    text.push_str("  component commit ID      (re)create a pending acceptance commit\n");
    text.push_str("  agent list               configured model profiles and role assignments\n");
    text.push_str("  tree                     the component tree\n");
    text.push_str(
        "\nAny full CLI command also works here, e.g. `status --format json` or `task finalize TASK ATTEMPT accept`.\n",
    );
    text
}

/// Fills omitted optional COMPONENT_DIR arguments from the shell's `cd`
/// focus, so component commands work without repeating the component after
/// a `cd`. An explicitly typed component argument always wins.
fn inject_command_focus(command: &mut cli::Command, focus: Option<&str>) {
    let Some(focus) = focus.filter(|focus| !focus.is_empty()) else {
        return;
    };
    let component_arg = match command {
        cli::Command::Task {
            command:
                cli::TaskCommand::Next { component_dir, .. }
                | cli::TaskCommand::Transition { component_dir, .. }
                | cli::TaskCommand::Log { component_dir, .. }
                | cli::TaskCommand::Unlock { component_dir, .. }
                | cli::TaskCommand::Recover { component_dir, .. }
                | cli::TaskCommand::Finalize { component_dir, .. },
        }
        | cli::Command::Component {
            command:
                cli::ComponentCommand::Validate { component_dir, .. }
                | cli::ComponentCommand::Accept { component_dir, .. },
        } => component_dir,
        _ => return,
    };
    if component_arg.is_none() {
        *component_arg = Some(std::path::PathBuf::from(focus));
    }
}

/// Names the destructive part of a command that needs an in-shell
/// confirmation, when the command is in the declared destructive set.
fn destructive_gate(command: &cli::Command) -> Option<&'static str> {
    match command {
        cli::Command::Task {
            command: cli::TaskCommand::Unlock { force: true, .. },
        } => Some("task unlock --force (releases a component lock)"),
        cli::Command::Agent {
            command: cli::AgentCommand::Remove { all: true, .. },
        } => Some("agent remove --all (removes every model profile)"),
        cli::Command::Component {
            command: cli::ComponentCommand::Accept { commit: true, .. },
        } => Some("component accept --commit (creates a Git commit)"),
        cli::Command::Component {
            command: cli::ComponentCommand::Commit { .. },
        } => Some("component commit (creates an acceptance commit)"),
        cli::Command::Locks { clean: true } => Some("locks clean (removes stale task lock files)"),
        _ => None,
    }
}

/// Asks the user to confirm an operation; a missing, unreadable, or cancelled
/// answer is a refusal, so confirmation can never block, hang, or crash the
/// session. Ctrl-C while the prompt is displayed interrupts the read and is
/// treated as a refusal.
fn confirm(prompt: &str) -> bool {
    print!("{prompt}");
    let _ = io::stdout().flush();
    let mut answer = String::new();
    let mut reader = crate::interruptible_stdin::interruptible_reader();
    match reader.read_line(&mut answer) {
        Ok(0) | Err(_) => false,
        Ok(_) => matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes"),
    }
}

/// Returns whether a command type produces long-running output that should be streamed.
/// Commands that drive their own interactive prompt and therefore must not be
/// covered by the progress spinner (see `dispatch_labeled`).
fn is_interactive_command(command: &cli::Command) -> bool {
    matches!(
        command,
        cli::Command::Agent {
            command: cli::AgentCommand::Setup { .. }
        }
    )
}

fn is_streaming_command(command: &cli::Command) -> bool {
    match command {
        cli::Command::Task { command } => matches!(
            command,
            cli::TaskCommand::Run { .. } | cli::TaskCommand::Recover { .. }
        ),
        cli::Command::Prompt { .. } => true,
        _ => false,
    }
}

/// Builds the line editor with the Kvist completer, the key-hint hinter, the
/// IDE completion menu, and file-backed history at `.kvist/history`.
fn build_editor(
    completer: Box<KvistCompleter>,
    prefill: ComponentPrefill,
    project_dir: &Path,
    theme: Theme,
    badge_width: Arc<Mutex<usize>>,
) -> std::result::Result<Reedline, KvistError> {
    let completion_menu = Box::new(
        IdeMenu::default()
            .with_name(COMPLETION_MENU)
            .with_default_border(),
    );
    let mut keybindings = default_emacs_keybindings();

    // Tab opens the completion menu or cycles to next candidate
    keybindings.add_binding(
        KeyModifiers::NONE,
        KeyCode::Tab,
        ReedlineEvent::UntilFound(vec![
            ReedlineEvent::Menu(COMPLETION_MENU.to_owned()),
            ReedlineEvent::MenuNext,
        ]),
    );

    // Ctrl+Space forces the completion menu on demand. `with_quick_completions`
    // already opens the menu after a few characters, so this lets the user open
    // or reopen it earlier and at will. It is the same convention fish and
    // zsh+fzf use; the `>` marker + reverse highlight (reedline defaults)
    // identify the selected candidate.
    keybindings.add_binding(
        KeyModifiers::CONTROL,
        KeyCode::Char(' '),
        ReedlineEvent::Menu(COMPLETION_MENU.to_owned()),
    );

    // Shift-Tab cycles to previous candidate
    keybindings.add_binding(
        KeyModifiers::NONE,
        KeyCode::BackTab,
        ReedlineEvent::MenuPrevious,
    );
    keybindings.add_binding(
        KeyModifiers::SHIFT,
        KeyCode::BackTab,
        ReedlineEvent::MenuPrevious,
    );

    // Down arrow navigates menu when open, else standard Down
    keybindings.add_binding(
        KeyModifiers::NONE,
        KeyCode::Down,
        ReedlineEvent::UntilFound(vec![
            ReedlineEvent::MenuDown,
            ReedlineEvent::MenuNext,
            ReedlineEvent::Down,
        ]),
    );

    // Up arrow navigates menu when open, else standard Up
    keybindings.add_binding(
        KeyModifiers::NONE,
        KeyCode::Up,
        ReedlineEvent::UntilFound(vec![
            ReedlineEvent::MenuUp,
            ReedlineEvent::MenuPrevious,
            ReedlineEvent::Up,
        ]),
    );

    // Left and Right arrow keys inside menu. Right also accepts the grey
    // history-hint continuation (the whole suggestion) when no menu is open,
    // matching the fish/zsh autosuggest convention: at the end of the line the
    // right arrow fills in the dimmed remainder instead of doing nothing.
    // `HistoryHintComplete` is a no-op while a menu is active or no hint is
    // shown, so it falls through to the plain cursor move. Ctrl+F still
    // accepts the whole hint and Alt+Right accepts one hint word.
    keybindings.add_binding(
        KeyModifiers::NONE,
        KeyCode::Right,
        ReedlineEvent::UntilFound(vec![
            ReedlineEvent::MenuRight,
            ReedlineEvent::HistoryHintComplete,
            ReedlineEvent::Right,
        ]),
    );
    keybindings.add_binding(
        KeyModifiers::NONE,
        KeyCode::Left,
        ReedlineEvent::UntilFound(vec![ReedlineEvent::MenuLeft, ReedlineEvent::Left]),
    );

    // Esc closes the completion menu
    keybindings.add_binding(KeyModifiers::NONE, KeyCode::Esc, ReedlineEvent::Esc);

    // Ctrl+L clears the screen and redraws the prompt (reedline ships no
    // default binding for it).
    keybindings.add_binding(
        KeyModifiers::CONTROL,
        KeyCode::Char('l'),
        ReedlineEvent::ClearScreen,
    );

    let edit_mode = Box::new(Emacs::new(keybindings));

    // Persistent editor history; a history the editor cannot open must not
    // prevent the shell from starting, so degrade to in-memory history.
    let history: Box<dyn reedline::History> = match reedline::FileBackedHistory::with_file(
        reedline::HISTORY_SIZE,
        project_dir.join(".kvist").join("history"),
    ) {
        Ok(history) => Box::new(history),
        Err(error) => {
            eprintln!("warning: persistent history unavailable ({error}); using in-memory history");
            Box::new(reedline::FileBackedHistory::default())
        }
    };

    let editor = Reedline::create()
        .with_completer(completer)
        .with_break_signal(prefill.break_signal())
        .with_abbreviations(prefill.abbreviations())
        .with_highlighter(Box::new(prefill))
        .with_history(history)
        .with_hinter(Box::new(KvistHinter {
            theme,
            inner: DefaultHinter::default(),
            badge_width,
        }))
        .with_menu(ReedlineMenu::EngineCompleter(completion_menu))
        .with_edit_mode(edit_mode)
        .with_quick_completions(true)
        .use_bracketed_paste(true);
    Ok(editor)
}

/// Maximum consecutive terminal read failures before the shell exits.
const MAX_CONSECUTIVE_READ_FAILURES: u32 = 3;

/// Installs a process panic hook so a shell panic — most notably one in the
/// task-run agent loop, which runs off the UI thread — leaves a durable
/// backtrace under `<project>/.kvist/logs/`. A panic in the TUI prints only to
/// the transient terminal and is otherwise gone once the process exits, which
/// is exactly what makes such a crash un-diagnosable afterwards. The hook stays
/// silent unless a panic actually occurs and writes a single compact file.
pub(crate) fn install_panic_hook(project_dir: &Path) {
    let project_dir = project_dir.to_path_buf();
    std::panic::set_hook(Box::new(move |info| {
        let file = write_crash_log(&project_dir, info);
        eprintln!();
        match file {
            Some(path) => eprintln!(
                "kvist: the shell panicked; a crash log with a backtrace was written to {}",
                path.display()
            ),
            None => eprintln!("kvist: the shell panicked; no crash log could be written"),
        }
    }));
}

/// Writes a compact, durable crash record and returns its path, or `None` when
/// the file could not be written (the record is then echoed to stderr). Never
/// panics: a fault inside the hook would mask the original one.
fn write_crash_log(project_dir: &Path, info: &std::panic::PanicHookInfo<'_>) -> Option<PathBuf> {
    let log_dir = project_dir.join(".kvist").join("logs");
    if std::fs::create_dir_all(&log_dir).is_err() {
        return None;
    }

    let location = info
        .location()
        .map(|location| format!("{}:{}", location.file(), location.line()))
        .unwrap_or_else(|| "unknown location".to_owned());
    let message = info.payload().downcast_ref::<&str>().map_or_else(
        || {
            info.payload()
                .downcast_ref::<String>()
                .cloned()
                .unwrap_or_else(|| "<non-string panic payload>".to_owned())
        },
        |value| (*value).to_owned(),
    );
    let thread = std::thread::current()
        .name()
        .map_or_else(|| "unnamed".to_owned(), str::to_owned);
    let backtrace = std::backtrace::Backtrace::force_capture().to_string();

    let now = chrono::Utc::now();
    let path = log_dir.join(format!("kvist-panic-{}.log", now.format("%Y%m%dT%H%M%SZ")));

    let mut record = String::new();
    record.push_str(&format!(
        "timestamp: {}\n",
        now.format("%Y-%m-%dT%H:%M:%SZ")
    ));
    record.push_str(&format!("thread: {thread}\n"));
    record.push_str(&format!("location: {location}\n"));
    record.push_str(&format!("message: {message}\n\n"));
    record.push_str("backtrace:\n");
    record.push_str(&backtrace);

    match std::fs::write(&path, &record) {
        Ok(()) => Some(path),
        Err(write_error) => {
            eprintln!("kvist: could not write crash log ({write_error}); record follows:");
            eprintln!("{record}");
            None
        }
    }
}

/// Launches and runs the persistent interactive workspace shell (REPL).
pub fn run_shell(project_dir: &Path) -> Result<()> {
    install_panic_hook(project_dir);
    if tui::available() {
        return tui::run(project_dir);
    }
    // The line editor requires an interactive terminal; refuse early with an
    // actionable diagnostic instead of dying inside reedline's read loop.
    if !std::io::stdin().is_terminal() {
        return Err(KvistError::ShellNotInteractive {
            reason: "standard input is not a terminal (e.g. it is a pipe); run `kvist shell` from an interactive terminal, or use the regular CLI commands for scripts".to_owned(),
        });
    }

    // Install the shared SIGINT/SIGTERM handler once for the process.
    sav::install_handler();

    // Resolve the session theme: NO_COLOR, CLICOLOR, CLICOLOR_FORCE,
    // TERM=dumb, and terminal detection degrade to plain text; the palette
    // comes from KVIST_THEME, .kvist/theme, ~/.config/kvist/theme, an OSC 11
    // background probe, or the dark default (see `theme` for switching).
    let theme = Theme::resolve(project_dir);

    let root = build_root();
    let state = Arc::new(Mutex::new(DynamicState::load(project_dir)));
    let focus = Arc::new(Mutex::new(None));
    let mut shell = Shell::new(project_dir, focus.clone(), theme);
    let prefill = ComponentPrefill::new(root.clone(), focus.clone());
    let completer = Box::new(KvistCompleter::new(root, state.clone(), focus));
    let status = StatusContext::load(project_dir);

    // The visible width of the current status badge; the empty-buffer key
    // hints are sized to end before it (reedline hides the badge when the
    // hint line would overlap it).
    let badge_width = Arc::new(Mutex::new(0));

    let mut editor = build_editor(
        completer,
        prefill.clone(),
        project_dir,
        theme,
        badge_width.clone(),
    )?;

    let initial_branch = state
        .lock()
        .ok()
        .and_then(|guard| guard.branch().map(str::to_owned));
    print_welcome_banner(
        theme,
        &status,
        initial_branch.as_deref(),
        shell.current_component().as_deref(),
    );
    if let Some(diagnostic) = crate::project_state::inspect_toolchain(project_dir)
        .and_then(|toolchain| toolchain.diagnostic)
    {
        eprintln!("{}", crate::presentation::sanitize(&diagnostic));
    }

    let mut consecutive_read_failures = 0_u32;
    let mut reset_prefill = true;
    loop {
        // Keep dynamic completions in step with the durable project state.
        if let Ok(mut guard) = state.lock() {
            *guard = DynamicState::load(project_dir);
        }

        let current_status = StatusContext::load(project_dir);
        let branch = state
            .lock()
            .ok()
            .and_then(|guard| guard.branch().map(str::to_owned));
        let status_label = status_bar_label(theme, &current_status);
        *badge_width
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = style::visible_len(&status_label);
        let prompt = KvistPrompt {
            theme,
            branch,
            component: shell.current_component(),
            failed: shell.last_failed,
            status_label,
        };

        if reset_prefill {
            prefill.begin_submission();
            editor = editor.with_abbreviations(prefill.abbreviations());
            reset_prefill = false;
        }
        let read_result = loop {
            match editor.read_line(&prompt) {
                Ok(Signal::ExternalBreak(_)) => prefill.apply(&mut editor),
                result => break result,
            }
        };
        let signal = match read_result {
            Ok(signal) => {
                consecutive_read_failures = 0;
                reset_prefill = true;
                signal
            }
            Err(error) => {
                // A transient terminal glitch (resize storm, lost cursor
                // query, broken pipe) must not kill the session: retry a few
                // times, then exit with an actionable diagnostic.
                consecutive_read_failures += 1;
                if consecutive_read_failures >= MAX_CONSECUTIVE_READ_FAILURES {
                    eprintln!("error: the terminal stopped responding (last error: {error})");
                    eprintln!(
                        "hint: check the terminal size and kill hung child processes, then run `kvist shell` again"
                    );
                    break;
                }
                eprintln!(
                    "warning: could not read a line ({error}); retrying ({consecutive_read_failures}/{MAX_CONSECUTIVE_READ_FAILURES})..."
                );
                continue;
            }
        };

        match signal {
            Signal::CtrlC(_) => {
                println!("^C");
                // A SIGINT delivered while the prompt was displayed is the
                // same event; the `^C` echo is the feedback, so consume the
                // flag silently instead of misreporting it on the next command.
                let _ = sav::take_interrupted();
            }
            Signal::CtrlD => {
                println!();
                break;
            }
            Signal::Success(line) => {
                if line.trim().is_empty() {
                    continue;
                }
                // Pasted content arrives as a single Signal::Success with embedded
                // newlines. Split it into individual commands so each line is
                // processed separately rather than treating the whole paste as one
                // command (which would fail to parse or run partial commands).
                if line.contains('\n') {
                    for part in line.split('\n') {
                        let part_line = part.trim().to_owned();
                        if part_line.is_empty() {
                            continue;
                        }
                        if shell.handle_line(&part_line, editor.history()) == LoopAction::Exit {
                            break;
                        }
                    }
                    continue;
                }
                if shell.handle_line(&line, editor.history()) == LoopAction::Exit {
                    break;
                }
                // An interrupt arriving while a command ran is consumed by the
                // command's supervision; if it still lingers, the command did
                // not handle it and simply finished on its own.
                if sav::take_interrupted() {
                    eprintln!(
                        "note: an interrupt was received while a command was running; it finished normally — re-run it if the result looks stale"
                    );
                }
            }
            // `Signal` is `#[non_exhaustive]`: future reedline releases can add
            // variants (for example `HostCommand` or `ExternalBreak`). Match the
            // ones Kvist acts on explicitly and treat anything else as a no-op so
            // a library release can never break the shell with an exhaustiveness
            // error.
            _ => {}
        }
    }

    // The journal is append-only on disk; nothing is buffered in memory.
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use tempfile::tempdir;

    fn test_shell(dir: &Path) -> (Shell, reedline::FileBackedHistory) {
        (
            Shell::new(dir, Arc::new(Mutex::new(None)), Theme::plain()),
            reedline::FileBackedHistory::default(),
        )
    }

    #[test]
    fn truncate_helper() {
        assert_eq!(truncate("short", 10), "short");
        assert_eq!(
            truncate("a very long line of text exceeding limit", 10),
            "a very ..."
        );
        // Multi-byte text must not panic on a byte boundary.
        let multibyte = "é".repeat(100);
        assert_eq!(truncate(&multibyte, 10).chars().count(), 10);
    }

    #[test]
    fn is_streaming_command_classifies_correctly() {
        let task_run = cli::Command::Task {
            command: cli::TaskCommand::Run {
                component_dir: Some(".".into()),
                task_id: Some("t1".to_owned()),
                stream: true,
                allow_control: false,
            },
        };
        assert!(is_streaming_command(&task_run));

        let task_next = cli::Command::Task {
            command: cli::TaskCommand::Next {
                component_dir: Some(".".into()),
            },
        };
        assert!(!is_streaming_command(&task_next));

        let tree = cli::Command::Tree {
            path: Some(".".into()),
        };
        assert!(!is_streaming_command(&tree));

        let agent_list = cli::Command::Agent {
            command: cli::AgentCommand::List,
        };
        assert!(!is_streaming_command(&agent_list));
    }

    #[test]
    fn task_runs_never_require_interactive_confirmation() {
        let mut command = cli::Command::Task {
            command: cli::TaskCommand::Run {
                component_dir: Some(".".into()),
                task_id: None,
                stream: false,
                allow_control: false,
            },
        };
        assert!(!is_interactive_command(&command));
        if let cli::Command::Task {
            command: cli::TaskCommand::Run { task_id, .. },
        } = &mut command
        {
            *task_id = Some("selected".into());
        }
        assert!(!is_interactive_command(&command));
    }

    #[test]
    fn inject_command_focus_fills_omitted_component_args_only() {
        // Omitted component arguments take the `cd` focus.
        let mut next = cli::Command::Task {
            command: cli::TaskCommand::Next {
                component_dir: None,
            },
        };
        inject_command_focus(&mut next, Some("maerg"));
        match next {
            cli::Command::Task { command } => match command {
                cli::TaskCommand::Next { component_dir, .. } => {
                    assert_eq!(
                        component_dir.as_deref(),
                        Some(std::path::Path::new("maerg"))
                    )
                }
                _ => panic!("expected task next"),
            },
            _ => panic!("expected task command"),
        }

        // Explicit arguments always win over the focus.
        let mut run = cli::Command::Task {
            command: cli::TaskCommand::Run {
                component_dir: Some(".".into()),
                task_id: None,
                stream: false,
                allow_control: false,
            },
        };
        inject_command_focus(&mut run, Some("maerg"));
        match run {
            cli::Command::Task {
                command: cli::TaskCommand::Run { component_dir, .. },
            } => assert_eq!(component_dir, Some(PathBuf::from("."))),
            _ => panic!("expected task run"),
        }

        // Component commands and the args-parsed task forms participate too.
        let mut accept = cli::Command::Component {
            command: cli::ComponentCommand::Accept {
                component_dir: None,
                commit: false,
                message: None,
                review_ack: None,
                review_exception: None,
            },
        };
        inject_command_focus(&mut accept, Some("maerg"));
        let mut transition = cli::Command::Task {
            command: cli::TaskCommand::Transition {
                args: vec!["write-tests".to_owned(), "blocked".to_owned()],
                component_dir: None,
                task_id: String::new(),
                status: cli::TaskStatusArgument::default(),
                reason: None,
                _unparsed: std::marker::PhantomData,
            },
        };
        inject_command_focus(&mut transition, Some("maerg"));
        match (accept, transition) {
            (
                cli::Command::Component {
                    command: cli::ComponentCommand::Accept { component_dir, .. },
                },
                cli::Command::Task {
                    command:
                        cli::TaskCommand::Transition {
                            component_dir: tdir,
                            ..
                        },
                },
            ) => {
                assert_eq!(
                    component_dir.as_deref(),
                    Some(std::path::Path::new("maerg"))
                );
                assert_eq!(tdir.as_deref(), Some(std::path::Path::new("maerg")));
            }
            _ => panic!("expected component accept and task transition"),
        }

        // Non component-scoped commands are left untouched, and an empty
        // focus changes nothing.
        let mut tree = cli::Command::Tree { path: None };
        inject_command_focus(&mut tree, Some("maerg"));
        inject_command_focus(&mut tree, None);
        match tree {
            cli::Command::Tree { path } => assert!(path.is_none()),
            _ => panic!("expected tree"),
        }
    }

    #[test]
    fn dispatch_handles_unknown_command_gracefully() {
        let dir = tempdir().unwrap();
        let (mut shell, history) = test_shell(dir.path());
        shell.handle_line("unknown-command", &history);
        assert_eq!(shell.journal.entries().len(), 1);
        assert_eq!(shell.journal.entries()[0].result, "syntax error");
    }

    #[test]
    fn dispatch_handles_shell_recursion() {
        let dir = tempdir().unwrap();
        let (mut shell, history) = test_shell(dir.path());
        shell.handle_line("shell", &history);
        assert_eq!(shell.journal.entries()[0].result, "already in shell");
    }

    #[test]
    fn handle_line_exits_on_exit_and_quit() {
        let dir = tempdir().unwrap();
        let (mut shell, history) = test_shell(dir.path());
        assert_eq!(shell.handle_line("exit", &history), LoopAction::Exit);
        assert_eq!(shell.handle_line("quit", &history), LoopAction::Exit);
    }

    #[test]
    fn handle_line_continues_on_empty_lines() {
        let dir = tempdir().unwrap();
        let (mut shell, history) = test_shell(dir.path());
        assert_eq!(shell.handle_line("", &history), LoopAction::Continue);
        assert_eq!(shell.handle_line("   ", &history), LoopAction::Continue);
    }

    #[test]
    fn handle_line_routes_journal_builtin() {
        let dir = tempdir().unwrap();
        let (mut shell, history) = test_shell(dir.path());
        assert_eq!(shell.handle_line("journal", &history), LoopAction::Continue);
        assert_eq!(shell.journal.entries()[0].result, "shown");
    }

    #[test]
    fn handle_line_history_builtin_reads_editor_history() {
        let dir = tempdir().unwrap();
        let (mut shell, history) = test_shell(dir.path());
        assert_eq!(shell.handle_line("history", &history), LoopAction::Continue);
        assert_eq!(shell.journal.entries()[0].result, "empty");
    }

    #[test]
    fn handle_line_rejects_unknown_prompt_task_instead_of_falling_through() {
        let dir = tempdir().unwrap();
        let (mut shell, history) = test_shell(dir.path());
        assert_eq!(
            shell.handle_line("prompt no-such-task", &history),
            LoopAction::Continue
        );
        assert_eq!(shell.journal.entries().len(), 1);
        assert_eq!(shell.journal.entries()[0].result, "no such task");
    }

    #[test]
    fn handle_line_shows_prompt_usage_when_no_task_given() {
        let dir = tempdir().unwrap();
        let (mut shell, history) = test_shell(dir.path());
        assert_eq!(shell.handle_line("prompt", &history), LoopAction::Continue);
        assert_eq!(shell.journal.entries()[0].result, "usage hint");
    }

    #[test]
    fn handle_line_never_propagates_unparseable_lines() {
        let dir = tempdir().unwrap();
        let (mut shell, history) = test_shell(dir.path());
        assert_eq!(shell.handle_line("task", &history), LoopAction::Continue);
        assert_eq!(shell.journal.entries().len(), 1);
        assert_eq!(shell.journal.entries()[0].result, "syntax error");
    }

    #[test]
    fn last_builtin_reports_no_runs_for_a_bare_directory() {
        let dir = tempdir().unwrap();
        let (mut shell, history) = test_shell(dir.path());
        assert_eq!(shell.handle_line("last", &history), LoopAction::Continue);
        assert_eq!(shell.journal.entries()[0].result, "0 runs");
    }

    #[test]
    fn cd_builtin_without_components_reports_discovery_failure() {
        let dir = tempdir().unwrap();
        let (mut shell, history) = test_shell(dir.path());
        assert_eq!(
            shell.handle_line("cd maerg", &history),
            LoopAction::Continue
        );
        assert_eq!(shell.journal.entries()[0].result, "unknown component");
    }

    #[test]
    fn bare_cd_and_dash_clear_degraded_shell_component_focus() {
        let dir = tempdir().unwrap();
        let (mut shell, history) = test_shell(dir.path());
        for line in ["cd", "cd -"] {
            *shell.focus.lock().unwrap() = Some("maerg".into());
            assert_eq!(shell.handle_line(line, &history), LoopAction::Continue);
            assert_eq!(shell.current_component(), None, "{line}");
            assert!(!shell.last_failed, "{line}");
        }
    }

    // ---- Pure builtin logic -------------------------------------------------

    #[test]
    fn resolve_cd_handles_project_set_unknown_and_invalid() {
        let known = vec![".".to_owned(), "maerg".to_owned()];
        assert!(matches!(resolve_cd(&[], &known), CdOutcome::Project));
        assert!(matches!(
            resolve_cd(&["maerg".to_owned()], &known),
            CdOutcome::Set(c) if c == "maerg"
        ));
        assert!(matches!(
            resolve_cd(&["ghost".to_owned()], &known),
            CdOutcome::Unknown { ref known, .. } if known.len() == 2
        ));
        assert!(matches!(
            resolve_cd(&["/abs".to_owned()], &known),
            CdOutcome::Invalid(_)
        ));
        assert!(matches!(
            resolve_cd(&["..".to_owned()], &known),
            CdOutcome::Invalid(_)
        ));
        assert!(matches!(
            resolve_cd(&["a".to_owned(), "b".to_owned()], &known),
            CdOutcome::Usage
        ));
    }

    #[test]
    fn parse_tasks_args_accepts_flag_and_positional_in_any_order() {
        let args = parse_tasks_args(&[
            "--status".to_owned(),
            "blocked".to_owned(),
            "maerg".to_owned(),
        ])
        .expect("valid args");
        assert_eq!(args.component.as_deref(), Some("maerg"));
        assert_eq!(args.status, Some(TaskStatus::Blocked));

        let args = parse_tasks_args(&["maerg".to_owned(), "--status=pending".to_owned()])
            .expect("valid args");
        assert_eq!(args.component.as_deref(), Some("maerg"));
        assert_eq!(args.status, Some(TaskStatus::Pending));

        assert!(parse_tasks_args(&["a".to_owned(), "b".to_owned()]).is_err());
        assert!(parse_tasks_args(&["--status".to_owned()]).is_err());
        assert!(parse_tasks_args(&["--status".to_owned(), "nope".to_owned()]).is_err());
    }

    #[test]
    fn parse_tasks_args_defaults_to_ready_only_and_accepts_all() {
        // No flags: ready-only is the default (all is false).
        let args = parse_tasks_args(&[]).expect("no args");
        assert!(!args.all);
        assert!(args.status.is_none());
        // --all lists every task.
        let args = parse_tasks_args(&["--all".to_owned()]).expect("--all");
        assert!(args.all);
        // --all composes with an explicit component and status.
        let args = parse_tasks_args(&[
            "maerg".to_owned(),
            "--all".to_owned(),
            "--status".to_owned(),
            "blocked".to_owned(),
        ])
        .expect("--all with component and status");
        assert!(args.all);
        assert_eq!(args.component.as_deref(), Some("maerg"));
        assert_eq!(args.status, Some(TaskStatus::Blocked));
    }

    #[test]
    fn parse_run_args_accepts_optional_component_and_task() {
        assert_eq!(parse_run_args(&[]).expect("valid"), (None, None));
        assert_eq!(
            parse_run_args(&["maerg".to_owned()]).expect("valid"),
            (Some("maerg".to_owned()), None)
        );
        assert_eq!(
            parse_run_args(&["maerg".to_owned(), "t-1".to_owned()]).expect("valid"),
            (Some("maerg".to_owned()), Some("t-1".to_owned()))
        );
        assert!(parse_run_args(&["a".to_owned(), "b".to_owned(), "c".to_owned()]).is_err());
    }

    fn ready_task(id: &str, status: TaskStatus, deps: &[&str]) -> task_queue::Task {
        task_queue::Task {
            item: None,
            id: id.to_owned(),
            title: id.to_owned(),
            description: String::new(),
            context: String::new(),
            purpose: String::new(),
            expected_outcome: String::new(),
            regression_tests: Vec::new(),
            required_read_paths: Vec::new(),
            kind: TaskKind::Test,
            status,
            depends_on: deps.iter().map(|dep| (*dep).to_owned()).collect(),
            requirements: Vec::new(),
            timestamps: task_queue::TaskTimestamps {
                created_at: task_queue::Timestamp::default(),
                updated_at: task_queue::Timestamp::default(),
                completed_at: None,
                recovered: false,
            },
            blocked_reason: None,
            recovery_state: None,
            acceptance_id: None,
            disposition: None,
        }
    }

    fn state_with_scope(component: &str, tasks: Vec<task_queue::Task>) -> DynamicState {
        let mut scopes = std::collections::BTreeMap::new();
        scopes.insert(
            component.to_owned(),
            state::ComponentScope {
                tasks,
                attempts: std::collections::BTreeMap::new(),
            },
        );
        DynamicState::new(vec![component.to_owned()], scopes, Vec::new(), None)
    }

    #[test]
    fn resolve_next_ready_task_selects_the_first_ready_task() {
        // `later` is listed first but waits on `dep`; `dep` is the ready task.
        let state = state_with_scope(
            ".",
            vec![
                ready_task("later", TaskStatus::Pending, &["dep"]),
                ready_task("dep", TaskStatus::Pending, &[]),
            ],
        );
        assert_eq!(resolve_next_ready_task(&state, "."), Some("dep".to_owned()));

        // Once `dep` completes, `later` becomes the ready task.
        let state = state_with_scope(
            ".",
            vec![
                ready_task("later", TaskStatus::Pending, &["dep"]),
                ready_task("dep", TaskStatus::Completed, &[]),
            ],
        );
        assert_eq!(
            resolve_next_ready_task(&state, "."),
            Some("later".to_owned())
        );

        // A blocked queue has no ready task.
        let state = state_with_scope(".", vec![ready_task("blocked", TaskStatus::Blocked, &[])]);
        assert_eq!(resolve_next_ready_task(&state, "."), None);
        // An unknown component has no scope.
        assert_eq!(resolve_next_ready_task(&state, "ghost"), None);
    }

    #[test]
    fn tasks_status_usage_names_every_durable_state() {
        let error = parse_tasks_args(&["--status".to_owned()]).expect_err("missing value");
        for status in [
            "pending",
            "in-progress",
            "blocked",
            "awaiting-decision",
            "completed",
        ] {
            assert!(error.contains(status), "usage missing {status}: {error}");
        }
    }

    #[test]
    fn tasks_next_command_names_reopening_transition_per_dependency_chain() {
        // Completed chain: reopen without executing, and offer the decision
        // analysis as the way forward (a blocked task is a decision point,
        // not a dead end).
        let ready = ready_task("done", TaskStatus::Completed, &[]);
        let blocked = ready_task("b1", TaskStatus::Blocked, &["done"]);
        let tasks = vec![blocked.clone(), ready];
        let next = next_command_for(&blocked, &tasks, "maerg").expect("command");
        assert!(
            next.starts_with("kvist task transition maerg b1 pending"),
            "reopen command must lead: {next}"
        );
        assert!(
            next.contains("kvist decision maerg show b1"),
            "decision analysis must be offered: {next}"
        );

        // Incomplete chain: reopen with the incomplete-dependency count.
        let pending = ready_task("p1", TaskStatus::Pending, &[]);
        let blocked = ready_task("b2", TaskStatus::Blocked, &["p1"]);
        let tasks = vec![blocked.clone(), pending];
        let next = next_command_for(&blocked, &tasks, "maerg").expect("command");
        assert!(
            next.starts_with(
                "kvist task transition maerg b2 pending (1 dependency task incomplete)"
            ),
            "reopen command with dependency count must lead: {next}"
        );
        assert!(
            next.contains("kvist decision maerg show b2"),
            "decision analysis must be offered: {next}"
        );

        // Awaiting-decision points at the help topic; other states have none.
        let paused = ready_task("d1", TaskStatus::AwaitingDecision, &[]);
        let next = next_command_for(&paused, &[], "maerg").expect("command");
        assert!(next.contains("kvist help task-states"));
        assert!(
            next_command_for(&ready_task("x", TaskStatus::Pending, &[]), &[], "maerg").is_none()
        );
        assert!(
            next_command_for(&ready_task("x", TaskStatus::Completed, &[]), &[], "maerg").is_none()
        );
    }

    #[test]
    fn component_focus_hint_only_when_requested_differs_from_focus() {
        // No focus: naming a component suggests focusing it.
        assert_eq!(
            component_focus_hint(None, "maerg"),
            Some("note: no component focused (cd maerg to switch)".to_owned())
        );
        // A root request with no focus matches: no hint.
        assert_eq!(component_focus_hint(None, "."), None);
        // A request matching the focus: no hint.
        assert_eq!(component_focus_hint(Some("maerg"), "maerg"), None);
        // A different component than the focus: hint.
        assert_eq!(
            component_focus_hint(Some("maerg"), "sav"),
            Some("note: still focused on maerg (cd sav to switch)".to_owned())
        );
        // Requesting root while focused elsewhere: hint.
        assert_eq!(
            component_focus_hint(Some("maerg"), "."),
            Some("note: still focused on maerg (cd . to switch)".to_owned())
        );
        // A root focus compares equal to no focus.
        assert_eq!(
            component_focus_hint(Some("."), "maerg"),
            Some("note: no component focused (cd maerg to switch)".to_owned())
        );
    }

    #[test]
    fn run_builtin_on_uninitialized_project_reports_actionable_state_and_continues() {
        let dir = tempdir().unwrap();
        let (mut shell, history) = test_shell(dir.path());
        assert_eq!(shell.handle_line("run .", &history), LoopAction::Continue);
        let result = &shell.journal.entries()[0].result;
        assert!(result.contains("kvist.toml"));
        assert!(result.contains("kvist init"));
    }

    #[test]
    fn parse_count_defaults_and_validates() {
        assert_eq!(parse_count("last", &[], 10).expect("default"), 10);
        assert_eq!(
            parse_count("last", &["0".to_owned()], 10).expect("zero"),
            10
        );
        assert_eq!(
            parse_count("last", &["3".to_owned()], 10).expect("count"),
            3
        );
        assert!(parse_count("last", &["x".to_owned()], 10).is_err());
        assert!(parse_count("last", &["1".to_owned(), "2".to_owned()], 10).is_err());
    }

    fn row(id: &str, status: TaskStatus) -> TaskRow {
        TaskRow {
            id: id.to_owned(),
            status,
            kind: TaskKind::Test,
            title: format!("title {id}"),
            blocked_reason: None,
            next: None,
        }
    }

    #[test]
    fn render_tasks_marks_the_next_ready_task() {
        let rows = vec![
            row("a", TaskStatus::Completed),
            row("b", TaskStatus::Pending),
        ];
        let text = render_tasks(Theme::plain(), "maerg", &rows, Some("b"), rows.len(), false);
        assert!(text.starts_with("Tasks in `maerg` (2 shown):\n"));
        assert!(text.contains("★ b"));
        assert!(text.contains("next ready: b"));

        let blocked = vec![TaskRow {
            id: "c".to_owned(),
            status: TaskStatus::Blocked,
            kind: TaskKind::Implementation,
            title: "t".to_owned(),
            blocked_reason: Some("waiting on x".to_owned()),
            next: Some("kvist task run . c".to_owned()),
        }];
        let text = render_tasks(Theme::plain(), ".", &blocked, None, blocked.len(), false);
        assert!(text.contains("implementation"));
        assert!(text.contains("blocked: waiting on x"));
        assert!(text.contains("next:    kvist task run . c"));
        // A multi-line reason renders as its first nonblank line only.
        let multiline = vec![TaskRow {
            id: "d".to_owned(),
            status: TaskStatus::Blocked,
            kind: TaskKind::Test,
            title: "t".to_owned(),
            blocked_reason: Some("first line\nsecond line".to_owned()),
            next: Some(
                "kvist task transition . d pending (1 dependency task incomplete)".to_owned(),
            ),
        }];
        let text = render_tasks(
            Theme::plain(),
            ".",
            &multiline,
            None,
            multiline.len(),
            false,
        );
        assert!(text.contains("blocked: first line"));
        assert!(!text.contains("second line"));
        assert!(
            render_tasks(Theme::plain(), "maerg", &[], None, 0, false).contains("match the filter")
        );

        // A colored theme keeps every line at the same visible width as the
        // plain rendering, so styled cells never drift out of their columns.
        let colored = Theme::enabled();
        let plain_text = render_tasks(Theme::plain(), "maerg", &rows, Some("b"), rows.len(), false);
        let styled_text = render_tasks(colored, "maerg", &rows, Some("b"), rows.len(), false);
        for (plain, styled) in plain_text.lines().zip(styled_text.lines()) {
            assert_eq!(
                style::visible_len(styled),
                style::visible_len(plain),
                "column drift in {styled:?}"
            );
        }
        let a_row = styled_text
            .lines()
            .find(|line| line.contains("completed"))
            .expect("completed row present");
        assert!(
            a_row.contains(&format!("\x1b[{}m", colored.palette().green)),
            "completed row should use the success palette"
        );
        let b_row = styled_text
            .lines()
            .find(|line| line.contains("pending"))
            .expect("pending row present");
        assert!(
            b_row.contains(&format!("\x1b[{}m", colored.palette().dim)),
            "pending row should use the secondary palette"
        );
        let star_row = styled_text
            .lines()
            .find(|line| line.contains('★'))
            .expect("next-ready marker present");
        assert!(
            star_row.contains(&format!("\x1b[{}m", colored.palette().yellow)),
            "next-ready marker should be yellow"
        );
    }

    #[test]
    fn render_recent_runs_renders_status_tokens_and_links() {
        let dir = tempdir().unwrap();
        let record = dir.path().join(".kvist/runs/t-1_2026-09-11T22-00-00Z.json");
        fs::create_dir_all(record.parent().unwrap()).unwrap();
        fs::write(&record, "{}").unwrap();
        let runs = vec![RecentRun {
            component: Some("maerg".to_owned()),
            task_id: Some("t-1".to_owned()),
            timestamp: Some("2026-09-11T22-00-00Z".to_owned()),
            success: Some(true),
            tokens_input: Some(100),
            tokens_output: Some(50),
            record_path: Some(record.clone()),
            trajectory_path: None,
        }];
        let text = render_recent_runs(Theme::plain(), &runs, dir.path());
        assert!(text.contains("Recent agent runs (1):"));
        assert!(text.contains("t-1"));
        assert!(text.contains("success"));
        assert!(text.contains("100/50"));
        assert!(text.contains("record: ./.kvist/runs/t-1_2026-09-11T22-00-00Z.json"));
        assert_eq!(
            render_recent_runs(Theme::plain(), &[], dir.path()),
            "No agent runs recorded yet."
        );
    }

    #[test]
    fn render_help_lists_every_builtin() {
        let text = render_help(Theme::plain());
        for name in [
            "cd", "tasks", "run", "last", "history", "journal", "locks", "prompt", "status",
            "help", "exit",
        ] {
            assert!(text.contains(name), "help missing {name}");
        }
    }

    #[test]
    fn render_help_advertises_the_help_topics() {
        let text = render_help(Theme::plain());
        for topic in ["concepts", "lifecycle", "task-states"] {
            assert!(text.contains(topic), "help missing topic {topic}");
        }
        assert!(
            text.contains("kvist help"),
            "help should point at the CLI help command"
        );
        assert!(
            text.contains("awaiting-decision"),
            "tasks usage must name the pause state"
        );
    }

    #[test]
    fn destructive_gate_covers_the_declared_destructive_set() {
        let unlock = cli::Command::Task {
            command: cli::TaskCommand::Unlock {
                component_dir: Some(".".into()),
                force: true,
            },
        };
        assert!(destructive_gate(&unlock).is_some());
        let unlock_soft = cli::Command::Task {
            command: cli::TaskCommand::Unlock {
                component_dir: Some(".".into()),
                force: false,
            },
        };
        assert!(destructive_gate(&unlock_soft).is_none());
        let remove_all = cli::Command::Agent {
            command: cli::AgentCommand::Remove {
                name: None,
                all: true,
                global: false,
                registry: None,
                expected_revision: None,
            },
        };
        assert!(destructive_gate(&remove_all).is_some());
        let accept_commit = cli::Command::Component {
            command: cli::ComponentCommand::Accept {
                component_dir: Some(".".into()),
                commit: true,
                message: None,
                review_ack: None,
                review_exception: None,
            },
        };
        assert!(destructive_gate(&accept_commit).is_some());
        let commit_accepted = cli::Command::Component {
            command: cli::ComponentCommand::Commit {
                acceptance_id: "a1".to_owned(),
            },
        };
        assert!(destructive_gate(&commit_accepted).is_some());
        let plain_run = cli::Command::Task {
            command: cli::TaskCommand::Run {
                component_dir: Some(".".into()),
                task_id: Some("t1".to_owned()),
                stream: false,
                allow_control: false,
            },
        };
        assert!(destructive_gate(&plain_run).is_none());
    }

    #[test]
    fn locks_clean_is_in_the_declared_destructive_set() {
        // `locks clean` removes user-state lock files, so it must be covered
        // by the same in-shell confirmation rule as every other
        // state-removing operation in the destructive set.
        let locks_clean = cli::Command::Locks { clean: true };
        assert!(
            destructive_gate(&locks_clean).is_some(),
            "`locks clean` must require an explicit in-shell confirmation"
        );
        // The confirmation prompt names the destructive part, consistent with
        // the other declared destructive commands.
        let gate = destructive_gate(&locks_clean).unwrap();
        assert!(
            gate.contains("locks clean"),
            "gate prompt names the command: {gate}"
        );
        assert!(
            gate.contains("stale"),
            "gate prompt names what is removed: {gate}"
        );
    }

    #[test]
    fn plain_locks_listing_is_not_destructive() {
        // `locks` (no `clean`) only inspects lock files and must not prompt.
        let locks = cli::Command::Locks { clean: false };
        assert!(destructive_gate(&locks).is_none());
    }

    fn lock_entry(live: bool, task: Option<&str>) -> locks::LockEntry {
        locks::LockEntry {
            path: PathBuf::from(format!("/state/kvist/task-locks-v1/{task:?}.lock")),
            task_id: task.map(str::to_owned),
            pid: Some(4242),
            live,
            age_secs: Some(95),
        }
    }

    #[test]
    fn render_locks_lists_states_and_cleaned_paths() {
        let entries = vec![
            lock_entry(true, Some("write-tests")),
            lock_entry(false, None),
        ];
        let text = render_locks(Theme::plain(), &entries, &[], false);
        assert!(text.starts_with("Task locks (2):\n"));
        assert!(text.contains("[live] task write-tests · pid 4242 · age 1m"));
        assert!(text.contains("[stale] task <unknown>"));

        let cleaned = vec![PathBuf::from("/state/kvist/task-locks-v1/x.lock")];
        let text = render_locks(Theme::plain(), &entries, &cleaned, true);
        assert!(text.contains("cleaned: /state/kvist/task-locks-v1/x.lock"));

        let text = render_locks(Theme::plain(), &entries, &[], true);
        assert!(text.contains("no stale locks to clean"));

        // Live and stale locks are color-coded when styling is enabled.
        let theme = Theme::enabled();
        let text = render_locks(theme, &entries, &[], false);
        assert!(text.contains(&theme.green("[live]")));
        assert!(text.contains(&theme.red("[stale]")));
    }
}
