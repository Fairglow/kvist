//! Kvist Interactive Workspace Shell implementation.
//!
//! Both hosts complete from the CLI parser and dispatch argument vectors to the
//! current Kvist executable. Only session control is handled by the host.

pub(crate) mod commands;
mod completion;
mod journal;
mod locks;
mod pager;
mod prefill;
mod prompt_editor;
pub(crate) mod response;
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
use std::io::{self, BufRead, IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use reedline::{
    DefaultHinter, Emacs, Hinter, IdeMenu, KeyCode, KeyModifiers, MenuBuilder, Prompt,
    PromptEditMode, PromptHistorySearch, Reedline, ReedlineEvent, ReedlineMenu, Signal,
    default_emacs_keybindings,
};

use clap::Parser;

use crate::{
    KvistError, Result, cli,
    context::ProjectContext,
    task_queue::{self, TaskKind, TaskStatus},
};

use completion::KvistCompleter;
pub use journal::{JournalEntry, SESSION_JOURNAL, SessionJournal, display_session_status};
pub use pager::display_output;
use prefill::ComponentPrefill;
pub(crate) use prompt_editor::author_task_prompt;
pub use prompt_editor::{build_prompt_seed, edit_prompt_with_seed, print_prompt_block};
pub use runs::RecentRun;
pub use state::DynamicState;
pub use status::{StatusContext, key_hints, print_welcome_banner, short_prompt, status_bar_label};
pub use stream::{AgentFeedback, ProgressSpinner, StreamManager};
pub use style::{Theme, report_error, separator_rule};
pub use theme::Preference;
use tree::build_root;

/// Name of the completion menu registered with the line editor.
const COMPLETION_MENU: &str = "kvist_completion";

/// The shell prompt: a single separator rule between the output and the
/// input, then the status prompt; the status badge sits on the input line's
/// right edge, and the key hints sit on the row below the input as a prompt
/// footer (reedline 0.54's `Prompt::render_prompt_footer`), which yields to
/// an open completion menu instead of fighting the ghost-text hint.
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

    /// Key hints on the row below the input. `screen_width` is the
    /// terminal's width, so the same whole-group, drop-from-the-tail sizing
    /// `key_hints` already uses keeps the line inside the screen; the
    /// footer reserves no room for the prompt or the status badge because
    /// it is not drawn on their line. Reedline drops the footer first when
    /// a completion menu needs the rows, and hides it with the hints once
    /// a line is submitted.
    fn render_prompt_footer(&self, screen_width: u16) -> Cow<'_, str> {
        let hints = key_hints(self.theme, usize::from(screen_width));
        if hints.is_empty() {
            Cow::Borrowed("")
        } else {
            Cow::Owned(hints)
        }
    }
}

/// The line editor's hint source: the default completion ghost. The key
/// hints no longer ride here — they are the prompt footer below the input
/// (see [`KvistPrompt::render_prompt_footer`]), which reedline 0.54 draws
/// on its own row and drops first when a menu needs the rows, instead of
/// sharing the input line with the status badge.
struct KvistHinter {
    inner: DefaultHinter,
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
        self.inner
            .handle(line, pos, history, use_ansi_coloring, cwd)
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
enum LoopAction {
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

fn command_arguments(line: &str) -> Result<Vec<String>> {
    let arguments = completion::split_arguments(line)
        .map_err(|reason| clap::Error::raw(clap::error::ErrorKind::InvalidValue, reason))?;
    let prefix = usize::from(arguments.first().is_some_and(|first| first == "kvist"));
    Ok(arguments.into_iter().skip(prefix).collect())
}

fn parse_arguments(arguments: &[String]) -> std::result::Result<cli::Cli, clap::Error> {
    cli::Cli::try_parse_from(std::iter::once("kvist").chain(arguments.iter().map(String::as_str)))
}

fn run_foreground(directory: &Path, arguments: &[String]) -> io::Result<std::process::ExitStatus> {
    let status = std::process::Command::new(std::env::current_exe()?)
        .args(arguments)
        .current_dir(directory)
        .status();
    // The terminal sends Ctrl+C to both processes in the foreground group.
    // The child owns command cancellation; don't carry the parent's flag into
    // the next editor read.
    sav::take_interrupted();
    status
}

fn launches_terminal(command: Option<&cli::Command>, explicit_json: bool) -> bool {
    matches!(
        command,
        Some(
            cli::Command::Prompt { editor: true, .. } | cli::Command::Prompt { task: Some(_), .. }
        )
    ) || (!explicit_json
        && matches!(
            command,
            Some(
                cli::Command::Shell { .. }
                    | cli::Command::Prompt {
                        allow_host_execution: true,
                        ..
                    }
            )
        ))
}

fn run_with_responses(
    directory: &Path,
    arguments: &[String],
    theme: Theme,
    preference: response::OutputPreference,
    explicit_format: Option<crate::output_format::OutputFormat>,
) -> io::Result<std::process::ExitStatus> {
    use std::process::Stdio;

    let mut child = std::process::Command::new(std::env::current_exe()?)
        .env(response::SHELL_RESPONSE, "1")
        .args(arguments)
        .current_dir(directory)
        .stdout(Stdio::piped())
        .spawn()?;
    let display = (|| {
        let output = child
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("missing child stdout"))?;
        let mut reader = io::BufReader::new(output);
        let mut line = Vec::new();
        loop {
            line.clear();
            if reader
                .by_ref()
                .take(response::MAX_BYTES as u64 + 1)
                .read_until(b'\n', &mut line)?
                == 0
            {
                return Ok(());
            }
            if line.len() > response::MAX_BYTES {
                return Err(response::too_large());
            }
            // The child always emits canonical JSON; the host renders
            // it in the resolved format (explicit `--format`, then
            // `KVIST_FORMAT`, then the stored preference). An invalid
            // `KVIST_FORMAT` is an error, not a silent fallback.
            let resolved = preference
                .resolve(explicit_format)
                .map_err(io::Error::other)?;
            response::display(response::parse(&line)?, theme, resolved)?;
        }
    })();
    if display.is_err() {
        let _ = child.kill();
    }
    let status = child.wait();
    sav::take_interrupted();
    display.and(status)
}

struct Shell {
    project: ProjectContext,
    directory: PathBuf,
    focus: Arc<Mutex<Option<String>>>,
    journal: SessionJournal,
    theme: Theme,
    preference: response::OutputPreference,
    last_failed: bool,
}

impl Shell {
    fn current_component(&self) -> Option<String> {
        self.focus.lock().ok().and_then(|focus| focus.clone())
    }

    fn handle_line(&mut self, line: &str) -> LoopAction {
        let line = line.trim();
        if line.is_empty() {
            return LoopAction::Continue;
        }
        match self.handle_command(line) {
            Ok(None) => return LoopAction::Exit,
            Ok(Some(status)) => {
                self.last_failed = !status.success();
                self.journal
                    .append(journal_entry(line, &status.to_string()));
            }
            Err(error) => {
                self.last_failed = error.exit_code() != 0;
                if let Err(source) =
                    response::display(error.response(), self.theme, self.preference)
                {
                    blad::diagnostic!("error: failed to report command failure: {source}");
                }
                self.journal.append(journal_entry(
                    line,
                    if self.last_failed { "error" } else { "shown" },
                ));
            }
        }
        LoopAction::Continue
    }

    fn handle_command(&mut self, line: &str) -> Result<Option<std::process::ExitStatus>> {
        use cli::Command::Utility;
        use commands::{ThemeAction, UtilityCommand};
        use std::os::unix::process::ExitStatusExt;

        let arguments = command_arguments(line)?;
        let parsed = parse_arguments(&arguments)?;
        let command = parsed.command.map(cli::normalize_run_alias);
        match &command {
            Some(Utility(UtilityCommand::Exit)) => return Ok(None),
            Some(Utility(UtilityCommand::Cd { component })) => {
                let focus = commands::resolve_focus(&self.project, component.as_deref())?;
                response::display(
                    commands::focus_response(&focus),
                    self.theme,
                    self.preference,
                )
                .map_err(|source| KvistError::Io {
                    operation: "render shell response in",
                    path: self.directory.clone(),
                    source,
                })?;
                self.directory = focus.directory;
                *self.focus.lock().unwrap_or_else(|error| error.into_inner()) =
                    focus.component.map(|path| path.display().to_string());
                return Ok(Some(std::process::ExitStatus::from_raw(0)));
            }
            Some(cli::Command::Task {
                command: cli::TaskCommand::Run(run),
            }) if !parsed.json
                && cli::can_prompt_for_run_policy()
                && !cli::confirm_run_policy_multi(
                    &self.project,
                    run.component_dirs_ref(),
                    run.task_ids_ref(),
                )? =>
            {
                response::display(
                    cli::run_policy_cancelled_response(),
                    self.theme,
                    self.preference,
                )
                .map_err(|source| KvistError::Io {
                    operation: "render shell response in",
                    path: self.directory.clone(),
                    source,
                })?;
                return Ok(Some(std::process::ExitStatus::from_raw(
                    i32::from(KvistError::TaskRunApprovalDeclined.exit_code()) << 8,
                )));
            }
            _ => {}
        }
        let status = if launches_terminal(command.as_ref(), parsed.json) {
            run_foreground(&self.directory, &arguments)
        } else {
            run_with_responses(
                &self.directory,
                &arguments,
                self.theme,
                self.preference,
                parsed.format,
            )
        }
        .map_err(|source| KvistError::Io {
            operation: "run Kvist command in",
            path: self.directory.clone(),
            source,
        })?;
        if status.success()
            && matches!(
                command,
                Some(Utility(UtilityCommand::Theme {
                    action: Some(ThemeAction::Set { .. })
                }))
            )
        {
            self.theme = Theme::resolve(&self.project.project_dir);
        }
        // A `format set` persists `[output]`; pick it up so the next
        // command renders in the new format. Reading after every
        // command also honours hand-edits, at the cost of one config
        // load per line — the same cost the TUI's refresh already pays.
        self.preference = response::OutputPreference::load(&self.project.project_dir);
        Ok(Some(status))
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

/// One row of the `tasks` builtin table.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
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
/// Builds the inspection command for a blocked task. A blocked task is a
/// failure, not a decision, so it is inspected with `kvist status
/// COMPONENT TASK` — which reports the first diagnostic and the right
/// recovery command — and never with `kvist decision`, which is reserved
/// for tasks awaiting a human decision.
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
        "kvist status {component} {}",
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
            let component_arg =
                crate::task_commands::decisions::component_argument(Path::new(component));
            let task_id = crate::task_commands::decisions::shell_token(task.public_id());
            let reopen = if task_queue::dependencies_completed(task, tasks) {
                format!("kvist task transition {component_arg} {task_id} pending")
            } else {
                let n = task_queue::incomplete_dependency_count(task, tasks);
                let unit = if n == 1 { "task" } else { "tasks" };
                format!(
                    "kvist task transition {component_arg} {task_id} pending ({} dependency {unit} incomplete)",
                    n
                )
            };
            Some(format!(
                "{reopen}; inspect first: {}",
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
/// order so the first row is the next task and can be run by number. The full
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
                "No ready tasks in `{component}` ({} task{} total). `kvist tasks {} --all` lists them all.",
                total,
                if total == 1 { "" } else { "s" },
                crate::task_commands::decisions::component_argument(Path::new(component)),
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
                "`kvist run {scope} N` executes the Nth row; `kvist tasks {scope} --all` lists the other {}.",
                hidden
                ,scope = crate::task_commands::decisions::component_argument(Path::new(component))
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

/// Names the destructive part of a command that needs an interactive
/// confirmation, when the command is in the declared destructive set.
pub(crate) fn destructive_gate(command: &cli::Command) -> Option<&'static str> {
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
        _ => None,
    }
}

/// Asks the user to confirm an operation; a missing, unreadable, or cancelled
/// answer is a refusal, so confirmation can never block, hang, or crash the
/// session. Ctrl-C while the prompt is displayed interrupts the read and is
/// treated as a refusal.
pub(crate) fn confirm(prompt: &str) -> bool {
    sav::install_handler();
    let mut stderr = blad::presentation::StderrLog;
    if let Err(error) = stderr
        .write_all(prompt.as_bytes())
        .and_then(|()| stderr.flush())
    {
        blad::diagnostic!("could not write confirmation prompt: {error}");
        return false;
    }
    let mut answer = String::new();
    let mut reader = crate::interruptible_stdin::interruptible_reader();
    match reader.read_line(&mut answer) {
        Ok(0) | Err(_) => false,
        Ok(_) => matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes"),
    }
}

/// Builds the line editor with the Kvist completer, the history-hint
/// hinter, the IDE completion menu, and file-backed history at
/// `.kvist/history`.
fn build_editor(
    completer: Box<KvistCompleter>,
    prefill: ComponentPrefill,
    project_dir: &Path,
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
            blad::diagnostic!(
                "warning: persistent history unavailable ({error}); using in-memory history"
            );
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
            inner: DefaultHinter::default(),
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
        blad::diagnostic!();
        match file {
            Some(path) => blad::diagnostic!(
                "kvist: the shell panicked; a crash log with a backtrace was written to {}",
                path.display()
            ),
            None => blad::diagnostic!("kvist: the shell panicked; no crash log could be written"),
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
            blad::diagnostic!("kvist: could not write crash log ({write_error}); record follows:");
            blad::diagnostic!("{record}");
            None
        }
    }
}

/// Launches and runs the persistent interactive workspace shell (REPL).
pub fn run_shell(project_dir: &Path) -> Result<()> {
    run_shell_at(project_dir, project_dir)
}

pub(crate) fn run_shell_at(project_dir: &Path, directory: &Path) -> Result<()> {
    install_panic_hook(project_dir);
    if tui::available() {
        return crate::krona::launch_bark(project_dir, directory);
    }
    // The line editor requires an interactive terminal; refuse early with an
    // actionable diagnostic instead of dying inside reedline's read loop.
    if !std::io::stdin().is_terminal() {
        return Err(KvistError::ShellNotInteractive {
            reason: "standard input is not a terminal (e.g. it is a pipe); run `kvist bark` from an interactive terminal, or use the regular CLI commands for scripts".to_owned(),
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
    let project = ProjectContext {
        project_dir: project_dir.to_path_buf(),
    };
    let initial = initial_component(&project, directory);
    let focus = Arc::new(Mutex::new(initial));
    let mut shell = Shell {
        project,
        directory: directory.to_path_buf(),
        focus: focus.clone(),
        journal: SessionJournal::new(project_dir),
        theme,
        preference: response::OutputPreference::load(project_dir),
        last_failed: false,
    };
    let prefill = ComponentPrefill::new(root.clone(), focus.clone());
    let completer = Box::new(KvistCompleter::new(root, state.clone(), focus));
    let status = StatusContext::load(project_dir);

    let mut editor = build_editor(completer, prefill.clone(), project_dir)?;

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
        blad::diagnostic!("{}", crate::presentation::sanitize(&diagnostic));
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
        let status_label = status_bar_label(shell.theme, &current_status);
        let prompt = KvistPrompt {
            theme: shell.theme,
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
                    blad::diagnostic!(
                        "error: the terminal stopped responding (last error: {error})"
                    );
                    blad::diagnostic!(
                        "hint: check the terminal size and kill hung child processes, then run `kvist bark` again"
                    );
                    break;
                }
                blad::diagnostic!(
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
            Signal::Success(line) if shell.handle_line(&line) == LoopAction::Exit => break,
            Signal::Success(_) => {}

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

fn initial_component(project: &ProjectContext, directory: &Path) -> Option<String> {
    (directory != project.project_dir)
        .then(|| project.resolve_component(None).ok())
        .flatten()
        .map(|component| component.display().to_string())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use tempfile::tempdir;

    #[test]
    fn copied_commands_preserve_shell_quoted_arguments_and_literal_values() {
        let component =
            crate::task_commands::decisions::component_argument(Path::new("it's $literal"));
        for prefix in ["", "kvist "] {
            let args = command_arguments(&format!("{prefix}tasks {component} --all")).unwrap();
            assert_eq!(args, ["tasks", "it's $literal", "--all"]);
        }
        assert_eq!(
            command_arguments(r"kvist prompt \ say").unwrap(),
            ["prompt", " say"]
        );
        assert_eq!(
            command_arguments("kvist prompt 'one\n\ttwo'").unwrap(),
            ["prompt", "one\n\ttwo"]
        );
        assert!(command_arguments("kvist prompt 'unfinished").is_err());
    }

    #[test]
    fn prompt_footer_carries_key_hints_fitting_the_screen_width() {
        // The footer is reedline 0.54's row below the input: it keeps the
        // whole-group, drop-from-the-tail sizing of `key_hints`, reserves no
        // room for the prompt or the status badge (it is not on their line),
        // and is empty when no group fits so reedline draws no footer row.
        let prompt = KvistPrompt {
            theme: Theme::plain(),
            branch: None,
            component: None,
            failed: false,
            status_label: String::new(),
        };
        assert_eq!(
            prompt.render_prompt_footer(100),
            "TAB complete · ↑↓ pick · ESC close · Ctrl+C cancel · Ctrl+D exit"
        );
        assert_eq!(
            prompt.render_prompt_footer(50),
            "TAB complete · ↑↓ pick · ESC close · Ctrl+C cancel"
        );
        assert_eq!(prompt.render_prompt_footer(11), "");
        assert_eq!(prompt.render_prompt_footer(0), "");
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

    #[test]
    fn tasks_next_command_names_reopening_transition_per_dependency_chain() {
        // Completed chain: reopen without executing, and point at
        // `kvist status` for inspection. A blocked task is a failure,
        // not a decision, so `kvist decision` is never offered for it.
        let ready = ready_task("done", TaskStatus::Completed, &[]);
        let blocked = ready_task("b1", TaskStatus::Blocked, &["done"]);
        let tasks = vec![blocked.clone(), ready];
        let next = next_command_for(&blocked, &tasks, "maerg").expect("command");
        assert!(
            next.starts_with("kvist task transition maerg b1 pending"),
            "reopen command must lead: {next}"
        );
        assert!(
            next.contains("kvist status maerg b1"),
            "status inspection must be offered: {next}"
        );
        assert!(
            !next.contains("kvist decision"),
            "blocked tasks must not be routed to decisions: {next}"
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
            next.contains("kvist status maerg b2"),
            "status inspection must be offered: {next}"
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
                component_dirs: vec![".".into()],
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
            command: cli::TaskCommand::Run(cli::RunArguments {
                args: Vec::new(),
                component_dirs: vec![".".into()],
                task_ids: vec!["t1".to_owned()],
                stream: false,
                allow_control: false,
                stop_after_one: false,
            }),
        };
        assert!(destructive_gate(&plain_run).is_none());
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
