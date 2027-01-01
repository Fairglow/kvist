//! Terminal UI application state: transcript rows, selectors, input, and keys.

use std::io::Write;
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Instant;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use sav::ReasoningEffort;
use tui_textarea::TextArea;

use crate::blocks::BlockBuffer;
use crate::error::Result;
use crate::history::{self, SessionEntry};
use crate::markdown::{MarkdownRenderer, split_cell_chunks};
use crate::session::Event;

use super::theme::{self, Theme};

pub(super) const REPLAY_HINT: &str = "  esc back · ctrl+home top · ctrl+end bottom";

/// Classifies a transcript line so it can be collapsed for a cleaner overview.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineKind {
    /// Ordinary content (answer text, tool results, notes).
    Normal,
    /// A fragment of model reasoning / thinking, rendered with a left edge and
    /// a distinct background so it stands apart from the answer.
    Reasoning,
    /// A collapsed placeholder standing in for hidden thinking.
    Placeholder,
    /// A wrapped continuation of a placeholder, not a separate hidden run.
    PlaceholderContinuation,
    /// A tool input row (tool call notice): a presentational region like
    /// reasoning, it can be collapsed, expanded, or hidden by the visibility
    /// mode, and everything is always logged either way. Under auto-mode a
    /// result arrival collapses prior tool-input regions so focus stays on the
    /// result.
    Tool,
    /// A tool result row (tool result notice) and the final answer: a result
    /// region that is never collapsed or hidden — focus stays on the result.
    /// Everything is always logged either way.
    ToolResult,
    /// A row of the user's own prompt, echoed into the transcript: rendered
    /// as Markdown with the prompt voice, never collapsed or hidden, so the
    /// user's input stays readable and distinct from the agent output.
    Prompt,
}

/// The presentation visibility mode of transcript regions (reasoning and
/// tool output). Visibility is strictly display-only: everything is always
/// logged either way, and the state of any region can be changed at any time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VisibilityMode {
    /// Keep the latest region open until there is a newer one, at which
    /// point any prior region of the same class is collapsed. The default.
    #[default]
    AutoCompact,
    /// A region is never visible unless explicitly expanded (the menu's reveal
    /// item, or a click on the region for any region).
    Collapsed,
    /// A region is always visible unless explicitly collapsed.
    Expanded,
    /// A region is never presented at all: not even a collapsed placeholder
    /// stands in for it. It remains fully logged; the mode can still be
    /// changed at any time, so hidden is display-only, not permanent.
    Hidden,
}

/// The presentation decision for one transcript region run: present the
/// logged rows (`Open`), present the placeholder standing in for the run
/// (`Collapsed`), or present nothing at all yet keep the run logged
/// (`Hidden`). Strictly display-only; everything is always logged either way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ModeDecision {
    Open,
    Collapsed,
    Hidden,
}

/// A single pre-wrapped, styled transcript row.
///
/// A row holds one or more styled spans so Markdown inline formatting
/// (bold, italic, inline code, links) can mix on a single line. [`ScreenLine::md`]
/// distinguishes source-bearing starts and continuation rows, so resize never
/// consumes following plain rows while replacing a Markdown block.
#[derive(Debug, Clone)]
pub struct ScreenLine {
    pub line: Line<'static>,
    pub kind: LineKind,
    pub md: Option<MarkdownRow>,
    /// The row's own background, extended across the transcript's full inner
    /// width by the render layer. Ordinary rows use the panel background, so
    /// the standard black (or white, in the light theme) output stays uniform;
    /// thinking rows use the reasoning tint; highlighted code rows use the
    /// code patch — the two cues that keep those areas distinct.
    pub bg: Color,
    /// Whether this reasoning row is the first in its run (block edge) or a
    /// continuation (bar edge). Used when re-styling or re-wrapping.
    pub reasoning_first: bool,
    /// The exact durable session-log message-file sequence number this row's
    /// block run was written at, when the runtime reported one. Bound by the
    /// `MessageRecorded` event so the placeholder and the menu can state the
    /// number and the file can be opened by it. `None` for a row whose block
    /// has no reported number.
    pub sequence: Option<u64>,
}

#[derive(Debug, Clone)]
pub enum MarkdownRow {
    Start(String),
    Continuation,
}

impl ScreenLine {
    /// A plain, single-span row styled uniformly.
    fn plain(text: impl Into<String>, style: Style, kind: LineKind, bg: Color) -> Self {
        ScreenLine {
            line: Line::from(vec![Span::styled(text.into(), style)]),
            kind,
            md: None,
            bg,
            reasoning_first: false,
            sequence: None,
        }
    }

    /// A reasoning row: a left-edge glyph plus the text, all carrying the
    /// muted reasoning foreground on the reasoning tint, so the whole strip
    /// reads as one distinct block. The tint is patched onto every span as
    /// well as the line style: ratatui only paints a line's style onto cells a
    /// span does not cover.
    fn reasoning(edge: &str, text: impl Into<String>, theme: &Theme) -> Self {
        let style = theme
            .reasoning
            .patch(Style::default().bg(theme.reasoning_bg));
        let mut line = Line::from(vec![
            Span::styled(edge.to_owned(), style),
            Span::styled(text.into(), style),
        ]);
        line.style = Style::default().bg(theme.reasoning_bg);
        ScreenLine {
            line,
            kind: LineKind::Reasoning,
            md: None,
            bg: theme.reasoning_bg,
            reasoning_first: edge == REASONING_EDGE_FIRST,
            sequence: None,
        }
    }
}

/// The left-edge glyphs for reasoning rows: a block on the first row of a
/// run, a vertical bar on continuations — a quiet bar down the thinking strip.
pub const REASONING_EDGE_FIRST: &str = "\u{258c} ";
pub const REASONING_EDGE_CONT: &str = "\u{2502} ";

/// Maximum number of transcript lines retained before dropping the oldest.
const MAX_LINES: usize = 5000;
/// The braille spinner frames cycled in the header while a turn generates.
const SPINNER_FRAMES: [&str; 8] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧"];
// Single-click toggling of a region does not use a click-interval window;
// the old double-click detection is gone. The last_click record is kept so a
// future interaction can still read the last click position.
#[allow(dead_code)]
const DOUBLE_CLICK_MS: u128 = 400;
/// The frame row of the transcript's first presented content row: the header
/// (one row), the stats bar (one row), and the transcript box's single top
/// edge (one row) sit above it, so content starts at row 3. Terminal-relative
/// coordinates map to presented rows from here (see
/// [`Self::handle_transcript_press`]).
const TRANSCRIPT_FIRST_CONTENT_ROW: u16 = 3;
/// Milliseconds per spinner frame; the loop redraws each tick, so this sets the
/// visible spin rate.
const SPINNER_FRAME_MS: u128 = 100;
/// Maximum total characters of a single prompt before it is rejected.
/// Generous on purpose: very long prompts must run uninterrupted. The bound
/// stays far below the transport's per-message byte ceiling (8 MiB), and the
/// real limit for long work is the model's context window, not this cap.
pub(super) const MAX_PROMPT_CHARS: usize = 2_097_152;
/// The selectable thinking effort levels, in ascending order; the UI can only
/// present these valid choices.
pub const EFFORTS: [ReasoningEffort; 7] = [
    ReasoningEffort::None,
    ReasoningEffort::Minimal,
    ReasoningEffort::Low,
    ReasoningEffort::Medium,
    ReasoningEffort::High,
    ReasoningEffort::Xhigh,
    ReasoningEffort::Max,
];

/// The latest context/token accounting from the loop, driving the stats bar.
#[derive(Debug, Clone, Copy, Default)]
pub struct Stats {
    pub token_accounting: crate::session::TokenAccounting,
    pub telemetry: sav::runtime::ProgressTelemetry,
    pub input_tokens: u64,
    pub output_tokens: u64,
    /// Output tokens per second of wall time spent generating: the speed the
    /// user expects `tok/s` to mean, comparable to what `llama-server`
    /// reports. `None` before the first report carrying a measurement (a
    /// provider-usage turn can complete without any observable generation).
    pub generation_tokens_per_sec: Option<f64>,
    /// Session-wide average tokens per second: cumulative provider tokens over
    /// wall clock since the prompt started, the throughput a whole session
    /// (with its tool and think gaps) actually sustained.
    pub average_tokens_per_sec: f64,
    /// Tokens the model currently holds in context.
    pub context_tokens: usize,
    /// The model context limit, in tokens.
    pub context_limit: usize,
    /// Context utilization against the limit (`0.0..=1.0+`).
    pub utilization: f64,
    /// How close compaction is to the hard limit (`0.0..=1.0`).
    pub compaction_progress: f64,
    /// Successful context reductions across the conversation.
    pub compactions: u64,
    /// Estimated seconds until the live context reaches the hard limit, forecast
    /// from the observed context growth rate. `None` when the estimate is not
    /// meaningful (no prior sample, flat or declining context, or growth below a
    /// floor), so a misleading ETA is never shown.
    pub eta_secs: Option<f64>,
    /// Cumulative provider tokens observed across the session.
    pub total_tokens: u64,
    /// Wall-clock seconds since the run started.
    pub elapsed_secs: f64,
}

/// What a key press asked the runner to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyAction {
    /// Nothing beyond local UI state.
    Idle,
    /// A prompt was staged; the runner sends `App::take_pending_prompt()`.
    Submit,
    /// Cancel the running turn.
    Cancel,
    /// Quit the application.
    Quit,
    /// Start a fresh session: the transcript is cleared and the runner
    /// restarts the model conversation for the selected model and effort.
    NewSession,
}

/// A modal overlay that takes over the transcript box. While any overlay other
/// than [`Overlay::None`] is active, navigation keys drive the overlay and the
/// prompt editor is inert, so menus and replays never mix with live input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Overlay {
    /// The normal transcript, editor, and live session.
    None,
    /// The `Esc` action menu: new session, session history, and quit.
    Menu,
    /// The scrollable list of past sessions.
    History,
    /// A read-only replay of one past session's transcript.
    Replay,
    /// The list of available themes, reached from the menu's "Theme" item.
    ThemePicker,
    /// The list of available models, reached from the menu's "Select model" item.
    ModelPicker,
    /// The thinking effort picker, reached from the menu's "Thinking effort" item.
    EffortPicker,
    /// The about dialog showing version and build info.
    About,
}

/// The `Esc` menu actions, in display order, with their single-letter hotkeys.
/// The cancel item at index 7 is conditionally shown only when running.
/// Quit is always available at index 8 (or index 7 when not running).
///
/// Thinking and tool output are each a single tri-state entry (`show` / `hide` /
/// `last`); selecting the entry and pressing Enter cycles between the three
/// states, and the menu label states the current one. This replaces the former
/// separate reveal/collapse entries so each content class is one entry.
pub const MENU_ITEMS: [&str; 11] = [
    "Select model",
    "Thinking effort",
    "New session",
    "Session history",
    "Theme",
    "Thinking",
    "Tool output",
    "Cancel",
    "Quit",
    "About",
    "Back",
];
pub const MENU_HOTKEYS: [char; 11] = ['m', 'e', 'n', 'h', 't', 'v', 'o', 'c', 'q', 'a', 'b'];

/// The index of the thinking tri-state entry.
pub const MENU_THINKING_INDEX: usize = 5;
/// The index of the tool-output tri-state entry.
pub const MENU_TOOL_INDEX: usize = 6;
/// The index of the cancel item (shown conditionally when running).
pub const MENU_CANCEL_INDEX: usize = 7;
/// The index of the quit item (always shown).
pub const MENU_QUIT_INDEX: usize = 8;
/// The index of the about item.
pub const MENU_ABOUT_INDEX: usize = 9;

enum EffortMode {
    Selectable,
    Observed(Option<ReasoningEffort>),
}

/// The interactive application state driven by events and key input.
pub struct App {
    pub lines: Vec<ScreenLine>,
    pub scroll: u16,
    /// Auto-follow pin: while true the transcript stays pinned to the newest
    /// line as output arrives. Scrolling up unpins; Ctrl+End re-pins.
    following: bool,
    /// Scroll offset of the help overlay while it is shown, so the full
    /// (taller-than-the-transcript-box) help stays reachable on short terminals.
    pub help_scroll: u16,
    /// The multiline prompt editor.
    pub editor: TextArea<'static>,
    pub history: Vec<String>,
    pub history_index: Option<usize>,
    /// The model ids selectable in this session, in configuration order.
    pub models: Vec<String>,
    /// The currently selected model id, or `None` when no model is selected and
    /// the session defers loading until the user picks one (several configured
    /// models, no active match).
    pub model: Option<String>,
    /// Selection is still being discovered; submissions may wait for its result.
    pub model_discovery_pending: bool,
    /// The currently selected thinking effort (a valid enum value).
    pub effort: ReasoningEffort,
    effort_mode: EffortMode,
    pub running: bool,
    /// Actual execution boundary, visible independently of transient status.
    pub execution_scope: crate::session_log::ExecutionScope,
    /// Wall-clock time the current turn began generating, so the header can
    /// derive an animated spinner frame and the UI can tell "working" from
    /// "done"/"awaiting". `None` while idle, set on `TurnStart`, cleared on any
    /// terminal event (`Finished`, `PromptEnd`, `Failed`).
    pub running_since: Option<Instant>,
    pub show_help: bool,
    pub overlay: Overlay,
    pub status: String,
    pub should_quit: bool,
    /// The highlighted index into [`MENU_ITEMS`] while the action menu is open.
    pub menu_selection: usize,
    /// The past sessions available when the history overlay is open.
    pub history_items: Vec<SessionEntry>,
    /// The scroll offset of the history list.
    pub history_scroll: usize,
    /// The highlighted index into `history_items`.
    pub history_selection: usize,
    /// The transcript lines shown while the replay overlay is open.
    pub replay_lines: Vec<String>,
    /// The session id labelled on the replay overlay.
    pub replay_title: String,
    /// The scroll offset of the replay transcript.
    pub replay_scroll: usize,
    /// Every theme name available, the two built-ins plus any discovered in
    /// `themes_dir`: the menu's theme picker and Ctrl+S cycle through these.
    pub available_themes: Vec<String>,
    /// The highlighted index into `available_themes` while the theme picker
    /// overlay is open.
    pub theme_selection: usize,
    /// The highlighted index into `models` while the model picker overlay is open.
    pub model_selection: usize,
    /// The highlighted index into EFFORTS while the effort picker overlay is open.
    pub effort_selection: usize,
    ///
    /// built-ins, set once at startup from the resolved configuration path.
    themes_dir: Option<PathBuf>,
    /// Where to look for past-session transcripts, resolved from overrides.
    log_dir: Option<PathBuf>,
    pub width: u16,
    pub height: u16,
    /// The staged prompt awaiting dispatch, if any.
    pending_prompt: Option<String>,
    /// Streamed answer text not yet flushed to the transcript (incomplete
    /// paragraphs); flushed at paragraph boundaries and on any non-text event.
    pending_text: BlockBuffer,
    /// Streamed reasoning text not yet flushed to the transcript, kept
    /// separately from the answer and tagged as reasoning on flush.
    pending_reasoning: BlockBuffer,
    /// The resolved configuration path, shown in the help overlay.
    pub config_path: Option<PathBuf>,
    /// The per-user persistent settings file path, when the user's XDG
    /// configuration directory is usable. Every user-facing change (theme,
    /// reasoning/tool presentation state, selected model, thinking effort)
    /// is written back here immediately, so the settings are retained across
    /// projects, working directories, and invocations of Skott. `None` means
    /// the store is unavailable and settings persist only within this run.
    pub settings_path: Option<PathBuf>,
    /// Latest stats, when the loop has reported any.
    pub stats: Option<Stats>,
    /// Most recent `(elapsed_secs, context_tokens)` progress sample, used to
    /// forecast the time until the live context reaches its hard limit.
    last_growth: Option<(f64, usize)>,
    /// The presentation visibility mode of transcript regions (reasoning and
    /// tool output). Strictly display-only: everything is always logged either
    /// way, and the state of any region can be changed at any time. Defaults to
    /// `AutoCompact`: the latest region stays open until a newer one arrives,
    /// at which point any prior region of the same class is collapsed.
    pub visibility: VisibilityMode,
    /// Explicit per-class presentation override for reasoning: `Some(true)`
    /// forces the reasoning regions expanded, `Some(false)` forces them
    /// collapsed, `None` follows the visibility mode. Strictly display-only;
    /// the state can be changed at any time and everything is always logged.
    reasoning_override: Option<bool>,
    /// Explicit per-class presentation override for tool output, in the same
    /// manner as reasoning. Strictly display-only; changeable at any time.
    tool_override: Option<bool>,
    /// Transient collapse set by a result arrival under `AutoCompact` when no
    /// user override is set for the class: every run of the class (including
    /// the latest) is presented behind its placeholder so focus stays on the
    /// result. This is presentation state only, not the durable override: it
    /// is cleared by any user presentation change for the class (menu `v`/`o`,
    /// click toggle) and by new content of the class, so the next reveal
    /// re-presents the logged runs and live streaming resumes open.
    reasoning_result_collapsed: bool,
    /// The tool-output counterpart of `reasoning_result_collapsed`.
    tool_result_collapsed: bool,
    /// Under `AutoCompact`, the logged line count (`self.lines.len()`) captured
    /// when auto-follow unpinned. Runs within `0..len` keep the exact
    /// open/collapsed decision they had at unpin time (no jump on scroll-up,
    /// and incoming output never collapses open rows out from under a reader).
    /// Cleared whenever auto-follow re-pins or the transcript is cleared.
    auto_compact_freeze_len: Option<usize>,
    /// The last transcript click (row, column, instant). Single-click toggling
    /// of a region does not use it, but the record is kept so a future
    /// interaction can still read the last click position. Display-only; the
    /// state can be changed at any time and everything is always logged either
    /// way.
    last_click: Option<(u16, u16, Instant)>,
    /// The active UI theme. Configuration and the `--theme` flag set it at
    /// startup; Ctrl+S cycles it live. Every colour the render layer (and each
    /// transcript row) reads comes from here, so one switch restyles the UI.
    pub theme: Theme,
    /// The OSC 52 escape that copies the cleaned transcript to the terminal, if
    /// a copy is pending but the event loop has not emitted it yet. Kept here so
    /// a double copy cannot resend a stale sequence.
    pending_osc_52: Option<String>,
    /// The last escape `copy_to_clipboard` produced, used to skip re-staging an
    /// identical copy (so a repeat Ctrl+Insert with no new content does not spam
    /// the terminal with another OSC 52 sequence).
    last_copied_escape: Option<String>,
}

impl App {
    /// Creates a new application for a selected model and thinking effort.
    /// `model_id` is `None` when the session starts with no model selected
    /// (several configured models and no active match), deferring the load.
    pub fn new(
        models: &[String],
        model_id: Option<&str>,
        effort: ReasoningEffort,
        config_path: Option<PathBuf>,
        width: u16,
        height: u16,
        theme: Theme,
    ) -> Self {
        let width = width.max(1);
        let mut editor = TextArea::new(vec![String::new()]);
        editor.set_wrap_mode(tui_textarea::WrapMode::Word);
        // The cursor line is underlined by default; disable it because the
        // underline looks odd and is unnecessary in a short prompt box.
        editor.set_cursor_line_style(Style::default());
        // The typed prompt text carries the theme's prompt foreground so the
        // user's input reads distinct from the agent output.
        editor.set_style(theme.prompt);
        editor.set_block(prompt_block(&theme));
        let mut app = App {
            lines: Vec::new(),
            scroll: 0,
            following: true,
            help_scroll: 0,
            editor,
            history: Vec::new(),
            history_index: None,
            models: models.to_vec(),
            model: model_id.map(str::to_owned),
            model_discovery_pending: false,
            effort,
            effort_mode: EffortMode::Selectable,
            running: false,
            execution_scope: crate::session_log::ExecutionScope::SandboxedWorkspace,
            running_since: None,
            show_help: false,
            overlay: Overlay::None,
            status: "idle".to_owned(),
            should_quit: false,
            menu_selection: 0,
            history_items: Vec::new(),
            history_scroll: 0,
            history_selection: 0,
            replay_lines: Vec::new(),
            replay_title: String::new(),
            replay_scroll: 0,
            available_themes: theme::file::discover(None),
            theme_selection: 0,
            model_selection: 0,
            effort_selection: EFFORTS.iter().position(|e| *e == effort).unwrap_or(3),
            themes_dir: None,
            log_dir: None,
            width,
            height,
            pending_prompt: None,
            pending_text: BlockBuffer::new(),
            pending_reasoning: BlockBuffer::new(),
            config_path,
            settings_path: crate::settings::Settings::path(),
            stats: None,
            last_growth: None,
            visibility: VisibilityMode::AutoCompact,
            reasoning_override: None,
            tool_override: None,
            reasoning_result_collapsed: false,
            tool_result_collapsed: false,
            auto_compact_freeze_len: None,
            last_click: None,
            theme,
            pending_osc_52: None,
            last_copied_escape: None,
        };
        app.note(
            app.theme.accent,
            "skott ready. Type a prompt and press Ctrl+Enter. Ctrl-Q quits; Esc opens the menu; Ctrl+H helps.",
        );
        app
    }

    /// Sets the themes directory and the full catalog of theme names
    /// discovered there (plus the two built-ins), once at startup. The
    /// catalog drives both the Ctrl+S cycle and the menu's theme picker.
    pub fn set_theme_catalog(&mut self, themes_dir: Option<PathBuf>) {
        self.available_themes = theme::file::discover(themes_dir.as_deref());
        self.themes_dir = themes_dir;
    }

    /// Switches to the next theme in `available_themes` (Ctrl+S) and restyles
    /// the surfaces the theme owns: the prompt block and every transcript
    /// row. Content is unchanged — the same lines are simply recoloured,
    /// reasoning blocks re-render with the new tint and edge, and highlighted
    /// code keeps its indentation and patch. A theme file that fails to load
    /// (edited by hand since startup) is reported and left unapplied rather
    /// than crashing the session.
    pub fn cycle_theme(&mut self) {
        if self.available_themes.is_empty() {
            return;
        }
        let current = self
            .available_themes
            .iter()
            .position(|name| *name == self.theme.name)
            .unwrap_or(0);
        let next = (current + 1) % self.available_themes.len();
        self.select_theme(next);
    }

    /// Loads and applies `available_themes[index]`, reporting a load failure
    /// instead of applying a broken theme.
    fn select_theme(&mut self, index: usize) {
        let Some(name) = self.available_themes.get(index).cloned() else {
            return;
        };
        match theme::file::load(&name, self.themes_dir.as_deref()) {
            Ok(theme) => {
                self.apply_theme(theme);
                // The theme is a user-facing setting: retain it per user so
                // the next invocation restores it.
                self.persist_settings();
            }
            Err(reason) => self.note(self.theme.err, &format!("theme `{name}`: {reason}")),
        }
    }

    /// Recolours the live UI for `theme`, without touching transcript text.
    /// Reasoning Markdown blocks are the exception: they re-render from their
    /// retained source with the new theme's syntax theme, tint, and edge,
    /// because the reasoning foreground and tint are part of the block's
    /// appearance rather than a row-level patch.
    fn apply_theme(&mut self, theme: Theme) {
        self.editor.set_style(theme.prompt);
        self.editor.set_block(prompt_block(&theme));
        self.theme = theme;
        let mut next: Vec<ScreenLine> = Vec::with_capacity(self.lines.len());
        let mut index = 0;
        while index < self.lines.len() {
            let line = self.lines[index].clone();
            if line.kind == LineKind::Reasoning
                && let Some(MarkdownRow::Start(source)) = line.md.clone()
            {
                let mut end = index + 1;
                while end < self.lines.len()
                    && matches!(self.lines[end].md, Some(MarkdownRow::Continuation))
                {
                    end += 1;
                }

                let width = self
                    .content_width()
                    .saturating_sub(Span::raw(REASONING_EDGE_FIRST).width())
                    .max(1);
                next.extend(self.reasoning_block_rows(&source, width));
                index = end;
            } else {
                let mut restyled = line;
                restyle_row(&mut restyled, &self.theme);
                next.push(restyled);
                index += 1;
            }
        }
        self.lines = next;
    }

    /// Apply the theme of a containing workspace without persisting settings.
    pub fn use_host_theme(&mut self, theme: Theme) {
        if self.theme != theme {
            self.apply_theme(theme);
        }
    }

    /// Opens the theme-picker overlay, highlighting the current theme. The
    /// catalog is re-scanned first so a theme file added or renamed since
    /// startup shows up here immediately, and selecting a theme (or cycling
    /// with Ctrl+S) reloads its file from disk: edits to a theme file take
    /// effect on the next switch, with no restart.
    fn open_theme_picker(&mut self) {
        if let Some(dir) = &self.themes_dir {
            self.available_themes = theme::file::discover(Some(dir));
        }
        self.theme_selection = self
            .available_themes
            .iter()
            .position(|name| *name == self.theme.name)
            .unwrap_or(0);
        self.overlay = Overlay::ThemePicker;
    }

    /// Handles keys while the theme-picker overlay is open.
    fn handle_theme_picker_key(&mut self, key: KeyEvent) -> KeyAction {
        match key.code {
            KeyCode::Esc => {
                self.overlay = Overlay::Menu;
                KeyAction::Idle
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.theme_selection = self
                    .theme_selection
                    .saturating_add(1)
                    .min(self.available_themes.len().saturating_sub(1));
                KeyAction::Idle
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.theme_selection = self.theme_selection.saturating_sub(1);
                KeyAction::Idle
            }
            KeyCode::Enter => {
                self.select_theme(self.theme_selection);
                self.overlay = Overlay::None;
                KeyAction::Idle
            }
            _ => KeyAction::Idle,
        }
    }

    /// Stages a prefilled, auto-started prompt for a caller (for example
    /// `kvist prompt`) that wants the agent to begin working immediately without
    /// the user typing. The text is shown in the editor so it stays editable,
    /// announced in the transcript, and queued for dispatch on the next loop
    /// tick. The same length guard as interactive submission keeps the agent
    /// transcript valid; an over-long prompt is shown but left editable rather
    /// than submitted.
    pub fn stage_initial_prompt(&mut self, text: String) {
        if text.trim().is_empty() {
            return;
        }
        self.editor.set_lines(vec![text.clone()], (0, 0));
        if text.chars().count() > MAX_PROMPT_CHARS {
            self.note(
                self.theme.prompt.fg.unwrap_or_default(),
                "You: (too long; shown but not started)",
            );
            self.note(
                self.theme.warn,
                &format!(
                    "prompt is longer than {MAX_PROMPT_CHARS} characters; shorten it before sending"
                ),
            );
            return;
        }
        self.note(
            self.theme.prompt.fg.unwrap_or_default(),
            "You: (auto-started)",
        );
        // Render the user's prompt with Markdown support, preserving the
        // line structure the user wrote and carrying the prompt voice.
        if !text.trim().is_empty() {
            self.push_prompt_markdown_block(text.clone());
        }
        self.pending_prompt = Some(text);
        self.status = "queued".to_owned();
    }

    /// Feeds one loop event into the transcript, wrapping at the current width.
    pub fn push_event(&mut self, event: Event) {
        match event {
            Event::Control(notice) => {
                self.flush_pending();
                let state = match notice.state {
                    crate::GuidanceState::Accepted => "accepted",
                    crate::GuidanceState::Claimed => "interrupting",
                    crate::GuidanceState::Delivered => "added to model context",
                    crate::GuidanceState::Withdrawn => "withdrawn",
                    crate::GuidanceState::Dropped => "not delivered",
                };
                self.status = format!("guidance #{}: {state}", notice.id.0);
                self.note(self.theme.dim, &self.status.clone());
            }
            Event::AttemptStart { attempt } => {
                if attempt > 1 {
                    self.flush_pending();
                    self.note(
                        self.theme.warn,
                        &format!("attempt {attempt}: prior streamed text was provisional"),
                    );
                }
            }
            Event::TurnStart { model } => {
                self.flush_pending();
                self.running = true;
                self.running_since = Some(Instant::now());
                self.status = "thinking".to_owned();
                self.note(self.theme.spinner, &format!("▍ {model} is working…"));
            }
            Event::Reasoning(text) => self.stream_reasoning(&text),
            // Streamed answer text arrives fragment-by-fragment. A model often
            // emits a trailing newline after each token or line; a lone newline
            // is a soft break (a space), while a blank line is a real paragraph
            // boundary. Accumulate and flush only at paragraph boundaries so a
            // sentence wraps horizontally instead of one token per line.
            Event::Text(text) => {
                // Reasoning generated before this answer text is temporally
                // older, so flush any pending reasoning first to keep the
                // transcript in generation order.
                self.flush_pending_reasoning();
                self.pending_text.push(&text);
                self.flush_paragraphs();
            }
            Event::ToolCall {
                description,
                name,
                detail,
            } => {
                self.flush_pending();
                // New tool input supersedes a result-arrival collapse.
                self.tool_result_collapsed = false;
                self.status = "running tool".to_owned();
                self.note_tool(self.theme.info, &format!("→ tool: {description}"));
                // An edit's diff / a write's contents ride along with the
                // tool notice, classified as tool input so the
                // tool-output setting governs them exactly like the
                // notice itself: shown when tool output is visible,
                // collapsed/hidden with the rest of the tool region
                // otherwise.
                if let Some(detail) = detail {
                    self.push_tool_detail(&name, &detail);
                }
            }
            Event::ToolResult {
                description,
                failed,
                ..
            } => {
                self.flush_pending();
                // A result arrival: under auto-mode collapse all other blocks
                // (reasoning and tool input) so focus stays on the result. The
                // result itself is never collapsed.
                self.collapse_other_blocks_on_result();
                let style = if failed {
                    self.theme.err
                } else {
                    self.theme.ok
                };
                let (mark, state) = if failed {
                    ("✗", "failed")
                } else {
                    ("✓", "finished")
                };
                self.status = format!("tool {state}");
                self.note_result(
                    style,
                    &format!(
                        "{mark} tool {} {state}",
                        crate::operational::printable(&description)
                    ),
                );
            }
            Event::Finished { message } => {
                self.flush_pending();
                // The final answer is the result: under auto-mode collapse all
                // other blocks (reasoning and tool input) so focus stays on the
                // result. The result itself is never collapsed.
                self.collapse_other_blocks_on_result();
                self.quit_running();
                self.status = "done".to_owned();
                self.push_markdown_block(message);
            }
            // The prompt loop exited with no answer. Without this the UI would
            // keep showing "working…" forever once the single-turn cap (or the
            // multi-turn limit) returns control, so the user cannot tell the
            // agent stopped. A clear, distinct state removes that ambiguity.
            Event::PromptEnd { reason, .. } => {
                self.flush_pending();
                self.quit_running();
                let (status, text) = crate::operational::stop_text(reason);
                self.status = status.into();
                self.note(self.theme.warn, &text);
            }
            Event::Failed(text) => {
                self.flush_pending();
                self.quit_running();
                self.status = "error".to_owned();
                self.push_diagnostic(&format!("ERROR: {}", crate::operational::printable(&text)));
            }
            Event::Note(text) => {
                self.flush_pending();
                if text.starts_with("Checking context and compacting") {
                    self.status = "compacting context".into();
                } else if text.starts_with("Context exhausted;") {
                    self.status = "opening fresh context".into();
                }
                self.note(self.theme.dim, &text);
            }
            Event::ToolFailure {
                description,
                failure,
                ..
            } => {
                self.flush_pending();
                self.push_diagnostic(&format!(
                    "ERROR: {}",
                    crate::operational::failure_text(&description, &failure)
                ));
            }
            // A durable session-log message was written at a known sequence
            // number. Bind that exact file number to the block run the runtime
            // just presented for the matching message class, so the placeholder
            // and the menu can state the number and the file can be opened by it.
            Event::MessageRecorded { sequence, kind } => {
                self.attach_sequence(kind, sequence);
            }
            Event::Progress {
                token_accounting,
                input_tokens,
                output_tokens,
                telemetry,
                generation_tokens_per_sec,
                average_tokens_per_sec,
                context_tokens,
                context_limit,
                context_utilization,
                compaction_progress,
                compactions,
                total_tokens,
                elapsed_secs,
                ..
            } => {
                let eta_secs = estimate_eta(
                    self.last_growth,
                    elapsed_secs,
                    context_tokens,
                    context_limit,
                );
                self.last_growth = Some((elapsed_secs, context_tokens));
                // A provider-usage turn can complete in less time than the
                // clock resolves (a tiny scripted response); that reports zero
                // generated tokens and would read as a meaningless "0 tok/s",
                // so the previously measured speed is kept.
                let previous_speed = self.stats.and_then(|stats| stats.generation_tokens_per_sec);
                let generation_tokens_per_sec = if generation_tokens_per_sec > 0.0 {
                    Some(generation_tokens_per_sec)
                } else {
                    previous_speed
                };
                self.stats = Some(Stats {
                    token_accounting,
                    telemetry,
                    input_tokens,
                    output_tokens,
                    generation_tokens_per_sec,
                    average_tokens_per_sec,
                    context_tokens,
                    context_limit,
                    utilization: context_utilization,
                    compaction_progress,
                    compactions,
                    eta_secs,
                    total_tokens,
                    elapsed_secs,
                });
                if context_limit > 0 && context_utilization >= 1.0 {
                    self.status = "context-full".to_owned();
                }
            }
        }
        self.clamp_scroll();
    }

    /// Accumulates streamed reasoning fragments and flushes completed blocks.
    /// Reasoning is buffered exactly like answer text: a paragraph ends at a
    /// blank line, a fenced block ends at its matching closer, and blank lines
    /// inside a fence are code, never a boundary.
    fn stream_reasoning(&mut self, text: &str) {
        // New reasoning supersedes a result-arrival collapse: live thinking
        // streams open again.
        self.reasoning_result_collapsed = false;
        self.pending_reasoning.push(text);
        for block in self.pending_reasoning.flush_completed() {
            self.push_reasoning_block(block);
        }
    }

    /// Flushes all pending reasoning, rendering the trailing fragment (an
    /// incomplete paragraph or an unclosed fence) as Markdown so it still
    /// reads with its structure.
    fn flush_pending_reasoning(&mut self) {
        if let Some(block) = self.pending_reasoning.flush_all() {
            self.push_reasoning_block(block);
        }
    }

    /// Renders one reasoning block through the shared Markdown pipeline and
    /// appends the overlaid rows, tagged so they can be collapsed later, then
    /// keeps the transcript bounded and followed. The first row of the block
    /// carries the thinking edge (▌), continuations the bar (│), and every row
    /// the reasoning tint — the cues that keep thinking distinct from the
    /// black output without a full box.
    fn push_reasoning_block(&mut self, block: String) {
        if block.trim().is_empty() {
            return;
        }
        // Check if we're continuing an existing reasoning context (last non-blank
        // line is reasoning or placeholder). If so, skip the leading blank line
        // so consecutive reasoning blocks share the same background.
        let in_reasoning_context = self
            .lines
            .iter()
            .rev()
            .find(|l| !l.line.to_string().is_empty())
            .map(|l| l.kind == LineKind::Reasoning || l.kind == LineKind::Placeholder)
            .unwrap_or(false);

        if !in_reasoning_context && !self.lines.is_empty() {
            // Not continuing reasoning: add a blank line before if needed
            let last = &self.lines[self.lines.len() - 1];
            if last.kind != LineKind::Reasoning
                && last.kind != LineKind::Placeholder
                && !last.line.to_string().is_empty()
            {
                self.lines.push(ScreenLine::plain(
                    "",
                    Style::default(),
                    LineKind::Normal,
                    self.theme.panel_bg,
                ));
            }
        }
        let width = self
            .content_width()
            .saturating_sub(Span::raw(REASONING_EDGE_FIRST).width())
            .max(1);
        self.lines.extend(self.reasoning_block_rows(&block, width));
        // Don't add a trailing blank line yet — wait to see if more reasoning
        // follows. If the next push is non-reasoning, it will add its own leading
        // blank line (or the reasoning block will be followed by the answer).
        self.maybe_truncate();
        self.follow();
    }

    /// Builds the reasoning rows for one Markdown `source` at `width`: the
    /// block renders through the same `MarkdownRenderer` as answer text, then
    /// the reasoning overlay is applied — the first row of the block prepends
    /// the thinking edge (▌), continuations the bar (│), the row style carries
    /// the muted reasoning foreground so unstyled prose reads muted while
    /// bullets, headings, inline code, and syntax highlights keep their own
    /// styling, and the strip's ambient fill is the reasoning tint. Rows that
    /// already carry their own background patch (code blocks, table zebra
    /// rows) keep it untouched, so code inside thinking still reads as code.
    /// The raw source is retained on the first row so resize, theme switches,
    /// and reveal can re-render the block.
    fn reasoning_block_rows(&self, source: &str, width: usize) -> Vec<ScreenLine> {
        let mut renderer = MarkdownRenderer::new();
        renderer.set_width(width);
        renderer.set_syntax_theme(self.theme.syntax_theme.as_deref());
        renderer.set_panel_bg(crate::markdown::terminal_bg_for_panel(self.theme.panel_bg));
        let rows = renderer.render(source);
        let edge_style = self
            .theme
            .reasoning
            .patch(Style::default().bg(self.theme.reasoning_bg));
        rows.into_iter()
            .enumerate()
            .map(|(index, row)| {
                let edge = if index == 0 {
                    REASONING_EDGE_FIRST
                } else {
                    REASONING_EDGE_CONT
                };
                let mut line = row.line;
                // Prose rows take the tint on every span; rows that already
                // paint their own background (code, table zebra) keep it.
                if !line.spans.iter().any(|span| span.style.bg.is_some()) {
                    for span in &mut line.spans {
                        span.style = span
                            .style
                            .patch(Style::default().bg(self.theme.reasoning_bg));
                    }
                }
                let mut spans = vec![Span::styled(edge.to_owned(), edge_style)];
                spans.extend(line.spans);
                let mut line = Line::from(spans);
                line.style = edge_style;
                ScreenLine {
                    line,
                    kind: LineKind::Reasoning,
                    md: Some(if index == 0 {
                        MarkdownRow::Start(source.to_owned())
                    } else {
                        MarkdownRow::Continuation
                    }),
                    bg: self.theme.reasoning_bg,
                    reasoning_first: index == 0,
                    sequence: None,
                }
            })
            .collect()
    }

    /// Builds plain-text reasoning rows for `text` at `width`: the first row
    /// of the run carries the thinking edge (▌), continuations the bar (│),
    /// and every row is wrapped to the width *minus* the edge so the strip
    /// never overruns the panel. The tint and muted foreground come from the
    /// current theme. This is the fallback for reasoning rows that carry no
    /// Markdown source; streamed reasoning renders through
    /// [`App::reasoning_block_rows`] instead.
    fn reasoning_rows(&self, text: &str, width: usize) -> Vec<ScreenLine> {
        let edge_width = Span::raw(REASONING_EDGE_FIRST).width();
        let text_width = width.saturating_sub(edge_width).max(1);
        wrap(text, text_width)
            .into_iter()
            .enumerate()
            .map(|(index, line)| {
                let edge = if index == 0 {
                    REASONING_EDGE_FIRST
                } else {
                    REASONING_EDGE_CONT
                };
                ScreenLine::reasoning(edge, line, &self.theme)
            })
            .collect()
    }

    /// Collapses or reveals the reasoning regions for a cleaner overview.
    /// Visibility is strictly display-only: this sets the reasoning
    /// presentation override (collapsed `false`, expanded `true`) without
    /// mutating the logged transcript, so everything is always logged either
    /// way and the state can be changed at any time. The presentation layer
    /// (`presented_rows`) applies it; reveal re-presents the logged reasoning.
    pub fn set_collapse_reasoning(&mut self, collapse: bool) {
        // The current presentation state: the override forces it (collapsed
        // when `Some(false)`), or the mode decides (collapsed when not open).
        let current = match self.reasoning_override {
            Some(open) => !open,
            None => self.mode_decision(true) != ModeDecision::Open,
        };
        if collapse == current {
            return;
        }
        self.reasoning_override = Some(!collapse);
        self.reasoning_result_collapsed = false;
        self.clamp_scroll();
        self.follow();
        // The presentation state is retained per user across invocations.
        self.persist_settings();
    }

    /// Whether any reasoning region is currently collapsed in the presentation
    /// and can be revealed: the reasoning override forces collapsed, or no
    /// override is set and the mode keeps reasoning collapsed. Display-only —
    /// the logged reasoning is always retained either way.
    pub fn can_reveal_reasoning(&self) -> bool {
        match self.reasoning_override {
            Some(open) => !open,
            // A result-arrival collapse presents every run behind a
            // placeholder, so there is something to reveal even though the
            // mode alone would keep the latest run open.
            None if self.reasoning_result_collapsed => true,
            None => self.mode_decision(true) != ModeDecision::Open,
        }
    }

    /// The tri-state presentation label for one content class (`show` / `hide` /
    /// `last`), used to state the current setting in the menu's single entry.
    ///
    /// - `show`: the override forces the class expanded (every run presented).
    /// - `hide`: the override forces the class collapsed (every run behind its
    ///   placeholder).
    /// - `last`: no override; the visibility mode decides — under `AutoCompact`
    ///   the latest run stays open and any prior run is collapsed.
    ///
    /// Display-only: everything is always logged either way and the state is
    /// changeable at any time.
    pub(super) fn content_state_label(&self, reasoning: bool) -> &'static str {
        let state = if reasoning {
            self.reasoning_override
        } else {
            self.tool_override
        };
        match state {
            Some(true) => "show",
            Some(false) => "hide",
            None => "last",
        }
    }

    /// Cycles one content class's tri-state presentation: `last` -> `show` ->
    /// `hide` -> `last`. The override is the state: `show` forces expanded
    /// (`Some(true)`), `hide` forces collapsed (`Some(false)`), `last` removes
    /// the override so the visibility mode decides. Display-only: everything is
    /// always logged either way and the state is changeable at any time.
    pub(super) fn cycle_content_state(&mut self, reasoning: bool) {
        let next = match (reasoning, self.reasoning_override, self.tool_override) {
            // reasoning class
            (true, None, _) => Some(true),
            (true, Some(true), _) => Some(false),
            (true, Some(false), _) => None,
            // tool class
            (false, _, None) => Some(true),
            (false, _, Some(true)) => Some(false),
            (false, _, Some(false)) => None,
        };
        if reasoning {
            self.reasoning_override = next;
            // A user presentation choice supersedes any transient
            // result-arrival collapse for the class.
            self.reasoning_result_collapsed = false;
        } else {
            self.tool_override = next;
            self.tool_result_collapsed = false;
        }
        self.clamp_scroll();
        self.follow();
        // The presentation state is a user-facing setting: retain it per user
        // so the next invocation restores it.
        self.persist_settings();
    }

    /// The transcript rows presented for display, applying the visibility mode
    /// to both reasoning and tool output in the same manner. Visibility is
    /// strictly display-only: `self.lines` remains the always-logged truth and
    /// is never mutated here, so everything is logged either way and the state
    /// of any region can be changed at any time.
    ///
    /// - `AutoCompact` (default): each class keeps its latest run open; any
    ///   prior run of the same class is collapsed to a placeholder row (a run
    ///   is maximal consecutive rows of one class).
    /// - `Collapsed`: every run of the class is collapsed to a placeholder.
    /// - `Expanded`: every run is presented as logged.
    /// - `Hidden`: every run of the class is not presented at all (no
    ///   placeholder stands in for it), yet remains fully logged.
    ///
    /// An explicit per-class override (`reasoning_override`/`tool_override`)
    /// forces that class expanded (`Some(true)`) or collapsed (`Some(false)`),
    /// overriding the mode; `None` follows the mode.
    pub fn presented_rows(&self) -> Vec<ScreenLine> {
        let mut presented: Vec<ScreenLine> = Vec::with_capacity(self.lines.len());
        let mut index = 0;
        // Under AutoCompact, when unpinned we freeze the prefix length at the
        // unpin boundary so prior collapsed runs stay collapsed (preventing a
        // sudden upward jump) and the run that was open at unpin time stays
        // open even if newer runs arrive below it.
        let freeze_horizon = if self.following {
            None
        } else {
            self.auto_compact_freeze_len
                .map(|len| len.min(self.lines.len()))
        };
        while index < self.lines.len() {
            let kind = self.lines[index].kind;
            if kind != LineKind::Reasoning && kind != LineKind::Tool {
                presented.push(self.lines[index].clone());
                index += 1;
                continue;
            }
            // Collect the maximal run of one class starting at `index`.
            let mut end = index + 1;
            while end < self.lines.len() && self.lines[end].kind == kind {
                end += 1;
            }
            // A run is the latest one of its class when no newer run of that
            // same class follows it within the active evaluation horizon
            // (frozen prefix while scrolled up, or the full transcript when
            // following or past the freeze boundary).
            let search_end = match freeze_horizon {
                Some(horizon) if index < horizon => horizon,
                _ => self.lines.len(),
            };
            let is_latest = !self.lines[end.min(search_end)..search_end]
                .iter()
                .any(|line| line.kind == kind);
            // The class's presentation decision: an explicit override forces
            // open (`Some(true)`) or collapsed (`Some(false)`); otherwise the
            // mode decides. A result-arrival collapse (transient, no
            // override set) collapses every run of the class, including the
            // latest, so focus stays on the result. Open presents the logged
            // rows, collapsed presents the placeholder standing in for the
            // run, hidden presents nothing at all (not even a placeholder)
            // yet the run stays logged.
            let decision = match kind {
                LineKind::Reasoning => {
                    if self.reasoning_override.is_none() && self.reasoning_result_collapsed {
                        ModeDecision::Collapsed
                    } else {
                        self.reasoning_override
                            .map(|open| {
                                if open {
                                    ModeDecision::Open
                                } else {
                                    ModeDecision::Collapsed
                                }
                            })
                            .unwrap_or(self.mode_decision(is_latest))
                    }
                }
                LineKind::Tool => {
                    if self.tool_override.is_none() && self.tool_result_collapsed {
                        ModeDecision::Collapsed
                    } else {
                        self.tool_override
                            .map(|open| {
                                if open {
                                    ModeDecision::Open
                                } else {
                                    ModeDecision::Collapsed
                                }
                            })
                            .unwrap_or(self.mode_decision(is_latest))
                    }
                }
                _ => ModeDecision::Open,
            };
            match decision {
                ModeDecision::Open => {
                    // Clone row by row rather than via `iter().cloned()` +
                    // `extend`: the latter dispatches through the trusted-len
                    // specialization, which reserves from the iterator's
                    // `size_hint` and writes assuming it is exact. A plain
                    // push loop makes no such assumption, so a future
                    // iterator change cannot turn this render path into an
                    // out-of-bounds write.
                    for line in &self.lines[index..end] {
                        presented.push(line.clone());
                    }
                }
                ModeDecision::Collapsed => {
                    // Read the sequence number from the run's first row (the
                    // block edge), which `attach_sequence` bound it to.
                    let sequence = self.lines[index..end]
                        .iter()
                        .find(|line| line.sequence.is_some())
                        .and_then(|line| line.sequence);
                    presented.extend(self.collapsed_placeholder_rows(kind, is_latest, sequence));
                }
                ModeDecision::Hidden => {}
            }
            index = end;
        }
        presented
    }

    /// The presentation decision for one class's run under the current
    /// visibility mode: under `AutoCompact` only the latest run stays open (a
    /// prior run collapses behind its placeholder once a newer one arrives);
    /// under `Expanded` every run stays open; under `Collapsed` every run
    /// collapses behind its placeholder; under `Hidden` every run is not
    /// presented at all (not even a placeholder), yet remains logged. The
    /// semantics are identical for reasoning and tool output, in the same
    /// manner for both.
    fn mode_decision(&self, is_latest: bool) -> ModeDecision {
        match self.visibility {
            VisibilityMode::AutoCompact => {
                if is_latest {
                    ModeDecision::Open
                } else {
                    ModeDecision::Collapsed
                }
            }
            VisibilityMode::Expanded => ModeDecision::Open,
            VisibilityMode::Collapsed => ModeDecision::Collapsed,
            VisibilityMode::Hidden => ModeDecision::Hidden,
        }
    }

    /// Toggles the region under the cursor on a single click. A click on a
    /// reasoning or tool-input region (or on its collapsed placeholder) toggles
    /// that region's presentation — expanded when collapsed, collapsed when
    /// open. Toggling the reasoning override and the tool override is
    /// display-only: everything is always logged either way, the state can be
    /// changed at any time, and only the presentation changes. A click on a
    /// result region (tool result, final answer) or on ordinary output does not
    /// toggle: the result is never collapsed or hidden, and ordinary output is
    /// not a region.
    ///
    /// `row`/`column` are terminal-relative. The transcript area starts below
    /// the header (one row) and stats (one row), and its box's single top edge
    /// consumes one more row, so the first presented content row is at frame
    /// row 3; the clicked row maps to the presented row at `row - 3 + scroll`.
    /// Clicks above the transcript (header, stats), on the edge, on ordinary
    /// output, or beyond the presented rows do not toggle.
    pub fn handle_transcript_press(&mut self, row: u16, column: u16) {
        let presented = self.presented_rows();
        // Above the transcript's first content row (the header row, the stats
        // row, and the box's single top edge) the click is not on a region:
        // do nothing.
        if row < TRANSCRIPT_FIRST_CONTENT_ROW {
            return;
        }
        // The first content row is frame row TRANSCRIPT_FIRST_CONTENT_ROW, so a
        // click maps to the presented row at `row - that + scroll`.
        // The subtraction never underflows (the click is on the transcript, per
        // the guard above); clamp the scroll to the rendered window and saturate
        // on addition so off-screen clicks are ignored.
        let max_scroll = presented
            .len()
            .saturating_sub(usize::from(self.visible_rows()));
        let effective_scroll = usize::from(self.scroll).min(max_scroll);
        let presented_row = (usize::from(row) - usize::from(TRANSCRIPT_FIRST_CONTENT_ROW))
            .saturating_add(effective_scroll);
        if presented_row >= presented.len() {
            return;
        }
        let kind = presented[presented_row].kind;
        match kind {
            LineKind::Reasoning => self.set_collapse_reasoning(!self.can_reveal_reasoning()),
            LineKind::Tool => {
                // Toggle the tool-input override in the same manner: expanded
                // when collapsed, collapsed when open.
                let current = match self.tool_override {
                    Some(open) => open,
                    None if self.tool_result_collapsed => false,
                    None => self.mode_decision(true) == ModeDecision::Open,
                };
                self.tool_override = Some(!current);
                self.tool_result_collapsed = false;
                self.clamp_scroll();
                self.follow();
                // The presentation state is retained per user across invocations.
                self.persist_settings();
            }
            // A collapsed region is presented as its placeholder row, which
            // stands in for the region it collapsed. Clicking the placeholder
            // toggles that region back, in the same manner: the class is read
            // from the placeholder's text.
            LineKind::Placeholder | LineKind::PlaceholderContinuation => {
                let text = presented[presented_row].line.to_string();
                if text.contains("thinking hidden") {
                    self.set_collapse_reasoning(!self.can_reveal_reasoning());
                } else if text.contains("tool output") {
                    let current = match self.tool_override {
                        Some(open) => open,
                        None if self.tool_result_collapsed => false,
                        None => self.mode_decision(true) == ModeDecision::Open,
                    };
                    self.tool_override = Some(!current);
                    self.tool_result_collapsed = false;
                    self.clamp_scroll();
                    self.follow();
                    // The presentation state is retained per user across invocations.
                    self.persist_settings();
                }
            }
            // A result region (tool result, final answer) is never collapsed or
            // hidden: a click on it does nothing. Ordinary output is not a
            // region: a click on it does nothing. The user's prompt rows are
            // likewise never collapsed: a click on them does nothing.
            LineKind::ToolResult | LineKind::Normal | LineKind::Prompt => {}
        }
        // Keep the position record so a future interaction can still read the
        // last click position; single-click toggling does not require it.
        self.last_click = Some((row, column, Instant::now()));
    }

    /// The placeholder rows standing in for one collapsed class run at the
    /// current width and theme: reasoning keeps its thinking placeholder, tool
    /// output keeps its own, in the same manner. Display-only — the logged rows
    /// remain in `self.lines` either way.
    fn collapsed_placeholder_rows(
        &self,
        kind: LineKind,
        is_latest: bool,
        sequence: Option<u64>,
    ) -> Vec<ScreenLine> {
        let text = match kind {
            LineKind::Reasoning => collapse_placeholder_text(sequence),
            LineKind::Tool => collapsed_tool_placeholder_text(is_latest, sequence),
            _ => collapse_placeholder_text(sequence),
        };
        wrap(&text, self.content_width())
            .into_iter()
            .enumerate()
            .map(|(index, text)| {
                ScreenLine::plain(
                    text,
                    self.theme.reasoning_placeholder,
                    if index == 0 {
                        LineKind::Placeholder
                    } else {
                        LineKind::PlaceholderContinuation
                    },
                    self.theme.reasoning_bg,
                )
            })
            .collect()
    }

    /// Renders the live stats bar, or an empty string before any progress.
    ///
    /// Every field is padded to a fixed width so the values hold their columns
    /// while magnitudes change: the bar re-renders many times a second, and
    /// shifting text reads as flicker. The layout follows the conventions of
    /// `llama-server`'s per-prompt metrics:
    ///
    /// `⚡      52 t/s · ctx ▇▇▇▇▇▇▇░ +87% 14.2k/16.4k · 123.4k tok · 3:46`
    ///
    /// `t/s` is the one consolidated speed figure: session-wide generation
    /// throughput over decode time (prompt processing, tool execution, and
    /// think time excluded) — comparable to what `llama-server` reports and
    /// stable across the whole session, never changing basis between
    /// reasoning, streaming, and tool-call phases; `ctx` is the live context
    /// utilization;
    /// the `tok` figure is cumulative provider processing (input + output)
    /// since the prompt started; the trailing figure is elapsed time. The
    /// compaction field appears only while the live context is past the
    /// warm-up threshold, i.e. only when compaction is actually in play.
    pub fn stats_line(&self) -> String {
        self.format_stats_line(false)
    }

    pub(super) fn reset_stats(&mut self) {
        self.stats = None;
        self.last_growth = None;
    }

    /// Keeps the core statistics visible by dropping padding and graphs on narrow rows.
    pub fn stats_line_for_width(&self, width: usize) -> String {
        let full = self.stats_line();
        if unicode_width::UnicodeWidthStr::width(full.as_str()) <= width {
            return full;
        }
        let compact = self.format_stats_line(true);
        if unicode_width::UnicodeWidthStr::width(compact.as_str()) <= width {
            return compact;
        }
        let Some(stats) = self.stats else {
            return String::new();
        };
        let context_marker = if stats.telemetry.context_observed {
            ""
        } else {
            "~"
        };
        let usage_marker = match stats.token_accounting {
            crate::session::TokenAccounting::Provider => "",
            crate::session::TokenAccounting::Estimated => "~",
            crate::session::TokenAccounting::Unavailable => "≥",
        };
        let context = if stats.context_limit == 0 {
            "ctx unavailable".into()
        } else {
            format!(
                "ctx {context_marker}{:.0}% {}/{}",
                stats.utilization.clamp(0.0, 1.0) * 100.0,
                format_number(stats.context_tokens as f64),
                format_number(stats.context_limit as f64)
            )
        };
        let usage = if stats.token_accounting == crate::session::TokenAccounting::Unavailable
            && stats.total_tokens == 0
        {
            "usage unavailable".into()
        } else {
            format!(
                "{usage_marker}{} tok",
                format_number(stats.total_tokens as f64)
            )
        };
        let mut parts = vec![
            context,
            format!("{} comp", stats.compactions),
            usage,
            format_elapsed(stats.elapsed_secs),
        ];
        if stats.telemetry.rollovers > 0 {
            parts.insert(2, format!("{} fresh", stats.telemetry.rollovers));
        }
        if let Some(rate) = stats.generation_tokens_per_sec {
            parts.push(format!("{} t/s", format_number(rate)));
        }
        let mut line = String::new();
        for part in parts {
            let needed = unicode_width::UnicodeWidthStr::width(line.as_str())
                + usize::from(!line.is_empty()) * 3
                + unicode_width::UnicodeWidthStr::width(part.as_str());
            if needed <= width {
                if !line.is_empty() {
                    line.push_str(" · ");
                }
                line.push_str(&part);
            }
        }
        line
    }

    fn format_stats_line(&self, compact: bool) -> String {
        let Some(stats) = self.stats else {
            return String::new();
        };
        // The one consolidated speed figure, with a `~` marker while it is the
        // streamed output estimate and a `?` when the provider reports no usage
        // at all. Every figure pads to the same width so the "t/s" label stays
        // in one column across the transition; the column never changes basis
        // between phases, so the figures do not jump around.
        let speed = match (stats.token_accounting, stats.generation_tokens_per_sec) {
            (_, Some(rate)) if stats.telemetry.generation_provider => {
                format!("{:>6}", format_number(rate))
            }
            (crate::session::TokenAccounting::Unavailable, _) => "      ?".to_owned(),
            (crate::session::TokenAccounting::Estimated, Some(rate)) => {
                format!("{:>6}", format!("~{}", format_number(rate)))
            }
            (crate::session::TokenAccounting::Provider, Some(rate)) => {
                format!("{:>6}", format_number(rate))
            }
            (_, None) => "      —".to_owned(),
        };
        let limit = format_number(stats.context_limit as f64);
        let current = format_number(stats.context_tokens as f64);
        let marker =
            if !stats.telemetry.context_observed && !stats.telemetry.capacity_source.is_empty() {
                "~"
            } else {
                ""
            };
        let context = if stats.context_limit == 0 {
            "ctx unavailable".into()
        } else if compact {
            format!(
                "ctx {marker}{:.0}% {current}/{limit}",
                stats.utilization.clamp(0.0, 1.0) * 100.0
            )
        } else {
            format!(
                "ctx {marker}{}{:>5.0}% {current:>width$}/{limit}",
                bargraph(stats.utilization, 8),
                stats.utilization.clamp(0.0, 1.0) * 100.0,
                width = limit.len()
            )
        };
        let speed = if compact { speed.trim() } else { &speed };
        let mut parts = vec![
            format!("⚡ {speed} t/s"),
            context,
            format!("compactions {}", stats.compactions),
        ];
        if stats.telemetry.rollovers > 0 {
            parts.push(format!("fresh {}", stats.telemetry.rollovers));
        }
        if !compact && stats.compaction_progress > 0.0 {
            let eta_suffix = match stats.eta_secs {
                Some(secs) => format!(" (in {})", format_eta(secs)),
                None => String::new(),
            };
            parts.push(format!(
                "compaction {}{:.0}%{}",
                bargraph(stats.compaction_progress, 8),
                stats.compaction_progress.clamp(0.0, 1.0) * 100.0,
                eta_suffix
            ));
        }
        let usage_part = match stats.token_accounting {
            crate::session::TokenAccounting::Provider => {
                format!("{:>9} tok", format_number(stats.total_tokens as f64))
            }
            crate::session::TokenAccounting::Estimated => {
                format!(
                    "{:>10} tok",
                    format!("~{}", format_number(stats.total_tokens as f64))
                )
            }
            crate::session::TokenAccounting::Unavailable if stats.total_tokens > 0 => {
                format!(
                    "{} tok observed (partial)",
                    format_number(stats.total_tokens as f64)
                )
            }
            crate::session::TokenAccounting::Unavailable => "provider usage unavailable".into(),
        };
        if compact {
            parts.push(format!(
                "{} · {}",
                usage_part.trim(),
                format_elapsed(stats.elapsed_secs)
            ));
        } else {
            parts.push(format!(
                "{usage_part} · {:>7}",
                format_elapsed(stats.elapsed_secs)
            ));
            if stats.token_accounting != crate::session::TokenAccounting::Unavailable
                || stats.input_tokens > 0
                || stats.output_tokens > 0
            {
                parts.push(format!(
                    "{} in / {} out",
                    format_number(stats.input_tokens as f64),
                    format_number(stats.output_tokens as f64)
                ));
            }
            if !matches!(stats.telemetry.capacity_source, "" | "provider") {
                parts.push(format!("limit: {}", stats.telemetry.capacity_source));
            }
            // Phase one-liners, mirroring the prefill figure: each phase
            // reports its own tokens and rate, so the operator can see
            // whether a slow turn spent its time thinking, generating
            // answer, or evaluating the prompt — not just one blended
            // speed. Prefill shows its evaluation time always (the
            // pre-existing figure), with the evaluated (non-cached)
            // token rate appended only when a token count was actually
            // reported and the time is positive; the answer rate is the
            // provider's generation rate (the same basis as the `⚡`
            // column); the thinking rate reuses that rate over the
            // generation-token count, which is the only token split the
            // provider reports. A phase with no measurement yet is
            // omitted rather than shown as a misleading zero.
            if let Some(seconds) = stats.telemetry.prompt_seconds {
                match stats.telemetry.prompt_eval_tokens.filter(|_| seconds > 0.0) {
                    Some(eval_tokens) => parts.push(format!(
                        "prefill {seconds:.1}s · {} t/s",
                        format_number(eval_tokens as f64 / seconds)
                    )),
                    None => parts.push(format!("prefill {seconds:.1}s")),
                }
            }
            if let Some(rate) = stats.generation_tokens_per_sec {
                parts.push(format!("output {} t/s", format_number(rate)));
            }
            if let (Some(rate), Some(generated)) = (
                stats.generation_tokens_per_sec,
                stats.telemetry.generation_tokens,
            ) {
                parts.push(format!(
                    "thinking {} tok · {} t/s",
                    format_number(generated as f64),
                    format_number(rate)
                ));
            }
            if let Some(cached) = stats.telemetry.cached_input_tokens {
                parts.push(format!("{} cached", format_number(cached as f64)));
            }
        }
        parts.join(if compact { " · " } else { "  ·  " })
    }

    /// Processes one key event and reports what the runner should do.
    ///
    /// Editing keys (characters, Enter as newline, Backspace, arrows, Home/
    /// End, Delete, word motions) are handled by the embedded multiline editor;
    /// the control keys below are intercepted first.
    pub fn on_key(&mut self, key: KeyEvent) -> KeyAction {
        // Modal overlays intercept their own keys before the editor or live keys.
        match self.overlay {
            Overlay::Menu => return self.handle_menu_key(key),
            Overlay::History => return self.handle_history_key(key),
            Overlay::Replay => return self.handle_replay_key(key),
            Overlay::ThemePicker => return self.handle_theme_picker_key(key),
            Overlay::ModelPicker => return self.handle_model_picker_key(key),
            Overlay::EffortPicker => return self.handle_effort_picker_key(key),
            Overlay::About => {
                match key.code {
                    KeyCode::Esc | KeyCode::Enter => {
                        self.overlay = Overlay::None;
                    }
                    _ => {}
                }
                return KeyAction::Idle;
            }
            Overlay::None => {}
        }
        if self.show_help {
            if self.handle_help_key(key) {
                self.show_help = false;
            }
            return KeyAction::Idle;
        }
        match (key.code, key.modifiers) {
            (KeyCode::Char('c'), KeyModifiers::CONTROL) => {
                if self.running {
                    self.status = "cancelling".to_owned();
                    KeyAction::Cancel
                } else {
                    self.should_quit = true;
                    KeyAction::Quit
                }
            }
            // Ctrl-Q is the reliable, immediate exit: it quits regardless of a
            // running turn or a staged prompt, unlike Ctrl+C which needs a
            // second press once idle and Ctrl-D only quits with an empty prompt.
            (KeyCode::Char('q'), KeyModifiers::CONTROL) => {
                self.should_quit = true;
                KeyAction::Quit
            }
            (KeyCode::Char('d'), KeyModifiers::CONTROL) => {
                if self.editor.is_empty() {
                    self.should_quit = true;
                    KeyAction::Quit
                } else {
                    KeyAction::Idle
                }
            }
            // Ctrl+Enter always submits. Enter submits when the cursor is on a
            // blank line below the first (so a double-Enter sends) and otherwise
            // inserts a newline. Shift+Enter always inserts a newline, which is
            // the safe way to add blank lines inside a multi-line prompt.
            (KeyCode::Enter, KeyModifiers::CONTROL) => {
                self.submit();
                KeyAction::Submit
            }
            (KeyCode::Enter, KeyModifiers::NONE) if self.submit_on_blank_line() => {
                KeyAction::Submit
            }
            (KeyCode::Enter, KeyModifiers::SHIFT | KeyModifiers::NONE) => {
                self.editor.input(key);
                KeyAction::Idle
            }
            (KeyCode::Tab, KeyModifiers::NONE) => {
                self.cycle_model(true);
                KeyAction::Idle
            }
            // Shift+Tab arrives as `BackTab` on most terminals (or as Tab with
            // SHIFT on others); both cycle the thinking effort.
            (KeyCode::BackTab, _) | (KeyCode::Tab, KeyModifiers::SHIFT) => {
                self.cycle_effort(true);
                KeyAction::Idle
            }
            (KeyCode::Char('p'), KeyModifiers::CONTROL) => {
                self.history_prev();
                KeyAction::Idle
            }
            // Ctrl+N starts a fresh session: the transcript clears and the
            // runner restarts the model conversation (a running turn is
            // replaced, so its effect is a clean slate).
            (KeyCode::Char('n'), KeyModifiers::CONTROL) => {
                self.new_session();
                KeyAction::NewSession
            }
            (KeyCode::Esc, _) => {
                // Esc closes the help overlay, otherwise it opens the action menu.
                if self.show_help {
                    self.show_help = false;
                } else {
                    self.open_menu();
                }
                KeyAction::Idle
            }
            (KeyCode::Char('h'), KeyModifiers::CONTROL) => {
                self.show_help = true;
                KeyAction::Idle
            }
            (KeyCode::Char('s'), KeyModifiers::CONTROL) => {
                self.cycle_theme();
                KeyAction::Idle
            }
            (KeyCode::PageUp, _) => {
                self.unpin_follow();
                self.scroll_back(self.visible_rows());
                KeyAction::Idle
            }
            (KeyCode::PageDown, _) => {
                self.scroll_transcript_down(self.visible_rows());
                KeyAction::Idle
            }
            // Ctrl+End jumps to the newest output and resumes auto-follow;
            // plain End stays with the editor for cursor motions.
            (KeyCode::Home, KeyModifiers::CONTROL) => {
                self.unpin_follow();
                self.scroll = 0;
                KeyAction::Idle
            }
            (KeyCode::End, KeyModifiers::CONTROL) => {
                self.pin_follow();
                KeyAction::Idle
            }
            (KeyCode::Char('l'), KeyModifiers::CONTROL) => {
                self.clear_screen();
                KeyAction::Idle
            }
            // Reveal/collapse of reasoning and tool output is a menu action
            // (Esc menu), not a key press: a plain T types into the prompt, so
            // the reveal choice lives in the menu where it can state the
            // session-log sequence number and open the file by number.
            // Ctrl+T is no longer a reasoning toggle.
            (KeyCode::Char('t'), KeyModifiers::CONTROL) => KeyAction::Idle,
            // Ctrl+Insert copies the transcript to the clipboard via the OSC 52
            // escape (see copy_to_clipboard). Ctrl+C is handled above: a running
            // turn cancels, an idle Ctrl+C quits.
            (KeyCode::Char('c'), KeyModifiers::SHIFT)
            | (KeyCode::Insert, KeyModifiers::CONTROL) => {
                self.copy_to_clipboard();
                KeyAction::Idle
            }
            // Everything else goes to the multiline editor, which handles Enter
            // as a newline, characters, Backspace, and cursor motions.
            _ => {
                self.editor.input(key);
                KeyAction::Idle
            }
        }
    }

    /// Builds the OSC 52 clipboard escape that copies the transcript to the
    /// terminal's primary selection.
    ///
    /// The transcript lines are pre-wrapped at the *inner* width (width minus the
    /// two border columns), so they never contain the box's `│` characters — the
    /// frame is drawn solely by the terminal widget and never reaches the buffer.
    /// Copy therefore emits the stored lines verbatim, then strips trailing
    /// whitespace from each line so nothing but real content lands on the
    /// clipboard. The content is base64-encoded and wrapped in the OSC 52 escape
    /// (ST via the ANSI bell); a terminal that speaks OSC 52 (Alacritty, Kitty,
    /// iTerm2, WezTerm, GNOME Terminal) then places it on the clipboard.
    fn clipboard_escape(&self) -> Option<String> {
        // Strip trailing whitespace per line, drop fully-empty trailing lines so
        // pasted content reads cleanly, and join without a trailing newline so a
        // pasted block has no dangling line break.
        let mut cleaned: Vec<String> = Vec::new();
        for line in &self.lines {
            let text = line.line.to_string();
            let trimmed = text.trim_end().to_owned();
            // Keep internal blank lines (blank paragraphs) but remember whether
            // the very last lines were empty so we can trim the tail.
            cleaned.push(trimmed);
        }
        while cleaned.last().is_some_and(|line| line.is_empty()) {
            cleaned.pop();
        }
        if cleaned.is_empty() {
            return None;
        }
        let content = cleaned.join("\n");
        let encoded = base64_encode(content.as_bytes());
        let mut escape = String::with_capacity(encoded.len() + 8);
        escape.push('\u{1b}');
        escape.push_str("]52;c;");
        escape.push_str(&encoded);
        escape.push('\u{7}');
        Some(escape)
    }

    /// Stages a copy of the transcript to the clipboard escape. The escape is
    /// emitted to stdout by the event loop via [`App::emit_pending_osc_52`] so the
    /// write stays out of the key handler's synchronous path.
    fn copy_to_clipboard(&mut self) {
        let escape = self.clipboard_escape();
        if escape.as_deref() == self.last_copied_escape.as_deref() {
            return;
        }
        self.last_copied_escape = escape.clone();
        self.pending_osc_52 = escape;
    }

    /// The OSC 52 escape awaiting emission, if any. Called by the event loop so
    /// the write goes through the loop's stdout handle and the escape is cleared
    /// after being sent.
    pub fn take_pending_osc_52(&mut self) -> Option<String> {
        self.pending_osc_52.take()
    }

    /// Emits any staged OSC 52 clipboard escape to the terminal's stdout,
    /// clearing the pending copy once it has been sent.
    pub fn emit_pending_osc_52(&mut self) -> Result<()> {
        if let Some(escape) = self.take_pending_osc_52() {
            self.pending_osc_52 = None;
            std::io::stdout().write_all(escape.as_bytes())?;
        }
        Ok(())
    }

    fn submit(&mut self) {
        let text: String = self.editor.lines().join("\n");
        if text.trim().is_empty() {
            return;
        }
        // Several configured models and no active match: the session defers the
        // load until the user picks a model (Tab), so an unsent prompt is held.
        if self.model.is_none() && !self.model_discovery_pending {
            self.note(
                self.theme.warn,
                "no model selected — press Tab to choose one (the prompt is kept)",
            );
            return;
        }
        if text.chars().count() > MAX_PROMPT_CHARS {
            self.note(
                self.theme.warn,
                &format!(
                    "prompt is longer than {MAX_PROMPT_CHARS} characters; shorten it before sending"
                ),
            );
            return;
        }
        self.history.push(text.clone());
        self.history_index = None;
        self.note(self.theme.prompt.fg.unwrap_or_default(), "You:");
        // Render the user's prompt with Markdown support, preserving the
        // line structure the user wrote (single newlines become hard breaks)
        // and carrying the prompt voice so it reads distinct from the agent.
        if !text.trim().is_empty() {
            self.push_prompt_markdown_block(text.clone());
        }
        self.editor.clear();
        if self.running {
            self.status = "queued".to_owned();
        }
        self.pending_prompt = Some(text);
    }

    /// Inserts a newline unless the cursor sits on a blank line below the first
    /// line, in which case it submits the prompt and returns true. This makes a
    /// double-Enter send while still allowing multi-line prompts to be edited.
    fn submit_on_blank_line(&mut self) -> bool {
        let (row, _) = self.editor.cursor();
        let blank = self
            .editor
            .lines()
            .get(row)
            .is_none_or(|line| line.is_empty());
        if row >= 1 && blank {
            self.submit();
            true
        } else {
            false
        }
    }

    /// Takes the staged prompt out of the app state, if one is pending.
    pub fn take_pending_prompt(&mut self) -> Option<String> {
        self.pending_prompt.take()
    }

    /// Cycles the selected model to the next configured id (Tab). The change
    /// applies to the next prompt; the runner restarts the session for it.
    fn cycle_model(&mut self, forward: bool) {
        if self.models.len() <= 1 {
            return;
        }
        let current = self
            .model
            .as_ref()
            .and_then(|model| self.models.iter().position(|id| id == model))
            .unwrap_or(0);
        let next = if forward {
            (current + 1) % self.models.len()
        } else {
            if current == 0 {
                self.models.len() - 1
            } else {
                current - 1
            }
        };
        self.model = Some(self.models[next].clone());
        // Selecting an agent restores its retained preferred thinking effort
        // automatically (the per-agent preference from the per-user store).
        self.apply_retained_effort();
        self.note(
            self.theme.dim,
            &format!(
                "model → {} (applies to the next idle task; new session cancels active work)",
                self.model.as_deref().unwrap_or("?")
            ),
        );
        self.persist_settings();
    }

    /// Applies the retained per-agent thinking effort for the currently
    /// selected model, when the effort is locally selectable and the per-user
    /// store holds a preference for it. Selecting the same agent again — in
    /// this run or the next invocation — gets its preferred effort
    /// automatically and reliably.
    pub(super) fn apply_retained_effort(&mut self) {
        if matches!(self.effort_mode, EffortMode::Observed(_)) {
            return;
        }
        let Some(id) = self.model.as_deref() else {
            return;
        };
        let Some(path) = self.settings_path.as_deref() else {
            return;
        };
        if let Ok(retained) = crate::settings::Settings::load(path)
            && let Some(effort) = retained.effort_for(id)
            && effort != self.effort
        {
            self.effort = effort;
            self.effort_selection = EFFORTS.iter().position(|e| *e == effort).unwrap_or(3);
            self.note(
                self.theme.dim,
                &format!(
                    "thinking effort → {} (retained preference for {})",
                    effort.as_str(),
                    id
                ),
            );
        }
    }

    /// Cycles the thinking effort through the valid enum values (Shift+Tab).
    fn cycle_effort(&mut self, forward: bool) {
        if matches!(self.effort_mode, EffortMode::Observed(_)) {
            return;
        }
        let current = EFFORTS
            .iter()
            .position(|effort| *effort == self.effort)
            .unwrap_or(3);
        let next = if forward {
            (current + 1) % EFFORTS.len()
        } else {
            if current == 0 {
                EFFORTS.len() - 1
            } else {
                current - 1
            }
        };
        self.effort = EFFORTS[next];
        self.note(
            self.theme.dim,
            &format!(
                "thinking effort → {} (applies to the next idle task; new session cancels active work)",
                self.effort.as_str()
            ),
        );
        // The effort is a per-user setting, retained per agent (model id):
        // selecting this agent again next time restores its preferred effort.
        self.persist_settings();
    }

    /// Flushes accumulated streamed text into the transcript. Whatever remains
    /// (an incomplete paragraph or an unclosed fence) is rendered as Markdown so
    /// a trailing fragment still reads horizontally.
    fn flush_pending_text(&mut self) {
        if let Some(block) = self.pending_text.flush_all() {
            self.push_markdown_block(block);
        }
    }

    /// Flushes every complete block in the pending buffer as ONE Markdown
    /// block, not one render per paragraph. A block is either a paragraph
    /// (terminated by a blank line, `\n\n`) or a fenced code block
    /// (terminated by its closing fence). Lone newlines are soft breaks kept
    /// in the buffer until a flush trigger, so a streamed sentence flows on
    /// rows rather than one short row per token. Fences are matched so a
    /// code block is never split across flushes even when it contains blank
    /// lines. Joining the completed blocks before rendering keeps a single
    /// task's streamed answer together: rendering each paragraph separately
    /// spaced every paragraph out with blank rows (each render's code
    /// padding and the paragraph separator), so one answer read as many
    /// disconnected blocks instead of one block of output.
    fn flush_paragraphs(&mut self) {
        let blocks = self.pending_text.flush_completed();
        if blocks.is_empty() {
            return;
        }
        self.push_markdown_block(blocks.concat());
    }

    /// Renders one Markdown block and appends its styled rows to the transcript.
    /// Blank-only blocks (e.g. the separator consumed with a paragraph) add
    /// nothing, and the raw source is retained on the first row so resize can
    /// re-render the block at a new width.
    fn push_markdown_block(&mut self, md: String) {
        if md.trim().is_empty() {
            return;
        }
        let mut renderer = MarkdownRenderer::new();
        renderer.set_width(self.content_width());
        renderer.set_syntax_theme(self.theme.syntax_theme.as_deref());
        renderer.set_panel_bg(crate::markdown::terminal_bg_for_panel(self.theme.panel_bg));
        let rows = renderer.render(&md);
        // No blank row is added before or after the block: the renderer's
        // own paragraph spacing (the blank rows between Markdown blocks
        // inside `md`) is the only spacing. Padding every code block with
        // an extra blank row on both sides spaced one task's output out
        // into disconnected blocks with an empty line before and after
        // each, so consecutive blocks read as separate items rather than
        // one block of output.
        for (index, row) in rows.into_iter().enumerate() {
            // Highlighted code keeps its indentation and gets the theme's code
            // patch; everything else sits on the plain panel background so the
            // black output stays uniform.
            let bg = if row.is_code {
                self.theme
                    .markdown
                    .code_bg
                    .bg
                    .unwrap_or(self.theme.panel_bg)
            } else {
                self.theme.panel_bg
            };
            self.lines.push(ScreenLine {
                line: row.line,
                kind: LineKind::Normal,
                md: Some(if index == 0 {
                    MarkdownRow::Start(md.clone())
                } else {
                    MarkdownRow::Continuation
                }),
                bg,
                reasoning_first: false,
                sequence: None,
            });
        }
        self.maybe_truncate();
        self.follow();
    }

    /// Renders the user's prompt as a Markdown block in the prompt voice,
    /// preserving the line structure the user wrote: every single newline
    /// becomes a Markdown hard break ([`preserve_prompt_breaks`]), so the
    /// rendered prompt keeps the lines the user typed instead of folding them
    /// into paragraphs. The rows carry [`LineKind::Prompt`], so a theme
    /// switch recolours them with the new prompt voice and a resize
    /// re-renders them at the new width with the voice intact.
    fn push_prompt_markdown_block(&mut self, md: String) {
        if md.trim().is_empty() {
            return;
        }
        let md = preserve_prompt_breaks(&md);
        let mut renderer = MarkdownRenderer::new();
        renderer.set_width(self.content_width());
        renderer.set_syntax_theme(self.theme.syntax_theme.as_deref());
        renderer.set_panel_bg(crate::markdown::terminal_bg_for_panel(self.theme.panel_bg));
        let rows = renderer.render(&md);
        let is_code_block = rows.first().is_some_and(|row| row.is_code);
        if is_code_block && !self.lines.is_empty() {
            let last = &self.lines[self.lines.len() - 1];
            if !last.line.to_string().is_empty() {
                self.lines.push(ScreenLine::plain(
                    "",
                    Style::default(),
                    LineKind::Normal,
                    self.theme.panel_bg,
                ));
            }
        }
        for (index, row) in rows.into_iter().enumerate() {
            let bg = if row.is_code {
                self.theme
                    .markdown
                    .code_bg
                    .bg
                    .unwrap_or(self.theme.panel_bg)
            } else {
                self.theme.panel_bg
            };
            // The prompt voice rides on the row's line style: ratatui paints
            // it onto every cell a span does not already colour, so plain
            // prose renders in the prompt voice while Markdown constructs
            // (headings, links, bullets, code) keep their own colors.
            let mut line = row.line;
            if !row.is_code {
                line.style = Style::default()
                    .fg(self.theme.prompt.fg.unwrap_or_default())
                    .bg(self.theme.panel_bg);
            }
            self.lines.push(ScreenLine {
                line,
                kind: LineKind::Prompt,
                md: Some(if index == 0 {
                    MarkdownRow::Start(md.clone())
                } else {
                    MarkdownRow::Continuation
                }),
                bg,
                reasoning_first: false,
                sequence: None,
            });
        }
        if is_code_block {
            self.lines.push(ScreenLine::plain(
                "",
                Style::default(),
                LineKind::Normal,
                self.theme.panel_bg,
            ));
        }
        self.maybe_truncate();
        self.follow();
    }

    /// Flushes accumulated streamed text and reasoning together so the transcript
    /// advances at the same boundaries (tool events, turn finish, notes, ...).
    fn flush_pending(&mut self) {
        self.flush_pending_text();
        self.flush_pending_reasoning();
    }

    /// Evicts the oldest lines past MAX_LINES so the transcript stays bounded,
    /// keeping the scroll offset anchored to the bottom while doing so.
    /// Bounds the logged transcript by dropping the oldest rows once it exceeds
    /// the maximum. Visibility is strictly display-only and presentation is
    /// applied at render time, so there is no hidden store to evict here: the
    /// logged rows are simply bounded, and the scroll offset follows.
    fn maybe_truncate(&mut self) {
        if self.lines.len() > MAX_LINES {
            let overflow = self.lines.len() - MAX_LINES;
            self.lines.drain(0..overflow);
            if let Some(freeze) = &mut self.auto_compact_freeze_len {
                *freeze = freeze.saturating_sub(overflow);
            }
            self.scroll = self
                .scroll
                .saturating_sub(overflow.min(usize::from(u16::MAX)) as u16);
            self.clamp_scroll();
        }
    }

    /// The scroll offset that views the newest (last) line, i.e. the bottom.
    /// The scroll offset that views the newest (last) *presented* line, i.e. the
    /// bottom of what the visibility mode actually shows. Auto-follow and the
    /// scroll clamp pin to this, so the latest presented content is always at
    /// the bottom even when prior regions are collapsed; everything remains
    /// logged in `self.lines` either way.
    fn bottom_offset(&self) -> u16 {
        self.presented_rows()
            .len()
            .saturating_sub(self.visible_rows() as usize)
            .min(usize::from(u16::MAX)) as u16
    }

    /// While the view is pinned to the bottom (auto-follow), keep it pinned as
    /// new lines are appended. Escaping upward with a scroll unpins this.
    fn follow(&mut self) {
        if self.following {
            self.scroll = self.bottom_offset();
        }
    }

    /// Unpins auto-follow while keeping the current presentation stable:
    /// syncs `scroll` to the live bottom first and captures the current
    /// `self.lines.len()` as the `AutoCompact` freeze horizon so scrolling up
    /// never expands prior collapsed blocks or jumps the viewport.
    fn unpin_follow(&mut self) {
        if self.following {
            self.scroll = self.bottom_offset();
            self.following = false;
            self.auto_compact_freeze_len = Some(self.lines.len());
        }
    }

    /// Re-pins auto-follow to the live bottom: clears any frozen `AutoCompact`
    /// horizon and sets `following = true` *before* computing `bottom_offset()`
    /// so `scroll` always matches the live presented row count.
    fn pin_follow(&mut self) {
        self.following = true;
        self.auto_compact_freeze_len = None;
        self.scroll = self.bottom_offset();
    }

    /// Advances the transcript scroll downward by `amount`, re-pinning to the
    /// live bottom as soon as the viewport reaches or passes the current end.
    fn scroll_transcript_down(&mut self, amount: u16) {
        self.scroll_forward(amount);
        let bottom = self.bottom_offset();
        if self.scroll >= bottom {
            self.pin_follow();
        }
    }

    fn clear_screen(&mut self) {
        self.lines.clear();
        self.scroll = 0;
        self.auto_compact_freeze_len = None;
        self.reasoning_result_collapsed = false;
        self.tool_result_collapsed = false;
    }

    fn note(&mut self, color: Color, text: &str) {
        self.push_wrapped(color, text);
    }

    /// Binds the exact durable session-log message-file sequence number to the
    /// block run the runtime just presented for the matching message class, so
    /// the placeholder and the menu can state the number and the file can be
    /// opened by it. The number is attached to the first row of the latest run
    /// of the class (the block edge), which is the row the placeholder stands
    /// in for and the row the menu reads the number from.
    fn attach_sequence(&mut self, kind: &'static str, sequence: u64) {
        let line_kind = match kind {
            "reasoning" => LineKind::Reasoning,
            "tool_dispatch" => LineKind::Tool,
            "tool_result" => LineKind::ToolResult,
            _ => return,
        };
        // Find the first row of the latest run of the class: the last row of
        // that kind, then walk back to the run's first row (the block edge).
        let Some(last_index) = self.lines.iter().rposition(|line| line.kind == line_kind) else {
            return;
        };
        let mut first_index = last_index;
        while first_index > 0 && self.lines[first_index - 1].kind == line_kind {
            first_index -= 1;
        }
        self.lines[first_index].sequence = Some(sequence);
    }

    /// Pushes one tool-input notice row (a tool call) and classifies it as the
    /// tool-input region. Presentation of regions (auto-compact, collapsed,
    /// expanded, hidden) is applied at render time from `visibility` and the
    /// per-region toggles, so everything stays logged in the transcript either
    /// way — visibility is strictly display-only. Under auto-mode a result
    /// arrival collapses prior tool-input regions so focus stays on the result.
    fn note_tool(&mut self, color: Color, text: &str) {
        let before = self.lines.len();
        self.push_wrapped(color, text);
        // Classify exactly the rows this notice pushed as the tool-input region;
        // earlier rows keep their classification.
        for line in &mut self.lines[before..] {
            line.kind = LineKind::Tool;
        }
    }

    /// Renders a proposed call's payload preview directly under its tool
    /// notice, as tool-input rows so the tool-output setting governs it
    /// like the notice. An `edit_file` diff renders as a fenced `diff`
    /// block (`-` removed / `+` added); a `write_file` / `append_file`
    /// preview renders as a fenced block tagged with the target file's
    /// extension, so Blad syntax-highlights the written contents; a
    /// patch preview renders as a fenced `diff` block. Blank lines are
    /// preserved by the fence, and the rows keep the tool-input
    /// classification, so collapsing the tool region collapses the
    /// preview with it.
    fn push_tool_detail(&mut self, name: &str, detail: &str) {
        let language: String = match name {
            "edit_file" | "apply_patch" => "diff".to_owned(),
            "write_file" | "append_file" => {
                // The detail is the file content; the fence language
                // comes from the description's path, which the notice
                // already printed. Fall back to plain text when the
                // extension is unknown — highlighting is best-effort.
                // The notice `note_tool` just pushed may wrap over several
                // rows; the path is on its first row, so walk back over the
                // whole contiguous Tool run and take the earliest row rather
                // than the last (a wrapped continuation fragment need not
                // end with the path at all).
                let notice = self
                    .lines
                    .iter()
                    .rev()
                    .take_while(|line| line.kind == LineKind::Tool)
                    .last()
                    .map(|line| line.line.to_string());
                notice
                    .as_deref()
                    .and_then(|text| text.split_whitespace().last())
                    .and_then(|path| {
                        std::path::Path::new(path)
                            .extension()
                            .and_then(|ext| ext.to_str())
                            .map(str::to_owned)
                    })
                    .unwrap_or_else(|| "text".to_owned())
            }
            _ => "text".to_owned(),
        };
        let before = self.lines.len();
        self.push_markdown_block(blad::presentation::fenced(detail, &language));
        for line in &mut self.lines[before..] {
            line.kind = LineKind::Tool;
        }
    }

    /// Pushes one tool-result notice row (a tool result) and classifies it as
    /// the result region. A result is never collapsed or hidden: focus stays on
    /// the result. Everything is always logged either way.
    fn note_result(&mut self, color: Color, text: &str) {
        let before = self.lines.len();
        self.push_wrapped(color, text);
        // Classify exactly the rows this notice pushed as the result region;
        // earlier rows keep their classification.
        for line in &mut self.lines[before..] {
            line.kind = LineKind::ToolResult;
        }
    }

    /// Collapses all other blocks (reasoning and tool input) when a result
    /// arrives, so focus stays on the result only. The result rows (tool
    /// result and final answer) are never collapsed. Under Expanded the
    /// regions stay open (the user chose to see everything); under Collapsed
    /// and Hidden they are already collapsed/hidden. Display-only: everything
    /// is always logged either way.
    fn collapse_other_blocks_on_result(&mut self) {
        // A result arrival only reflows the transcript while the view is
        // following the live output. When the user has scrolled up to read
        // historical data (auto-follow unpinned), collapsing prior blocks would
        // shift the rows under the reader and make the transcript "move"; the
        // historical view must stay unchanged no matter what new data arrives.
        // So the collapse is gated on `following`: it applies only when the user
        // is watching the newest output, leaving a scrolled-up view stable.
        if !self.following {
            return;
        }
        // The user's per-class presentation choice (the tri-state `show`/`hide`/
        // `last` override) is the durable state and sticks until the user picks
        // another choice or the session terminates. A result arrival must NOT
        // force the override, because doing so would silently revert the
        // user's pick to `hide` every few minutes. Instead, under AutoCompact
        // with no override set, the arrival sets a transient per-class
        // collapse: every run of the class (including the latest) is presented
        // behind its placeholder. The override is left exactly as the user set
        // it, and the next user presentation change or new content of the
        // class clears the transient flag, so the choice sticks and live
        // streaming resumes open. Under the other modes the class presentation
        // already follows the mode/override.
        if self.visibility == VisibilityMode::AutoCompact {
            if self.reasoning_override.is_none() {
                self.reasoning_result_collapsed = true;
            }
            if self.tool_override.is_none() {
                self.tool_result_collapsed = true;
            }
        }
        self.clamp_scroll();
        self.follow();
    }

    pub(super) fn push_diagnostic(&mut self, text: &str) {
        self.push_markdown_block(blad::presentation::fenced(text, "log"));
    }

    /// Leaves the "working" state: clears the running flag and its spinner
    /// timer so the header stops animating once control has returned to the
    /// caller. Shared by every terminal event so the UI never looks stuck.
    fn quit_running(&mut self) {
        self.running = false;
        self.running_since = None;
    }

    /// The animated spinner frame for the header, or `None` while idle. The
    /// frame advances with wall-clock time (the loop redraws each tick), so a
    /// running turn shows motion an idle one does not — a quick way to tell the
    /// agent is generating versus having stopped.
    pub fn spinner(&self) -> Option<&'static str> {
        let since = self.running_since?;
        let frame = since.elapsed().as_millis() / SPINNER_FRAME_MS;
        let index = (frame % SPINNER_FRAMES.len() as u128) as usize;
        Some(SPINNER_FRAMES[index])
    }

    fn push_wrapped(&mut self, color: Color, text: &str) {
        // If we're exiting a reasoning context (last non-blank line is reasoning),
        // add a blank line to visually separate the reasoning from the following
        // non-reasoning content.
        let in_reasoning_context = self
            .lines
            .iter()
            .rev()
            .find(|l| !l.line.to_string().is_empty())
            .map(|l| l.kind == LineKind::Reasoning || l.kind == LineKind::Placeholder)
            .unwrap_or(false);
        if in_reasoning_context && !text.is_empty() {
            self.lines.push(ScreenLine::plain(
                "",
                Style::default(),
                LineKind::Normal,
                self.theme.panel_bg,
            ));
        }
        let style = Style::default().fg(color);
        for line in wrap(text, self.content_width()) {
            self.lines.push(ScreenLine::plain(
                line,
                style,
                LineKind::Normal,
                self.theme.panel_bg,
            ));
        }
        self.maybe_truncate();
        self.follow();
    }

    /// Scrolls the transcript up (toward older lines) by `amount` rows.
    /// Scrolls up. While the help overlay is open this scrolls the help;
    /// otherwise it scrolls the transcript.
    /// Scrolls up (toward older lines). Moving away from the bottom unpins
    /// auto-follow so the user can read without the view being yanked down.
    pub fn scroll_up(&mut self, amount: u16) {
        match self.overlay {
            Overlay::History => self.history_scroll_up(),
            Overlay::Replay => {
                self.unpin_follow();
                let bottom = self.replay_bottom();
                self.replay_scroll = self
                    .replay_scroll
                    .saturating_sub(usize::from(amount))
                    .min(bottom);
            }

            _ => {
                if self.show_help {
                    self.help_scroll = self.help_scroll.saturating_sub(self.help_visible_rows());
                } else {
                    self.scroll_transcript_up(amount);
                }
            }
        }
    }

    /// Scroll a read-only session without forwarding input to its editor.
    pub fn observer_scroll(&mut self, up: bool) {
        if up {
            self.scroll_transcript_up(3);
        } else {
            self.scroll_transcript_down(3);
        }
    }

    /// Route display controls to an observed session without permitting commands.
    pub fn observer_key(&mut self, key: KeyEvent) {
        match (key.code, key.modifiers) {
            (KeyCode::Up, _) => self.scroll_transcript_up(1),
            (KeyCode::Down, _) => self.scroll_transcript_down(1),
            (KeyCode::PageUp, _) => self.scroll_transcript_up(self.height.saturating_sub(3).max(1)),
            (KeyCode::PageDown, _) => {
                self.scroll_transcript_down(self.height.saturating_sub(3).max(1))
            }
            (KeyCode::Home, _) => self.scroll_transcript_up(u16::MAX),
            (KeyCode::End, _) => self.scroll_transcript_down(u16::MAX),
            (KeyCode::Char('v'), KeyModifiers::NONE) => self.cycle_content_state(true),
            (KeyCode::Char('o'), KeyModifiers::NONE) => self.cycle_content_state(false),
            _ => {}
        }
    }

    fn scroll_transcript_up(&mut self, amount: u16) {
        self.unpin_follow();
        self.scroll_back(amount);
    }

    /// Scrolls down (toward newer lines). While a history overlay is open this
    /// scrolls the list; while a replay is open it scrolls the transcript;
    /// while the help overlay is open it scrolls the help; otherwise reaching
    /// the bottom re-pins auto-follow.
    pub fn scroll_down(&mut self, amount: u16) {
        match self.overlay {
            Overlay::History => self.history_scroll_down(),
            Overlay::Replay => {
                self.unpin_follow();
                let bottom = self.replay_bottom();
                self.replay_scroll = self
                    .replay_scroll
                    .saturating_add(usize::from(amount))
                    .min(bottom);
            }
            _ => {
                if self.show_help {
                    self.help_scroll = self.help_scroll.saturating_add(self.help_visible_rows());
                } else {
                    self.scroll_transcript_down(amount);
                }
            }
        }
    }

    /// The number of help rows visible inside the transcript box, used as the
    /// per-page help scroll step (full height minus the header, stats, input,
    /// and the box's top edge).
    fn help_visible_rows(&self) -> u16 {
        self.height.saturating_sub(7).max(1)
    }

    fn scroll_back(&mut self, amount: u16) {
        self.scroll = self.scroll.saturating_sub(amount);
    }

    fn scroll_forward(&mut self, amount: u16) {
        self.scroll = self.scroll.saturating_add(amount);
    }

    /// The transcript's inner character width, subtracting the box's top edge
    /// (the single remaining border) so pre-wrapped lines never extend past the
    /// visible area.
    fn content_width(&self) -> usize {
        self.width.saturating_sub(1).max(1) as usize
    }

    /// The number of content rows visible inside the transcript box, used for
    /// scroll bounds and page-scroll steps. Equal to the full height minus the
    /// header, stats, input rows, and the box's top edge.
    fn visible_rows(&self) -> u16 {
        self.height.saturating_sub(7).max(1)
    }

    fn clamp_scroll(&mut self) {
        let max = self.bottom_offset();
        if self.scroll > max {
            self.scroll = max;
        }
    }

    fn history_prev(&mut self) {
        if self.history.is_empty() {
            return;
        }
        let index = match self.history_index {
            Some(i) => i.saturating_sub(1),
            None => self.history.len() - 1,
        };
        self.history_index = Some(index);
        if let Some(text) = self.history.get(index).cloned() {
            self.restore_editor(&text);
        }
    }

    /// Replaces the editor contents with a history entry, preserving the
    /// multiline shape.
    fn restore_editor(&mut self, text: &str) {
        self.editor
            .set_lines(text.split('\n').map(str::to_owned).collect(), (0, 0));
    }

    /// Opens the action overlay menu.
    pub fn open_menu(&mut self) {
        self.menu_selection = 0;
        self.overlay = Overlay::Menu;
    }

    /// Opens the model picker overlay, pre-selecting the current model.
    fn open_model_picker(&mut self) {
        self.model_selection = self
            .model
            .as_ref()
            .and_then(|model| self.models.iter().position(|id| id == model))
            .unwrap_or(0);
        self.overlay = Overlay::ModelPicker;
    }

    /// Display an embedding host's requested effort instead of the local setting.
    /// `None` means no effort was observed, not an explicit request for no reasoning.
    pub fn set_observed_effort(&mut self, effort: Option<ReasoningEffort>) {
        self.effort_mode = EffortMode::Observed(effort);
        if self.overlay == Overlay::EffortPicker {
            self.overlay = Overlay::None;
        }
    }

    pub(super) fn effort_label(&self) -> &'static str {
        match self.effort_mode {
            EffortMode::Selectable => self.effort.as_str(),
            EffortMode::Observed(effort) => effort.map_or("unknown", ReasoningEffort::as_str),
        }
    }

    /// Opens the effort picker overlay, pre-selecting the current effort.
    fn open_effort_picker(&mut self) {
        if matches!(self.effort_mode, EffortMode::Observed(_)) {
            return;
        }
        self.effort_selection = EFFORTS.iter().position(|e| *e == self.effort).unwrap_or(3);
        self.overlay = Overlay::EffortPicker;
    }

    /// Opens the session-history overlay, listing past transcripts.
    fn open_history(&mut self) {
        let dir = self
            .log_dir
            .clone()
            .unwrap_or_else(|| PathBuf::from(crate::session_log::DEFAULT_LOG_DIR));
        self.history_items = history::list_sessions(&dir);
        self.history_selection = 0;
        self.history_scroll = 0;
        if self.history_items.is_empty() {
            self.note(
                self.theme.warn,
                "no past sessions found in the log directory",
            );
        }
        self.overlay = Overlay::History;
    }

    /// Loads one past session's transcript for a read-only replay.
    fn start_replay(&mut self, entry: &SessionEntry) {
        match history::transcript_lines(&entry.path) {
            Ok(lines) => {
                self.replay_lines = lines;
                self.replay_title = entry.id.clone();
                self.replay_scroll = self.replay_bottom();
                self.unpin_follow();
                self.overlay = Overlay::Replay;
            }
            Err(error) => {
                self.note(
                    self.theme.err,
                    &format!("could not load transcript: {error}"),
                );
            }
        }
    }

    /// Starts a fresh slate: clears the transcript and returns to idle while
    /// keeping the selected model and effort. The runner restarts the model
    /// conversation for the new session (reported as [`KeyAction::NewSession`]).
    ///
    /// The user's per-class presentation choice (the thinking/tool-output
    /// tri-state override) sticks across a new session: it is durable state that
    /// changes only when the user picks another choice or the session is
    /// terminated, never because a new session started. So the override is
    /// preserved here, not reset.
    fn new_session(&mut self) {
        self.quit_running();
        self.pending_prompt = None;
        self.pending_text.clear();
        self.pending_reasoning.clear();
        // The presentation override is preserved across the new session; only
        // the transcript, stats and pending state are cleared.
        self.reset_stats();
        self.pending_osc_52 = None;
        self.last_copied_escape = None;
        self.clear_screen();
        self.following = true;
        self.status = "idle".to_owned();
        self.note(
            self.theme.accent,
            "new session — transcript cleared, model conversation restarted; type a prompt below",
        );
    }

    /// Runs the action chosen by the highlighted menu item. Selecting an item
    /// always leaves the menu, except pickers (model, effort, theme) which
    /// replace it. A new session returns to the prompt, the history overlay
    /// takes over, and quit ends the application.
    fn dispatch_menu(&mut self) -> KeyAction {
        match self.menu_selection {
            0 => {
                // Select model
                self.open_model_picker();
                KeyAction::Idle
            }
            1 => {
                // Thinking effort
                self.open_effort_picker();
                KeyAction::Idle
            }
            2 => {
                // New session
                self.new_session();
                self.overlay = Overlay::None;
                KeyAction::NewSession
            }
            3 => {
                // Session history
                self.open_history();
                KeyAction::Idle
            }
            4 => {
                // Theme
                self.open_theme_picker();
                KeyAction::Idle
            }
            MENU_THINKING_INDEX => {
                // Thinking: cycle the reasoning tri-state (last -> show -> hide
                // -> last). Each press advances the single entry's state; the
                // menu label states the current one.
                self.cycle_content_state(true);
                KeyAction::Idle
            }
            MENU_TOOL_INDEX => {
                // Tool output: cycle the tool-output tri-state in the same manner.
                self.cycle_content_state(false);
                KeyAction::Idle
            }
            MENU_CANCEL_INDEX => {
                // Cancel running turn
                self.quit_running();
                self.overlay = Overlay::None;
                KeyAction::Idle
            }
            MENU_QUIT_INDEX => {
                // Quit
                self.should_quit = true;
                KeyAction::Quit
            }
            MENU_ABOUT_INDEX => {
                // About
                self.overlay = Overlay::About;
                KeyAction::Idle
            }
            _ => {
                // Back
                self.overlay = Overlay::None;
                KeyAction::Idle
            }
        }
    }

    /// Handles keys while the action menu is open.
    fn handle_menu_key(&mut self, key: KeyEvent) -> KeyAction {
        match key.code {
            KeyCode::Esc | KeyCode::Char('r') => {
                self.overlay = Overlay::None;
                KeyAction::Idle
            }
            KeyCode::Char('q') => {
                self.should_quit = true;
                KeyAction::Quit
            }
            KeyCode::Char('c') => {
                if self.running {
                    self.status = "cancelling".to_owned();
                    KeyAction::Cancel
                } else {
                    KeyAction::Idle
                }
            }
            KeyCode::Char('n') => {
                self.new_session();
                self.overlay = Overlay::None;
                KeyAction::NewSession
            }
            KeyCode::Char('h') => {
                self.open_history();
                KeyAction::Idle
            }
            KeyCode::Char('t') => {
                self.open_theme_picker();
                KeyAction::Idle
            }
            KeyCode::Char('v') => {
                // Thinking: cycle the reasoning tri-state (last -> show -> hide
                // -> last); the menu label states the current one.
                self.cycle_content_state(true);
                KeyAction::Idle
            }
            KeyCode::Char('o') => {
                // Tool output: cycle the tool-output tri-state in the same manner.
                self.cycle_content_state(false);
                KeyAction::Idle
            }
            KeyCode::Char('a') => {
                self.overlay = Overlay::About;
                KeyAction::Idle
            }
            KeyCode::Down | KeyCode::Char('j') => {
                // Skip the cancel item if not running.
                loop {
                    self.menu_selection = self
                        .menu_selection
                        .saturating_add(1)
                        .min(MENU_ITEMS.len() - 1);
                    if self.menu_selection != MENU_CANCEL_INDEX || self.running {
                        break;
                    }
                }
                KeyAction::Idle
            }
            KeyCode::Up | KeyCode::Char('k') => {
                // Skip the cancel item if not running.
                loop {
                    self.menu_selection = self.menu_selection.saturating_sub(1);
                    if self.menu_selection != MENU_CANCEL_INDEX || self.running {
                        break;
                    }
                    // If we wrap around to the end, stop.
                    if self.menu_selection == MENU_CANCEL_INDEX {
                        break;
                    }
                }
                KeyAction::Idle
            }
            KeyCode::Enter => self.dispatch_menu(),
            _ => KeyAction::Idle,
        }
    }

    /// Handles keys while the model picker is open.
    fn handle_model_picker_key(&mut self, key: KeyEvent) -> KeyAction {
        match key.code {
            KeyCode::Esc => {
                self.overlay = Overlay::Menu;
                KeyAction::Idle
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.model_selection = self.model_selection.saturating_sub(1);
                KeyAction::Idle
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.model_selection = self
                    .model_selection
                    .saturating_add(1)
                    .min(self.models.len() - 1);
                KeyAction::Idle
            }
            KeyCode::Enter => {
                if let Some(model) = self.models.get(self.model_selection).cloned() {
                    self.model = Some(model.clone());
                    // Selecting an agent restores its retained preferred
                    // thinking effort automatically.
                    self.apply_retained_effort();
                    self.note(
                        self.theme.accent,
                        &format!("model changed to {model}; applies to the next idle task"),
                    );
                    self.persist_settings();
                }
                self.overlay = Overlay::Menu;
                KeyAction::Idle
            }
            _ => KeyAction::Idle,
        }
    }

    /// Handles keys while the effort picker is open.
    fn handle_effort_picker_key(&mut self, key: KeyEvent) -> KeyAction {
        match key.code {
            KeyCode::Esc => {
                self.overlay = Overlay::Menu;
                KeyAction::Idle
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.effort_selection = self.effort_selection.saturating_sub(1);
                KeyAction::Idle
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.effort_selection = self
                    .effort_selection
                    .saturating_add(1)
                    .min(EFFORTS.len() - 1);
                KeyAction::Idle
            }
            KeyCode::Enter => {
                let effort = EFFORTS[self.effort_selection];
                if effort != self.effort {
                    self.effort = effort;
                    self.note(
                        self.theme.accent,
                        &format!(
                            "thinking effort changed to {}; applies to the next idle task",
                            effort.as_str()
                        ),
                    );
                    // The effort is retained per agent (model id) per user.
                    self.persist_settings();
                }
                self.overlay = Overlay::Menu;
                KeyAction::Idle
            }
            _ => KeyAction::Idle,
        }
    }

    /// Handles keys while the session-history list is open.
    fn handle_history_key(&mut self, key: KeyEvent) -> KeyAction {
        match key.code {
            KeyCode::Esc => {
                self.overlay = Overlay::Menu;
                KeyAction::Idle
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.history_scroll_up();
                KeyAction::Idle
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.history_scroll_down();
                KeyAction::Idle
            }
            KeyCode::PageUp => {
                for _ in 0..self.visible_rows() {
                    self.history_scroll_up();
                }
                KeyAction::Idle
            }
            KeyCode::PageDown => {
                for _ in 0..self.visible_rows() {
                    self.history_scroll_down();
                }
                KeyAction::Idle
            }
            KeyCode::Enter => {
                if let Some(entry) = self.history_items.get(self.history_selection).cloned() {
                    self.start_replay(&entry);
                }
                KeyAction::Idle
            }
            _ => KeyAction::Idle,
        }
    }

    /// Handles keys while a past session's transcript is replayed. The editor is
    /// inert here: navigation scrolls the transcript, Esc returns to the list.
    fn handle_replay_key(&mut self, key: KeyEvent) -> KeyAction {
        match key.code {
            KeyCode::Home if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.replay_scroll = 0;
                KeyAction::Idle
            }
            KeyCode::End if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.replay_scroll = self.replay_bottom();
                KeyAction::Idle
            }
            KeyCode::Esc => {
                self.overlay = Overlay::History;
                KeyAction::Idle
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.replay_scroll = self.replay_scroll.saturating_sub(1);
                KeyAction::Idle
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.replay_scroll = self
                    .replay_scroll
                    .saturating_add(1)
                    .min(self.replay_bottom());
                KeyAction::Idle
            }
            KeyCode::PageUp => {
                self.replay_scroll = self
                    .replay_scroll
                    .saturating_sub(usize::from(self.visible_rows()));
                KeyAction::Idle
            }
            KeyCode::PageDown => {
                self.replay_scroll = self
                    .replay_scroll
                    .saturating_add(usize::from(self.visible_rows()))
                    .min(self.replay_bottom());
                KeyAction::Idle
            }
            _ => KeyAction::Idle,
        }
    }

    /// Scrolls the history list up by one row, keeping the selection and bounds
    /// in step. A short list needs no scrolling.
    fn history_scroll_up(&mut self) {
        if self.history_items.is_empty() {
            return;
        }
        self.history_scroll = self
            .history_scroll
            .saturating_sub(1)
            .min(self.history_max_scroll());
        self.history_selection = self.history_selection.saturating_sub(1);
    }

    /// Scrolls the history list down by one row, clamping to the last item.
    fn history_scroll_down(&mut self) {
        if self.history_items.is_empty() {
            return;
        }
        self.history_scroll = self
            .history_scroll
            .saturating_add(1)
            .min(self.history_max_scroll());
        self.history_selection = self
            .history_selection
            .saturating_add(1)
            .min(self.history_items.len().saturating_sub(1));
    }

    /// The largest scroll offset that still shows the last history row.
    fn history_max_scroll(&self) -> usize {
        // Count physical rows, not items: a long session id wraps onto
        // several rows at the content width.
        let width = self.content_width();
        let item_rows: usize = self
            .history_items
            .iter()
            .map(|item| wrap(&format!("    {}  {}", item.id, item.describe()), width).len())
            .sum();
        let header = wrap(" session history ", width).len()
            + 1
            + wrap("  up/down or j/k select · enter replay · esc back", width).len()
            + 1;
        (item_rows + header).saturating_sub(usize::from(self.visible_rows()))
    }

    /// Physical replay rows at the content width, excluding the scrollbar.
    pub(super) fn replay_row_count(&self) -> usize {
        // Count physical rows, not logical lines: each replay line wraps at
        // the content width, and the fixed header rows can wrap too.
        let width = self.content_width();
        let rows: usize = self
            .replay_lines
            .iter()
            .map(|line| wrap(line, width).len())
            .sum::<usize>();
        let fixed = wrap(&format!(" replay {} ", self.replay_title), width).len()
            + 1
            + wrap(REPLAY_HINT, width).len()
            + 1;
        rows + fixed
    }

    /// The largest scroll offset that still shows the last replay row.
    fn replay_bottom(&self) -> usize {
        self.replay_row_count()
            .saturating_sub(usize::from(self.visible_rows()))
    }

    /// Sets the directory the history overlay reads past transcripts from. The
    /// run loop resolves this from the overrides so the history overlay and the
    /// durable worker log the same directory.
    pub fn set_log_dir(&mut self, dir: PathBuf) {
        self.log_dir = Some(dir);
    }

    /// Sets the explicit settings file location (the `--settings` override),
    /// overriding the per-user default store. Persistence is silent: the
    /// location only decides where the retained settings live.
    pub fn set_settings_path(&mut self, path: PathBuf) {
        self.settings_path = Some(path);
    }

    /// Writes the current user-facing settings to the per-user persistent
    /// store, so they are retained across projects, working directories,
    /// attempts, prompts, sessions, and invocations of Skott. A write failure
    /// is reported in the transcript but never aborts the session: persistence
    /// is a convenience, never a blocker. Embedding hosts call this
    /// explicitly (the store is per user and shared); the standalone TUI's
    /// live loop persists every change automatically.
    pub fn persist_settings(&mut self) {
        let Some(path) = self.settings_path.clone() else {
            return;
        };
        // The per-agent effort preference is keyed by the selected model id;
        // with no model selected there is no agent to key it to, so the map
        // stays empty rather than recording an unnamed preference.
        let effort_by_model = self
            .model
            .as_ref()
            .map(|id| std::collections::BTreeMap::from([(id.clone(), self.effort)]))
            .unwrap_or_default();
        let settings = crate::settings::Settings {
            theme: Some(self.theme.name.clone()),
            show_reasoning: self.reasoning_override,
            show_tool_output: self.tool_override,
            model: self.model.clone(),
            effort_by_model,
        };
        match settings.save(&path) {
            Ok(()) => {}
            Err(error) => self.note(
                self.theme.err,
                &format!("settings could not be retained: {}", error.describe()),
            ),
        }
    }

    /// Restores the retained per-user settings into the app at startup, for
    /// every setting that no explicit invocation override set. The store is
    /// per user: settings survive across projects, working directories, and
    /// invocations. A missing or unreadable store leaves the defaults in
    /// place (never fatal); an invalid theme name falls through to the
    /// already-applied theme rather than blocking the run.
    pub fn restore_settings(&mut self, retained: &crate::settings::Settings) {
        if let Some(name) = &retained.theme
            && let Some(theme) = crate::tui::theme::Theme::by_name(name)
            && theme.name != self.theme.name
        {
            self.apply_theme(theme);
        }
        self.reasoning_override = retained.show_reasoning;
        self.tool_override = retained.show_tool_output;
        if self.model.is_none()
            && let Some(id) = &retained.model
            && self.models.iter().any(|available| available == id)
        {
            self.model = Some(id.clone());
            self.model_discovery_pending = false;
        }
        self.clamp_scroll();
        self.follow();
    }

    fn handle_help_key(&mut self, key: KeyEvent) -> bool {
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => true,
            // The help is taller than the transcript box on short terminals, so
            // PageUp/PageDown (and Ctrl+P/Ctrl+N) scroll through it.
            KeyCode::PageDown => {
                self.help_scroll += self.help_visible_rows();
                false
            }
            KeyCode::PageUp => {
                self.help_scroll = self.help_scroll.saturating_sub(self.help_visible_rows());
                false
            }
            KeyCode::Char('n') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.help_scroll += self.help_visible_rows();
                false
            }
            KeyCode::Char('p') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.help_scroll = self.help_scroll.saturating_sub(self.help_visible_rows());
                false
            }
            _ => false,
        }
    }

    /// Drains available loop events from `rx` without blocking. Returns true if
    /// any event was processed.
    pub fn pump(&mut self, rx: &mpsc::Receiver<Event>) -> Result<bool> {
        let mut processed = false;
        while let Ok(event) = rx.try_recv() {
            self.push_event(event);
            processed = true;
        }
        Ok(processed)
    }

    /// The number of transcript lines currently displayed.
    #[allow(dead_code)]
    pub fn line_count(&self) -> usize {
        self.lines.len()
    }

    /// Updates the terminal size and re-wraps the transcript at the new width.
    pub fn resize(&mut self, width: u16, height: u16) {
        let width = width.max(1);
        if width == self.width && height == self.height {
            return;
        }
        self.width = width;
        self.height = height;
        let target = self.content_width();
        let mut wrapped: Vec<ScreenLine> = Vec::new();
        let mut remapped_freeze = None;
        let mut index = 0;
        while index < self.lines.len() {
            if remapped_freeze.is_none()
                && self
                    .auto_compact_freeze_len
                    .is_some_and(|freeze| index >= freeze)
            {
                remapped_freeze = Some(wrapped.len());
            }
            if let Some(MarkdownRow::Start(source)) = self.lines[index].md.clone() {
                let mut next = index + 1;
                while next < self.lines.len()
                    && matches!(self.lines[next].md, Some(MarkdownRow::Continuation))
                {
                    next += 1;
                }
                if self.lines[index].kind == LineKind::Reasoning {
                    // Re-render the thinking block at the new width with its
                    // edge and tint, preserving its block marker for any later
                    // resize.
                    let width = target
                        .saturating_sub(Span::raw(REASONING_EDGE_FIRST).width())
                        .max(1);
                    wrapped.extend(self.reasoning_block_rows(&source, width));
                } else {
                    // Re-render a whole answer Markdown block at the new width,
                    // preserving its block marker on the first row for any
                    // later resize. A prompt block carries the prompt voice
                    // and its kind so the voice survives the resize too.
                    let is_prompt = self.lines[index].kind == LineKind::Prompt;
                    // Preserve the block's own kind: a tool-detail preview
                    // rides as `Tool` so the tool-output visibility setting
                    // keeps governing it after a resize, exactly as it did
                    // when first pushed. Demoting it to `Normal` here would
                    // silently un-hide it under Hidden/Collapsed.
                    let kind = self.lines[index].kind;
                    let mut renderer = MarkdownRenderer::new();
                    renderer.set_width(target);
                    renderer.set_syntax_theme(self.theme.syntax_theme.as_deref());
                    renderer
                        .set_panel_bg(crate::markdown::terminal_bg_for_panel(self.theme.panel_bg));
                    let rows = renderer.render(&source);
                    for (offset, row) in rows.into_iter().enumerate() {
                        let bg = if row.is_code {
                            self.theme
                                .markdown
                                .code_bg
                                .bg
                                .unwrap_or(self.theme.panel_bg)
                        } else {
                            self.theme.panel_bg
                        };
                        // A prompt block's rows carry the prompt voice on the
                        // line style, so the voice survives the resize.
                        let mut line = row.line;
                        if is_prompt && !row.is_code {
                            line.style = Style::default()
                                .fg(self.theme.prompt.fg.unwrap_or_default())
                                .bg(self.theme.panel_bg);
                        }
                        wrapped.push(ScreenLine {
                            line,
                            kind,
                            md: Some(if offset == 0 {
                                MarkdownRow::Start(source.clone())
                            } else {
                                MarkdownRow::Continuation
                            }),
                            bg,
                            reasoning_first: false,
                            sequence: None,
                        });
                    }
                }
                index = next;
            } else {
                // A plain row reflows at the new width; reasoning rows are
                // rebuilt so the edge and tint follow the current theme, and
                // everything else keeps its style with the panel background.
                if self.lines[index].kind == LineKind::Reasoning {
                    let text = self.lines[index].line.to_string();
                    let text = text
                        .strip_prefix(REASONING_EDGE_FIRST)
                        .or_else(|| text.strip_prefix(REASONING_EDGE_CONT))
                        .unwrap_or(&text);
                    wrapped.extend(self.reasoning_rows(text, target));
                } else {
                    let style = self.lines[index]
                        .line
                        .spans
                        .first()
                        .map(|span| span.style)
                        .unwrap_or_default();
                    let text = self.lines[index].line.to_string();
                    for (offset, line) in wrap(&text, target).into_iter().enumerate() {
                        let kind = match self.lines[index].kind {
                            LineKind::Placeholder if offset > 0 => {
                                LineKind::PlaceholderContinuation
                            }
                            kind => kind,
                        };
                        wrapped.push(ScreenLine::plain(line, style, kind, self.theme.panel_bg));
                    }
                }
                index += 1;
            }
        }
        if self.auto_compact_freeze_len.is_some() {
            self.auto_compact_freeze_len = Some(remapped_freeze.unwrap_or(wrapped.len()));
        }
        self.lines = wrapped;
        self.maybe_truncate();
        self.clamp_scroll();
        self.follow();
        self.replay_scroll = self.replay_scroll.min(self.replay_bottom());
    }
}

/// Recolours one transcript row for `theme` in place, preserving its text,
/// kind, and Markdown marker: prompt rows take the prompt voice, plain
/// reasoning rows (no Markdown source) are rebuilt with the theme's edge and
/// tint, and every other row (agent output, notices) keeps its foreground but
/// gains the panel background. Reasoning rows that retain a Markdown source
/// are re-rendered by [`App::apply_theme`] instead of restyled here.
fn restyle_row(line: &mut ScreenLine, theme: &Theme) {
    match line.kind {
        LineKind::Reasoning => {
            let text = line.line.to_string();
            let text = text
                .strip_prefix(REASONING_EDGE_FIRST)
                .or_else(|| text.strip_prefix(REASONING_EDGE_CONT))
                .unwrap_or(&text);
            let edge = if line.reasoning_first {
                REASONING_EDGE_FIRST
            } else {
                REASONING_EDGE_CONT
            };
            *line = ScreenLine::reasoning(edge, text.to_owned(), theme);
        }
        LineKind::Prompt => {
            // The prompt voice rides on the row's line style, so a theme
            // switch simply swaps it: ratatui paints the line style onto every
            // cell a span does not already colour, so plain prose takes the
            // new voice while Markdown constructs keep their own colors.
            line.line.style = Style::default()
                .fg(theme.prompt.fg.unwrap_or_default())
                .bg(theme.panel_bg);
            line.bg = theme.panel_bg;
        }
        _ => {
            // The row's own foreground (from its first span) is the base;
            // spans with their own foreground (Markdown, code, notes) keep
            // it, and only the row-level foreground is replaced.
            let base = line
                .line
                .spans
                .first()
                .map(|span| span.style)
                .unwrap_or_default();
            for span in &mut line.line.spans {
                if span.style.fg.is_none() {
                    span.style = span.style.patch(base);
                }
            }
            line.line.style = Style::default().bg(theme.panel_bg);
            line.bg = theme.panel_bg;
        }
    }
}

/// The prompt editor's block: a single top edge carrying the title (the left,
/// right, and bottom borders are dropped, like the transcript, so the editor
/// gains a line of height), with the theme's colours.
fn prompt_block(theme: &Theme) -> ratatui::widgets::Block<'static> {
    ratatui::widgets::Block::default()
        .style(
            ratatui::style::Style::default()
                .bg(theme.panel_bg)
                .fg(theme.prompt.fg.unwrap_or_default()),
        )
        .borders(ratatui::widgets::Borders::TOP)
        .border_style(ratatui::style::Style::default().fg(theme.panel_border))
        .title(Span::styled(
            prompt_block_title(),
            Style::default().fg(theme.dim),
        ))
}

/// The prompt box's top border title text. Shared by [`prompt_block`] and the
/// rendered top-edge overlay (see `render_input`), so the block title and the
/// overlay edge never drift apart. Theme colours are applied at the call site.
pub(crate) fn prompt_block_title() -> String {
    " prompt · Enter send · Esc menu · Ctrl+H help ".to_owned()
}

/// Preserves the user's line structure in a prompt: every non-empty line that
/// does not already end in a Markdown hard break (two or more trailing
/// spaces, or a trailing backslash) gains two trailing spaces, so a single
/// newline — which Markdown renders as a soft break (a space) — becomes a
/// genuine hard break and the rendered prompt keeps the lines the user wrote.
/// Lines that already carry a hard break (including the backslash form) and
/// blank lines are left untouched, so a double Enter, an authored hard break,
/// or a paragraph separation is preserved exactly. Fenced code blocks and
/// tables are unaffected: their interior lines keep the spaces (Blad trims
/// them in code output), and fence closers with trailing spaces still close
/// the block.
pub(crate) fn preserve_prompt_breaks(text: &str) -> String {
    text.lines()
        .map(|line| {
            if line.trim_end().is_empty() {
                return line.to_owned();
            }
            let trailing = line.len() - line.trim_end().len();
            if trailing >= 2 || line.trim_end().ends_with('\\') {
                line.to_owned()
            } else {
                format!("{line}  ")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Writes the OSC 52 clipboard escape to stdout. Called by the event loop after
/// [`App::emit_pending_osc_52`] reports pending content, so the write happens on
/// the loop's stdout handle rather than from the synchronous key handler.
///
/// Returns `Ok(())` when nothing was staged, so the loop can call it unconditionally.
pub fn emit_pending_osc_52(app: &mut App) -> Result<()> {
    app.emit_pending_osc_52()
}

/// Minimal base64 encoder for the OSC 52 clipboard escape. Keeps `skott`
/// free of an external clipboard/base64 dependency while remaining correct for
/// the small, UTF-8-encoded transcripts it copies.
fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[(n >> 18 & 0x3f) as usize] as char);
        out.push(TABLE[(n >> 12 & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[(n >> 6 & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

pub(super) fn wrap(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut lines = Vec::new();
    for paragraph in text.split('\n') {
        if paragraph.is_empty() {
            lines.push(String::new());
            continue;
        }
        // Continuation lines carry the paragraph's leading whitespace so an
        // indented block (code, lists) keeps its shape after wrapping.
        let indent_len = paragraph.len() - paragraph.trim_start().len();
        let indent = &paragraph[..indent_len];
        let budget = width.saturating_sub(Span::raw(indent).width()).max(1);
        let mut current = String::from(indent);
        for word in paragraph.split_whitespace() {
            let word_len = Span::raw(word).width();
            if word_len > budget {
                // The word is longer than a full line: push the accumulated
                // line, then hard-split the word at the per-line budget.
                if current != indent {
                    lines.push(std::mem::take(&mut current));
                }
                current = indent.to_owned();
                for chunk in split_cell_chunks(word, budget) {
                    if current != indent {
                        lines.push(std::mem::replace(&mut current, indent.to_owned()));
                    }
                    current.push_str(&chunk);
                }
            } else if current == indent {
                current = format!("{indent}{word}");
            } else if Span::raw(&current).width() + 1 + word_len > width {
                lines.push(std::mem::take(&mut current));
                current = format!("{indent}{word}");
            } else {
                current.push(' ');
                current.push_str(word);
            }
        }
        if current != indent {
            lines.push(current);
        }
    }
    lines
}

/// The dim placeholder lines shown where thinking has been collapsed. States
/// the exact durable session-log message-file sequence number the run was
/// written at, so it can be opened by number from the menu or read from file.
/// Reveal is a menu action, not a key press.
fn collapse_placeholder_text(sequence: Option<u64>) -> String {
    match sequence {
        Some(sequence) => {
            format!("▸ thinking hidden (session log #{sequence}) — reveal from the menu")
        }
        None => "▸ thinking hidden — reveal from the menu".to_owned(),
    }
}

/// The placeholder standing in for a collapsed tool-output run, in the same
/// manner as the thinking placeholder. States the exact durable session-log
/// message-file sequence number the run was written at, so it can be opened by
/// number from the menu or read from file. `is_latest` distinguishes the newest
/// tool run (still open under auto-compact, so its placeholder explains that
/// it is collapsed) from an older one already superseded. Display-only: the
/// logged tool rows remain in the transcript either way.
fn collapsed_tool_placeholder_text(is_latest: bool, sequence: Option<u64>) -> String {
    let number = sequence.map_or_else(String::new, |sequence| {
        format!(" (session log #{sequence})")
    });
    if is_latest {
        format!("▸ tool output hidden{number} — reveal from the menu")
    } else {
        format!("▸ older tool output collapsed{number}")
    }
}

/// Estimates seconds until the live context reaches `context_limit`, forecast
/// from the growth between the previous and current progress samples. Returns
/// `None` when the estimate is not meaningful: no prior sample, a non-positive
/// time gap, flat or declining context (as after a compaction reset), or growth
/// below the floor. Never fabricates a number.
fn estimate_eta(
    prev: Option<(f64, usize)>,
    elapsed: f64,
    context_tokens: usize,
    context_limit: usize,
) -> Option<f64> {
    let (prev_elapsed, prev_tokens) = prev?;
    let dt = elapsed - prev_elapsed;
    if dt <= 0.0 || context_tokens <= prev_tokens {
        return None;
    }
    let rate = (context_tokens - prev_tokens) as f64 / dt;
    if rate < ETA_MIN_RATE {
        return None;
    }
    Some(context_limit.saturating_sub(context_tokens) as f64 / rate)
}

/// The minimum observed context fill rate (tokens/sec) below which an extrapolated
/// ETA would be too noisy to trust and is suppressed instead.
const ETA_MIN_RATE: f64 = 1.0;

/// Formats an estimated time-to-limit as `45s`, `2m12s`, or `3h05m`.
fn format_eta(secs: f64) -> String {
    if !secs.is_finite() {
        return "∞".to_owned();
    }
    let secs = secs.round().clamp(0.0, f64::MAX) as u64;
    let hours = secs / 3600;
    let minutes = (secs % 3600) / 60;
    let seconds = secs % 60;
    if hours > 0 {
        format!("{hours}h{minutes:02}m")
    } else if minutes > 0 {
        format!("{minutes}m{seconds:02}s")
    } else {
        format!("{seconds}s")
    }
}

/// Formats a token count with short human-readable units, matching the
/// conventions of model-serving tools: `874`, `12.3k`, `1.42M`, `1.05G`.
/// Values below 1000 print as exact integers so small counts stay exact.
fn format_number(n: f64) -> String {
    if !n.is_finite() || n < 1000.0 {
        return format!("{:.0}", n.max(0.0));
    }
    for (divisor, suffix) in [(1_000_000_000.0, "G"), (1_000_000.0, "M"), (1_000.0, "k")] {
        if n >= divisor {
            let value = n / divisor;
            let text = if value < 100.0 {
                format!("{value:.2}")
            } else {
                format!("{value:.1}")
            };
            // Trim trailing zeros so "45.20k" reads "45.2k" and "9.00k" reads
            // "9k", matching the convention of model-serving tools.
            let text = text.trim_end_matches('0').trim_end_matches('.');
            return format!("{text}{suffix}");
        }
    }
    // Any finite value >= 1000 matches the 1000 divisor above; this tail is
    // defensive, so a future edit that narrows the divisor list degrades to
    // a plain integer instead of panicking in the TUI render loop.
    format!("{n:.0}")
}

/// Formats elapsed session time as `m:ss`, or `h:mm:ss` past an hour.
fn format_elapsed(secs: f64) -> String {
    let secs = secs.round().clamp(0.0, f64::MAX) as u64;
    let hours = secs / 3600;
    let minutes = (secs % 3600) / 60;
    let seconds = secs % 60;
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

/// Renders a filled/empty block bargraph for a fraction in `0.0..=1.0+`.
fn bargraph(fraction: f64, width: u16) -> String {
    if width == 0 {
        return String::new();
    }
    const BLOCKS: [char; 9] = ['░', '▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
    let total = (fraction.clamp(0.0, 1.0) * width as f64).clamp(0.0, width as f64);
    let full = total.floor() as usize;
    let remainder = total - full as f64;
    let mut s = String::with_capacity(width as usize);
    for i in 0..width as usize {
        if i < full {
            s.push('█');
        } else if i == full {
            let level = (remainder * 8.0).round() as usize;
            s.push(BLOCKS[level.clamp(0, 8)]);
        } else {
            s.push('░');
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::{
        App, Color, KeyAction, LineKind, MAX_LINES, MENU_ITEMS, MENU_QUIT_INDEX,
        MENU_THINKING_INDEX, MENU_TOOL_INDEX, MarkdownRow, Overlay, REASONING_EDGE_CONT,
        REASONING_EDGE_FIRST, ScreenLine, Style, VisibilityMode, format_number, wrap,
    };
    use crate::blocks::next_block_end;
    use crate::session::Event;
    use crate::tui::theme::Theme;
    use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyEventState, KeyModifiers};
    use ratatui::text::Span;
    use sav::ReasoningEffort;

    fn models() -> Vec<String> {
        vec!["local".to_owned(), "ollama".to_owned()]
    }

    fn app() -> App {
        // Test fixtures never touch the real per-user settings store, so the
        // store cannot leak host state into tests (deterministic fixtures).
        let mut app = App::new(
            &models(),
            Some("local"),
            ReasoningEffort::Medium,
            None,
            40,
            24,
            Theme::dark(),
        );
        app.settings_path = None;
        app
    }

    /// An app with the startup welcome note cleared, so markdown-rendering
    /// tests can index the transcript from the first rendered row.
    fn clean_app() -> App {
        let mut app = app();
        app.lines.clear();
        app
    }

    fn app_at(width: u16) -> App {
        // Test fixtures never touch the real per-user settings store.
        let mut app = App::new(
            &models(),
            Some("local"),
            ReasoningEffort::Medium,
            None,
            width,
            24,
            Theme::dark(),
        );
        app.settings_path = None;
        app
    }

    fn key(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
        KeyEvent {
            code,
            modifiers,
            kind: KeyEventKind::Press,
            state: KeyEventState::NONE,
        }
    }

    fn ch(code: KeyCode) -> KeyEvent {
        key(code, KeyModifiers::NONE)
    }

    fn ctrl(code: KeyCode) -> KeyEvent {
        key(code, KeyModifiers::CONTROL)
    }

    fn editor_text(app: &App) -> String {
        app.editor.lines().join("\n")
    }

    #[test]
    fn auto_compact_keeps_the_latest_reasoning_open_and_collapses_a_prior() {
        // Two reasoning runs separated by an answer: under the default
        // auto-compact the latest reasoning stays open, the prior is collapsed.
        let mut app = clean_app();
        app.push_event(Event::Reasoning("first reason".to_owned()));
        // The trailing blank line flushes the answer into the transcript, so
        // the two reasoning runs are distinct (separated by an answer row).
        app.push_event(Event::Text("first answer\n\n".to_owned()));
        app.push_event(Event::Reasoning("second reason".to_owned()));
        app.push_event(Event::Text("second answer\n\n".to_owned()));
        let presented = presented_text(&app);
        assert!(
            presented.iter().any(|row| row.contains("second reason")),
            "the latest reasoning stays open: {presented:?}"
        );
        assert!(
            !presented.iter().any(|row| row.contains("first reason")),
            "a prior reasoning is collapsed: {presented:?}"
        );
        assert!(
            presented.iter().any(|row| row.contains("thinking hidden")),
            "the prior reasoning collapses behind its placeholder: {presented:?}"
        );
        // Answers stay presented; everything is always logged either way.
        assert!(
            presented.iter().any(|row| row.contains("first answer"))
                && presented.iter().any(|row| row.contains("second answer")),
            "answers stay presented: {presented:?}"
        );
        assert!(
            app.lines.iter().any(|row| row.kind == LineKind::Reasoning
                && row.line.to_string().contains("first reason")),
            "visibility is display-only: the prior reasoning is still logged"
        );
    }

    #[test]
    fn auto_compact_collapses_a_prior_tool_run_and_keeps_the_latest_open() {
        // Tool output is treated in the same manner as reasoning: under the
        // default auto-compact the latest tool run stays open, a prior is
        // collapsed, and the logged truth is retained either way.
        let mut app = clean_app();
        app.push_event(Event::ToolCall {
            description: "first tool".to_owned(),
            name: "shell".to_owned(),
            detail: None,
        });
        app.push_event(Event::Text("an answer".to_owned()));
        app.push_event(Event::ToolCall {
            description: "second tool".to_owned(),
            name: "shell".to_owned(),
            detail: None,
        });
        let presented = presented_text(&app);
        assert!(
            presented.iter().any(|row| row.contains("second tool")),
            "the latest tool run stays open: {presented:?}"
        );
        assert!(
            !presented.iter().any(|row| row.contains("first tool")),
            "a prior tool run is collapsed: {presented:?}"
        );
        assert!(
            presented
                .iter()
                .any(|row| row.contains("older tool output collapsed")),
            "the prior tool run collapses behind its placeholder: {presented:?}"
        );
        assert!(
            app.lines.iter().any(
                |row| row.kind == LineKind::Tool && row.line.to_string().contains("first tool")
            ),
            "visibility is display-only: the prior tool run is still logged"
        );
    }

    #[test]
    fn tool_detail_preview_renders_as_a_tool_region_governed_by_tool_visibility() {
        // An edit's diff rides directly under its tool notice as Tool
        // rows, so the tool-output setting governs it exactly like the
        // notice: presented under Expanded, hidden (with no placeholder)
        // under Hidden, and still logged either way.
        let mut app = clean_app();
        app.push_event(Event::ToolCall {
            description: "edit_file src/lib.rs".to_owned(),
            name: "edit_file".to_owned(),
            detail: Some("-old line\n+new line\n".to_owned()),
        });
        assert!(
            app.lines
                .iter()
                .any(|row| row.kind == LineKind::Tool && row.line.to_string().contains("-old line"))
                && app
                    .lines
                    .iter()
                    .any(|row| row.kind == LineKind::Tool
                        && row.line.to_string().contains("+new line")),
            "the diff is logged as Tool rows: {:?}",
            app.lines
                .iter()
                .map(|row| (row.kind, row.line.to_string()))
                .collect::<Vec<_>>()
        );
        let mut expanded = clean_app();
        expanded.visibility = VisibilityMode::Expanded;
        expanded.push_event(Event::ToolCall {
            description: "edit_file src/lib.rs".to_owned(),
            name: "edit_file".to_owned(),
            detail: Some("-old line\n+new line\n".to_owned()),
        });
        assert!(
            presented_text(&expanded)
                .iter()
                .any(|row| row.contains("-old line")),
            "expanded presents the diff: {:?}",
            presented_text(&expanded)
        );

        let mut hidden = clean_app();
        hidden.visibility = VisibilityMode::Hidden;
        hidden.push_event(Event::ToolCall {
            description: "edit_file src/lib.rs".to_owned(),
            name: "edit_file".to_owned(),
            detail: Some("-old line\n+new line\n".to_owned()),
        });
        let presented = presented_text(&hidden);
        assert!(
            !presented.iter().any(|row| row.contains("old line")),
            "hidden presents no diff: {presented:?}"
        );
        assert!(
            hidden.lines.iter().any(|row| row.kind == LineKind::Tool
                && row.line.to_string().contains("-old line")),
            "hidden still logs the diff: {:?}",
            hidden.lines.iter().map(|row| row.line.to_string()).collect::<Vec<_>>()
        );
    }

    #[test]
    fn tool_detail_preview_keeps_removed_and_added_lines_separate() {
        // Regression: an edit preview whose last removed line had no
        // trailing newline rendered the first added line appended to
        // it (`-            },+            timestamps: ...`), conflating
        // the removed and added sections. The preview must present
        // every removed and added line on its own row.
        let mut app = clean_app();
        app.visibility = VisibilityMode::Expanded;
        app.push_event(Event::ToolCall {
            description: "edit_file maerg/src/task_commands/triage.rs".to_owned(),
            name: "edit_file".to_owned(),
            detail: Some(
                "-            timestamps: TaskTimestamps {\n-                completed_at: None,\n-            },\n+            timestamps: TaskTimestamps {\n+                completed_at: None,\n+                recovered: false,\n+            },\n"
                    .to_owned(),
            ),
        });
        let presented = presented_text(&app);
        assert!(
            presented
                .iter()
                .any(|row| row.trim_end() == "-            },"),
            "last removed line on its own row: {presented:?}"
        );
        assert!(
            presented
                .iter()
                .any(|row| row.trim_end() == "+            timestamps: TaskTimestamps {"),
            "first added line on its own row: {presented:?}"
        );
        assert!(
            !presented.iter().any(|row| row.contains("},+")),
            "removed and added lines must never share a row: {presented:?}"
        );
    }

    #[test]
    fn tool_detail_preview_keeps_its_tool_kind_across_resize() {
        // Regression: `resize` re-renders Markdown blocks; it must
        // preserve the block's own kind. A tool-detail preview demoted
        // to `Normal` would escape the tool-output visibility setting
        // after any resize.
        let mut app = clean_app();
        app.push_event(Event::ToolCall {
            description: "write_file src/main.rs".to_owned(),
            name: "write_file".to_owned(),
            detail: Some("fn main() {}\n".to_owned()),
        });
        app.resize(60, 24);
        assert!(
            app.lines
                .iter()
                .any(|row| row.kind == LineKind::Tool && row.line.to_string().contains("fn main()")),
            "the preview stays a Tool row after resize: {:?}",
            app.lines
                .iter()
                .map(|row| (row.kind, row.line.to_string()))
                .collect::<Vec<_>>()
        );
        app.visibility = VisibilityMode::Hidden;
        assert!(
            !presented_text(&app)
                .iter()
                .any(|row| row.contains("fn main()")),
            "hidden still hides the preview after a resize: {:?}",
            presented_text(&app)
        );
    }

    #[test]
    fn expanded_and_hidden_modes_apply_to_reasoning_and_tool_in_the_same_manner() {
        // Under Expanded every region of both classes stays open; under Hidden
        // neither is presented at all (no placeholder), yet everything is
        // logged either way.
        let build = |app: &mut App| {
            app.push_event(Event::Reasoning("a reason".to_owned()));
            app.push_event(Event::Text("an answer".to_owned()));
            app.push_event(Event::ToolCall {
                description: "a tool".to_owned(),
                name: "shell".to_owned(),
                detail: None,
            });
        };
        let mut expanded = clean_app();
        expanded.visibility = VisibilityMode::Expanded;
        build(&mut expanded);
        let presented = presented_text(&expanded);
        assert!(
            presented.iter().any(|row| row.contains("a reason"))
                && presented.iter().any(|row| row.contains("a tool")),
            "expanded presents both reasoning and tool: {presented:?}"
        );
        assert!(
            !presented
                .iter()
                .any(|row| row.contains("hidden") || row.contains("collapsed")),
            "expanded shows no placeholder: {presented:?}"
        );

        let mut hidden = clean_app();
        hidden.visibility = VisibilityMode::Hidden;
        build(&mut hidden);
        let presented = presented_text(&hidden);
        assert!(
            !presented
                .iter()
                .any(|row| row.contains("a reason") || row.contains("a tool")),
            "hidden presents neither reasoning nor tool: {presented:?}"
        );
        assert!(
            !presented
                .iter()
                .any(|row| row.contains("hidden") || row.contains("collapsed")),
            "hidden shows not even a placeholder: {presented:?}"
        );
        assert!(
            hidden
                .lines
                .iter()
                .any(|row| row.kind == LineKind::Reasoning)
                && hidden.lines.iter().any(|row| row.kind == LineKind::Tool),
            "hidden is display-only: reasoning and tool remain logged"
        );
    }

    #[test]
    fn single_click_on_a_region_toggles_its_expand_collapse() {
        // A single click on a reasoning region toggles its presentation: it
        // collapses behind its placeholder when open, and re-presents when
        // collapsed. Everything is always logged either way (display-only).
        let mut app = clean_app();
        app.push_event(Event::Reasoning("a reason".to_owned()));
        // The trailing blank line flushes the reasoning into the transcript
        // (everything is always logged either way), so the reasoning is the
        // transcript's first presented content row, at frame row
        // TRANSCRIPT_FIRST_CONTENT_ROW (the header, stats, and the box's
        // single top edge sit above it).
        app.push_event(Event::Text("an answer\n\n".to_owned()));
        let row = super::TRANSCRIPT_FIRST_CONTENT_ROW;
        // A single click on the reasoning region collapses it behind its
        // placeholder.
        app.handle_transcript_press(row, 0);
        let collapsed = presented_text(&app);
        assert!(
            !collapsed.iter().any(|row| row.contains("a reason")),
            "the click collapses the reasoning: {collapsed:?}"
        );
        assert!(
            collapsed.iter().any(|row| row.contains("thinking hidden")),
            "the reasoning collapses behind its placeholder: {collapsed:?}"
        );
        // Everything is always logged either way.
        assert!(
            app.lines
                .iter()
                .any(|row| row.kind == LineKind::Reasoning
                    && row.line.to_string().contains("a reason")),
            "visibility is display-only: the reasoning is still logged"
        );
        // A further click re-presents (toggles back to expanded).
        app.handle_transcript_press(row, 0);
        assert!(
            presented_text(&app)
                .iter()
                .any(|row| row.contains("a reason")),
            "a further click re-presents the reasoning: {:?}",
            presented_text(&app)
        );
    }

    #[test]
    fn click_on_a_region_outside_the_transcript_does_not_toggle() {
        // Clicks on the header, stats, the box edge, or ordinary output (no
        // reasoning/tool region under them) do not toggle: the result is never
        // collapsed and ordinary output is not a region.
        let mut app = clean_app();
        // A note pushes directly into the transcript as ordinary output, so the
        // transcript holds one Normal row (not pending streaming text).
        app.push_event(Event::Note("plain output".into()));
        let before = presented_text(&app);
        // The header row (frame row 0), the stats row (frame row 1), and the
        // box's single top edge (frame row 2) are not on a region.
        app.handle_transcript_press(0, 0);
        app.handle_transcript_press(2, 0);
        // The ordinary output row (frame row TRANSCRIPT_FIRST_CONTENT_ROW) is
        // not a reasoning or tool region, so a click there does not toggle.
        app.handle_transcript_press(super::TRANSCRIPT_FIRST_CONTENT_ROW, 0);
        assert_eq!(
            presented_text(&app),
            before,
            "clicks outside a region do not toggle"
        );
    }

    #[test]
    fn push_event_folds_every_event_type_into_lines() {
        let mut app = app();
        app.push_event(Event::TurnStart {
            model: "local".to_owned(),
        });
        app.push_event(Event::Reasoning("because".to_owned()));
        app.push_event(Event::Text("answer here".to_owned()));
        app.push_event(Event::ToolCall {
            description: "ls".to_owned(),
            name: "shell".to_owned(),
            detail: None,
        });
        app.push_event(Event::ToolResult {
            description: "ls".to_owned(),
            name: "shell".to_owned(),
            failed: false,
        });
        app.push_event(Event::Note("compacted".to_owned()));
        app.push_event(Event::Finished {
            message: "done".to_owned(),
        });
        assert!(app.lines.len() >= 7, "every event produced transcript rows");
    }

    #[test]
    fn section_lines_carry_their_cues_and_kept_foregrounds() {
        let mut app = app();
        // Echoed user prompt.
        app.editor.set_lines(vec!["hello world".to_owned()], (0, 0));
        app.submit();
        app.push_event(Event::Reasoning("a reason".to_owned()));
        app.push_event(Event::ToolCall {
            description: "ls".to_owned(),
            name: "shell".to_owned(),
            detail: None,
        });
        app.push_event(Event::ToolResult {
            description: "ls".to_owned(),
            name: "shell".to_owned(),
            failed: false,
        });
        app.push_event(Event::ToolResult {
            description: "cat".to_owned(),
            name: "shell".to_owned(),
            failed: true,
        });
        app.push_event(Event::Finished {
            message: "done".to_owned(),
        });

        let background_for = |needle: &str| -> Option<Color> {
            app.lines
                .iter()
                .find(|line| line.line.to_string().contains(needle))
                .map(|line| line.bg)
        };
        let foreground_for = |needle: &str| -> Option<Color> {
            app.lines
                .iter()
                .find(|line| line.line.to_string().contains(needle))
                .and_then(|line| line.line.spans.first().and_then(|span| span.style.fg))
        };

        let theme = &app.theme;

        // Ordinary output sits on the standard panel background with its
        // foreground colour left intact. The prompt echo is a "You:" cue line
        // in the prompt foreground; the prompt text itself is rendered as
        // markdown on the panel background.
        assert_eq!(foreground_for("You:"), theme.prompt.fg);
        assert_eq!(background_for("You:"), Some(theme.panel_bg));
        assert_eq!(background_for("hello world"), Some(theme.panel_bg));
        assert_eq!(background_for("→ tool: ls"), Some(theme.panel_bg));
        assert_eq!(foreground_for("→ tool: ls"), Some(theme.info));
        assert_eq!(background_for("✓ tool ls finished"), Some(theme.panel_bg));
        assert_eq!(foreground_for("✓ tool ls finished"), Some(theme.ok));
        assert_eq!(background_for("✗ tool cat failed"), Some(theme.panel_bg));
        assert_eq!(foreground_for("✗ tool cat failed"), Some(theme.err));
        assert_eq!(background_for("done"), Some(theme.panel_bg));
        // The final answer is rendered as Markdown (not a note), so it has no
        // explicit foreground color (it inherits the panel's default text color).
        assert_eq!(foreground_for("done"), None);

        // Thinking is set apart by its tint and its left edge; everything else
        // stays on the panel background.
        assert_eq!(background_for("a reason"), Some(theme.reasoning_bg));
        assert_ne!(theme.reasoning_bg, theme.panel_bg);
        let reasoning_row = app
            .lines
            .iter()
            .find(|line| line.line.to_string().contains("a reason"))
            .expect("reasoning row");
        assert!(
            reasoning_row
                .line
                .to_string()
                .starts_with(REASONING_EDGE_FIRST)
        );
    }

    /// The reasoning rows currently in the transcript, as (text, kind, bg).
    fn reasoning_rows_of(app: &App) -> Vec<(String, LineKind, Color)> {
        app.lines
            .iter()
            .filter(|line| line.kind == LineKind::Reasoning)
            .map(|line| (line.line.to_string(), line.kind, line.bg))
            .collect()
    }

    #[test]
    fn reasoning_renders_markdown_structure() {
        let mut app = clean_app();
        app.push_event(Event::Reasoning(
            "Plan the fix:\n- read the failing test\n- inspect the module\n\n```rust\nfn main() {}\n```\n\n| a | b |\n| - | - |\n| 1 | 2 |\n\nThen verify.\n".to_owned(),
        ));
        app.push_event(Event::Text("done".to_owned()));

        let rows = reasoning_rows_of(&app);
        assert!(!rows.is_empty(), "reasoning produced transcript rows");
        // Every reasoning row keeps its edge and its Markdown source marker.
        for (text, kind, _) in &rows {
            assert!(
                text.starts_with(REASONING_EDGE_FIRST) || text.starts_with(REASONING_EDGE_CONT),
                "reasoning row carries its edge: {text:?}"
            );
            assert_eq!(*kind, LineKind::Reasoning);
        }
        assert!(
            app.lines
                .iter()
                .filter(|line| line.kind == LineKind::Reasoning)
                .all(|line| line.md.is_some()),
            "reasoning rows retain their Markdown source"
        );
        // List items stay on separate rows instead of flattening into one
        // space-joined sentence.
        let bullet_rows: Vec<&String> = rows
            .iter()
            .filter(|(text, _, _)| text.contains("read the failing test"))
            .map(|(text, _, _)| text)
            .collect();
        assert_eq!(
            bullet_rows.len(),
            1,
            "exactly one row holds the first bullet"
        );
        assert!(
            !bullet_rows[0].contains("inspect the module"),
            "bullets are not flattened onto one row: {:?}",
            bullet_rows[0]
        );
        assert!(
            rows.iter()
                .any(|(text, _, _)| text.contains("inspect the module")),
            "the second bullet keeps its own row"
        );
        // The code block keeps its own patch: the strip's ambient fill is the
        // tint, but the rendered spans still carry a background distinct from
        // it, so code inside thinking still reads as code.
        let code_row = rows
            .iter()
            .find(|(text, _, _)| text.contains("fn main() {}"))
            .expect("code row present");
        assert_eq!(
            code_row.2, app.theme.reasoning_bg,
            "the strip's ambient fill is the tint"
        );
        let code_line = app
            .lines
            .iter()
            .find(|line| line.line.to_string().contains("fn main() {}"))
            .expect("code row in the transcript");
        assert!(
            code_line.line.spans.iter().any(|span| {
                span.style.bg.is_some() && span.style.bg != Some(app.theme.reasoning_bg)
            }),
            "code inside thinking keeps its patch: {:?}",
            code_line.line.spans
        );
        // The table and the trailing paragraph survive as reasoning rows.
        assert!(
            rows.iter()
                .any(|(text, _, _)| text.contains("Then verify."))
        );
    }

    #[test]
    fn reasoning_fence_with_blank_line_is_one_block() {
        let mut app = clean_app();
        app.push_event(Event::Reasoning(
            "```
a\n\nb\n```\n"
                .to_owned(),
        ));
        app.push_event(Event::Text("done".to_owned()));

        let rows = reasoning_rows_of(&app);
        // A blank line inside the fence is code, not a paragraph boundary, so
        // the whole fence is one block with a single block edge.
        let block_edges = rows
            .iter()
            .filter(|(text, _, _)| text.starts_with(REASONING_EDGE_FIRST))
            .count();
        assert_eq!(block_edges, 1, "one fence is one reasoning block: {rows:?}");
        assert!(rows.iter().any(|(text, _, _)| text.contains("a")));
        assert!(rows.iter().any(|(text, _, _)| text.contains("b")));
    }

    #[test]
    fn reasoning_collapse_reveal_preserves_markdown() {
        let mut app = clean_app();
        app.push_event(Event::Reasoning(
            "first thought\n- item one\n- item two\n".to_owned(),
        ));
        app.push_event(Event::Text("done".to_owned()));
        let before = reasoning_rows_of(&app);
        assert!(!before.is_empty());

        // Collapse is display-only: the presentation hides every reasoning
        // row behind its placeholder, while the logged truth retains it.
        app.set_collapse_reasoning(true);
        assert!(
            !app.presented_rows()
                .iter()
                .any(|line| line.kind == LineKind::Reasoning),
            "collapse hides every reasoning row in the presentation"
        );
        assert!(
            app.presented_rows()
                .iter()
                .any(|line| line.kind == LineKind::Placeholder),
            "collapse leaves its placeholder in the presentation"
        );
        assert!(
            app.lines
                .iter()
                .any(|line| line.kind == LineKind::Reasoning),
            "everything is always logged either way"
        );

        // Reveal re-presents the logged reasoning; the presentation returns.
        app.set_collapse_reasoning(false);
        let after = app
            .presented_rows()
            .iter()
            .filter(|line| line.kind == LineKind::Reasoning)
            .map(|line| (line.line.to_string(), line.kind, line.bg))
            .collect::<Vec<_>>();
        assert_eq!(before, after, "reveal restores the rendered reasoning");
    }

    #[test]
    fn reasoning_resize_rerenders_markdown() {
        let mut app = app_at(40);
        app.lines.clear();
        app.push_event(Event::Reasoning(
            "- a fairly long first bullet that wraps at the narrow width\n- second bullet\n"
                .to_owned(),
        ));
        app.push_event(Event::Text("done".to_owned()));
        let narrow = reasoning_rows_of(&app);
        assert!(!narrow.is_empty(), "reasoning renders at the narrow width");

        app.resize(80, 24);
        let wide = reasoning_rows_of(&app);
        assert!(!wide.is_empty(), "resize keeps the reasoning rows");
        for (text, _, _) in &wide {
            assert!(
                text.starts_with(REASONING_EDGE_FIRST) || text.starts_with(REASONING_EDGE_CONT),
                "resized reasoning row keeps its edge: {text:?}"
            );
        }
        let first_bullets: Vec<&String> = wide
            .iter()
            .filter(|(text, _, _)| text.contains("a fairly long first bullet"))
            .map(|(text, _, _)| text)
            .collect();
        assert_eq!(
            first_bullets.len(),
            1,
            "the first bullet is one row at the wide width"
        );
        assert!(
            wide.iter()
                .any(|(text, _, _)| text.contains("second bullet")),
            "the second bullet survives the resize"
        );
    }

    #[test]
    fn reasoning_theme_cycle_rerenders_with_structure() {
        let dir = tempfile::tempdir().expect("temp themes dir").keep();
        std::fs::write(dir.join("dark.toml"), TEST_THEME_TOML).expect("write dark theme");
        std::fs::write(
            dir.join("light.toml"),
            TEST_THEME_TOML
                .replace("#010203", "#ffffff")
                .replace("white", "black"),
        )
        .expect("write light theme");

        let mut app = app();
        app.set_theme_catalog(Some(dir));
        app.select_theme(0);
        app.push_event(Event::Reasoning("- item one\n- item two\n".to_owned()));
        app.push_event(Event::Text("done".to_owned()));
        let before: Vec<String> = app.lines.iter().map(|line| line.line.to_string()).collect();
        app.cycle_theme();
        let after: Vec<String> = app.lines.iter().map(|line| line.line.to_string()).collect();
        assert_eq!(before, after, "text is unchanged by a theme switch");
        // The prose rows carry the new tint and keep their edges; the bullet
        // rows stay separate.
        let rows = reasoning_rows_of(&app);
        assert!(
            rows.iter().any(|(text, _, _)| text.contains("item one"))
                && rows.iter().any(|(text, _, _)| text.contains("item two")),
            "both bullets survive the theme switch"
        );
        for (text, _, bg) in &rows {
            assert!(
                text.starts_with(REASONING_EDGE_FIRST) || text.starts_with(REASONING_EDGE_CONT),
                "restyled reasoning row keeps its edge: {text:?}"
            );
            assert_eq!(*bg, app.theme.reasoning_bg, "prose rows carry the new tint");
        }
    }

    #[test]
    fn cycling_theme_restyles_rows_without_changing_text() {
        let dir = tempfile::tempdir().expect("temp themes dir").keep();
        // Write two theme files with distinct panel backgrounds so we can
        // verify the theme actually changes.
        std::fs::write(dir.join("dark.toml"), TEST_THEME_TOML).expect("write dark theme");
        std::fs::write(
            dir.join("light.toml"),
            TEST_THEME_TOML
                .replace("#010203", "#ffffff")
                .replace("white", "black"),
        )
        .expect("write light theme");

        let mut app = app();
        app.set_theme_catalog(Some(dir));
        // Load the initial theme from the temp directory, not the embedded
        // theme, so cycle_theme starts from a file-based theme.
        app.select_theme(0);
        app.push_event(Event::Reasoning("a reason".to_owned()));
        app.push_event(Event::Text("answer here".to_owned()));
        app.push_event(Event::ToolCall {
            description: "ls".to_owned(),
            name: "shell".to_owned(),
            detail: None,
        });
        let before: Vec<String> = app.lines.iter().map(|line| line.line.to_string()).collect();
        let first_bg = app.theme.panel_bg;
        app.cycle_theme();
        assert_eq!(app.theme.name, "light");
        let second_bg = app.theme.panel_bg;
        assert_ne!(
            first_bg, second_bg,
            "themes must have different backgrounds"
        );
        let after: Vec<String> = app.lines.iter().map(|line| line.line.to_string()).collect();
        assert_eq!(before, after, "text is unchanged by a theme switch");
        // Ordinary rows now carry the light panel background; reasoning keeps
        // its edge and the light tint.
        assert!(
            app.lines
                .iter()
                .filter(|line| line.kind != LineKind::Reasoning)
                .all(|line| line.bg == app.theme.panel_bg)
        );
        assert!(
            app.lines
                .iter()
                .all(|line| { line.bg == app.theme.panel_bg || line.bg == app.theme.reasoning_bg })
        );
        // Cycle to terminal theme, then back to dark.
        app.cycle_theme();
        assert_eq!(app.theme.name, "terminal");
        app.cycle_theme();
        assert_eq!(app.theme.name, "dark");
        assert_eq!(app.theme.panel_bg, first_bg);
    }

    /// A minimal valid theme file: the loader's schema is strict, so the
    /// fixtures below copy its shape exactly (with a distinctive `panel.bg`)
    /// rather than relying on the embedded built-ins.
    const TEST_THEME_TOML: &str = r##"
[title]
fg = "cyan"

[colors]
dim = "gray"
ok = "lime"
warn = "yellow"
err = "red"
info = "blue"
accent = "cyan"
model = "lime"
model_active = "yellow"
spinner = "magenta"
stats = "lime"

[panel]
bg = "#010203"
border = "gray"

[reasoning]
fg = "gray"
bg = "#040506"

[reasoning_placeholder]
fg = "gray"

[prompt]
fg = "white"

[scrollbar]
fg = "gray"
bg = "#070809"

[menu.selected]
fg = "yellow"
bg = "#070809"

[menu.plain]
fg = "white"
bg = "#070809"

[markdown]
paragraph = { fg = "white" }
heading = [
    { fg = "red" },
    { fg = "yellow" },
    { fg = "lime" },
    { fg = "cyan" },
    { fg = "blue" },
    { fg = "magenta" },
]
code_inline = { fg = "white", bg = "#070809" }
code_bg = { bg = "#070809" }
code_label = { fg = "gray" }
code_gutter = { fg = "gray" }
quote = { fg = "gray" }
quote_gutter = { fg = "gray" }
link = { fg = "cyan" }
link_url = { fg = "gray" }
html = { fg = "gray" }
rule = { fg = "gray" }
list_bullet = { fg = "gray" }
task_open = { fg = "gray" }
task_closed = { fg = "lime" }
table_header = { fg = "cyan" }
table_sep = { fg = "gray" }
"##;

    /// The real path to the picker: the menu's "Theme" item calls
    /// `open_theme_picker`, which re-scans the catalog before it renders.
    fn open_picker(app: &mut App) {
        app.overlay = Overlay::Menu;
        app.open_theme_picker();
    }

    /// Navigates the open picker from its current highlight to `name` and
    /// confirms with Enter, as the real loop does.
    fn pick_theme(app: &mut App, name: &str) {
        let current = app.theme_selection;
        let target = app
            .available_themes
            .iter()
            .position(|n| n == name)
            .unwrap_or_else(|| panic!("`{name}` is in the picker"));
        for _ in 0..target.saturating_sub(current) {
            assert_eq!(app.on_key(ch(KeyCode::Down)), KeyAction::Idle);
        }
        for _ in 0..current.saturating_sub(target) {
            assert_eq!(app.on_key(ch(KeyCode::Up)), KeyAction::Idle);
        }
        assert_eq!(app.on_key(ch(KeyCode::Enter)), KeyAction::Idle);
        assert!(matches!(app.overlay, Overlay::None));
    }

    #[test]
    fn selecting_a_theme_from_the_menu_reloads_the_file() {
        let dir = tempfile::tempdir().expect("temp themes dir").keep();
        let mut app = app();
        app.set_theme_catalog(Some(dir.clone()));
        assert!(!app.available_themes.contains(&"custom".to_owned()));

        // A file dropped into the themes directory after startup appears in
        // the picker on the next open (the catalog is re-scanned), and can be
        // selected and applied without a restart.
        std::fs::write(dir.join("custom.toml"), TEST_THEME_TOML).expect("write theme file");
        open_picker(&mut app);
        pick_theme(&mut app, "custom");
        assert_eq!(app.theme.name, "custom");
        assert_eq!(app.theme.panel_bg, Color::Rgb(1, 2, 3));

        // Editing the same file, then re-selecting it from the picker, picks
        // up the new content: the theme is re-read from disk, not cached.
        let old_panel_bg = app.theme.panel_bg;
        std::fs::write(
            dir.join("custom.toml"),
            TEST_THEME_TOML.replace("#010203", "#010204"),
        )
        .expect("rewrite theme file");
        open_picker(&mut app);
        pick_theme(&mut app, "custom");
        assert_eq!(app.theme.name, "custom");
        assert_ne!(
            app.theme.panel_bg, old_panel_bg,
            "reselecting must apply the edited file"
        );
        assert_eq!(app.theme.panel_bg, Color::Rgb(1, 2, 4));
    }

    #[test]
    fn theme_picker_esc_backs_out_without_changing_the_theme() {
        let mut app = app();
        let current = app.theme.clone();
        open_picker(&mut app);
        assert_eq!(app.on_key(ch(KeyCode::Down)), KeyAction::Idle);
        assert_eq!(app.on_key(ch(KeyCode::Esc)), KeyAction::Idle);
        assert!(matches!(app.overlay, Overlay::Menu));
        assert_eq!(app.theme, current, "backing out must not change the theme");
    }

    #[test]
    fn status_transitions_follow_events() {
        let mut app = app();
        app.push_event(Event::TurnStart {
            model: "local".to_owned(),
        });
        assert_eq!(app.status, "thinking");
        assert!(app.running);
        app.push_event(Event::Finished {
            message: "done".to_owned(),
        });
        assert_eq!(app.status, "done");
        assert!(!app.running);
    }

    #[test]
    fn failed_event_sets_error_status() {
        let mut app = app();
        app.push_event(Event::Failed("boom".to_owned()));
        assert_eq!(app.status, "error");
        assert!(!app.running);
    }

    #[test]
    fn phase4_failed_tool_has_no_success_checkmark() {
        let mut app = app();
        app.push_event(Event::ToolResult {
            description: "shell command".into(),
            name: "shell".into(),
            failed: true,
        });
        let text = app
            .lines
            .iter()
            .map(|row| row.line.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("failed"), "{text}");
        assert!(!text.contains('✓'), "{text}");
    }

    #[test]
    fn phase4_typed_failure_is_printable_bounded_and_explains_effects() {
        let mut app = app();
        app.push_event(Event::ToolFailure {
            description: "opaque command".into(),
            name: "shell".into(),
            failure: sav::runtime::ToolFailure {
                category: sav::runtime::ToolFailureCategory::ProcessExit,
                effects: sav::runtime::EffectCertainty::MayHaveEffects,
                message: format!("useful cause \u{1b}]52;c;unsafe\u{7}{}", "x".repeat(40_000)),
                recovery: sav::runtime::RecoveryAction::InspectState,
                next_step: "inspect state before retrying".into(),
            },
        });
        let text = app
            .lines
            .iter()
            .map(|row| row.line.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        let unwrapped = text.split_whitespace().collect::<Vec<_>>().join(" ");
        for part in [
            "process_exit",
            "may_have_effects",
            "useful cause",
            "inspect state",
        ] {
            assert!(unwrapped.contains(part), "{text}");
        }
        assert!(!text.contains('\u{1b}'));
        assert!(!text.contains('\u{7}'));
        assert!(text.len() < 12_000);
    }

    #[test]
    fn phase4_prompt_resource_is_not_an_undifferentiated_limit() {
        let mut app = app();
        app.push_event(Event::PromptEnd {
            exhausted: true,
            cancelled: false,
            reason: sav::runtime::StopReason::Limit(sav::runtime::BudgetResource::ModelTokens),
        });
        let text = app
            .lines
            .iter()
            .map(|row| row.line.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            text.contains("model_tokens") && text.contains("review"),
            "{text}"
        );
        assert!(!app.running);
    }

    #[test]
    fn scroll_is_clamped_to_line_count() {
        let mut app = app();
        for i in 0..200 {
            app.push_event(Event::Text(format!("line {i}")));
        }
        app.scroll += 10_000;
        app.clamp_scroll();
        let max = (app.lines.len() as u16).saturating_sub(app.visible_rows());
        assert!(app.scroll <= max);
    }

    #[test]
    fn help_overlay_toggles_with_ctrl_h_and_esc() {
        let mut app = app();
        assert!(!app.show_help);
        // Ctrl+H opens help (consumed, not submitted) while idle, so a literal
        // `?` reaches the editor instead.
        assert_eq!(app.on_key(ctrl(KeyCode::Char('h'))), KeyAction::Idle);
        assert!(app.show_help);
        // While help is open, `Esc` closes it and is reported as idle (not a
        // submit); typing is ignored while help is open.
        assert_eq!(app.on_key(ch(KeyCode::Esc)), KeyAction::Idle);
        assert!(!app.show_help);
    }

    #[test]
    fn ctrl_c_quits_when_idle_but_cancels_when_running() {
        let mut idle = app();
        assert_eq!(idle.on_key(ctrl(KeyCode::Char('c'))), KeyAction::Quit);
        assert!(idle.should_quit);

        let mut running = app();
        running.running = true;
        running.status = "thinking".to_owned();
        assert_eq!(running.on_key(ctrl(KeyCode::Char('c'))), KeyAction::Cancel);
        assert_eq!(running.status, "cancelling");
        assert!(running.running);
    }

    #[test]
    fn empty_prompt_is_not_submitted_but_text_is() {
        let mut app = app();
        // Ctrl+Enter on an empty editor records nothing in the transcript.
        assert_eq!(app.on_key(ctrl(KeyCode::Enter)), KeyAction::Submit);
        assert!(app.take_pending_prompt().is_none());
        assert!(
            !app.lines
                .iter()
                .any(|line| line.line.to_string().contains("You:")),
            "user prompt lines should be plain text"
        );

        // Ctrl+Enter with text stages the prompt as a "You:" cue line plus a
        // Markdown-rendered prompt line, and a pending send.
        app.editor.insert_str("hello");
        assert_eq!(app.on_key(ctrl(KeyCode::Enter)), KeyAction::Submit);
        assert_eq!(app.take_pending_prompt().as_deref(), Some("hello"));
        assert!(app.lines.iter().any(|line| line.line.to_string() == "You:"));
        assert!(
            app.lines
                .iter()
                .any(|line| line.line.to_string().contains("hello"))
        );
    }

    #[test]
    fn enter_inserts_a_newline_and_ctrl_enter_sends_multiline() {
        let mut app = app();
        app.editor.insert_str("first");
        app.on_key(ch(KeyCode::Enter));
        app.editor.insert_str("second");
        assert_eq!(editor_text(&app), "first\nsecond");
        assert!(app.take_pending_prompt().is_none());

        assert_eq!(app.on_key(ctrl(KeyCode::Enter)), KeyAction::Submit);
        assert_eq!(app.take_pending_prompt().as_deref(), Some("first\nsecond"));
        assert!(
            app.lines
                .iter()
                .any(|line| line.line.to_string().contains("first"))
        );
        assert!(
            app.lines
                .iter()
                .any(|line| line.line.to_string().contains("second"))
        );
    }

    #[test]
    fn enter_submits_on_a_blank_line_and_shift_enter_adds_one() {
        let mut app = app();

        // First Enter on the empty first line inserts a newline (no submit).
        assert_eq!(app.on_key(ch(KeyCode::Enter)), KeyAction::Idle);
        assert_eq!(editor_text(&app), "\n");

        // Second Enter is on a blank line below the first: it submits, but the
        // prompt is empty so nothing is staged.
        assert_eq!(app.on_key(ch(KeyCode::Enter)), KeyAction::Submit);
        assert!(app.take_pending_prompt().is_none());

        // Type a prompt, then Shift+Enter inserts a blank line instead of
        // submitting.
        app.editor.insert_str("note");
        assert_eq!(editor_text(&app), "\nnote");
        assert_eq!(
            app.on_key(key(KeyCode::Enter, KeyModifiers::SHIFT)),
            KeyAction::Idle
        );
        assert!(app.take_pending_prompt().is_none());
        assert_eq!(editor_text(&app), "\nnote\n");

        // Type on the new line, then Enter on a line that already has text
        // inserts a newline rather than submitting.
        app.editor.insert_str("more");
        assert_eq!(editor_text(&app), "\nnote\nmore");
        assert_eq!(app.on_key(ch(KeyCode::Enter)), KeyAction::Idle);
        assert!(app.take_pending_prompt().is_none());
        assert_eq!(editor_text(&app), "\nnote\nmore\n");

        // Now on a blank line below the first; Enter submits the whole prompt.
        assert_eq!(app.on_key(ch(KeyCode::Enter)), KeyAction::Submit);
        assert_eq!(app.take_pending_prompt().as_deref(), Some("\nnote\nmore\n"));
    }

    #[test]
    fn tab_cycles_models_and_shift_tab_cycles_effort() {
        let mut app = app();
        assert_eq!(app.model.as_deref(), Some("local"));
        assert_eq!(app.effort, ReasoningEffort::Medium);

        // Tab wraps forward through the configured models.
        app.on_key(ch(KeyCode::Tab));
        assert_eq!(app.model.as_deref(), Some("ollama"));
        app.on_key(ch(KeyCode::Tab));
        assert_eq!(app.model.as_deref(), Some("local"));

        // Shift+Tab (reported as BackTab on most terminals) walks the effort
        // enum in order; only valid enum values are ever selectable.
        app.on_key(key(KeyCode::BackTab, KeyModifiers::NONE));
        assert_eq!(app.effort, ReasoningEffort::High);
        app.on_key(key(KeyCode::BackTab, KeyModifiers::SHIFT));
        assert_eq!(app.effort, ReasoningEffort::Xhigh);
        app.on_key(key(KeyCode::BackTab, KeyModifiers::SHIFT));
        assert_eq!(app.effort, ReasoningEffort::Max);
        app.on_key(key(KeyCode::BackTab, KeyModifiers::SHIFT));
        assert_eq!(app.effort, ReasoningEffort::None);
    }

    #[test]
    fn ctrl_p_navigates_prompt_history() {
        let mut app = app();
        for prompt in ["alpha", "beta\ngamma", "delta"] {
            app.editor.insert_str(prompt);
            app.on_key(ctrl(KeyCode::Enter));
            app.take_pending_prompt();
        }
        app.on_key(ctrl(KeyCode::Char('p')));
        assert_eq!(editor_text(&app), "delta");
        app.on_key(ctrl(KeyCode::Char('p')));
        assert_eq!(editor_text(&app), "beta\ngamma");
        app.on_key(ctrl(KeyCode::Char('p')));
        assert_eq!(editor_text(&app), "alpha");
    }

    #[test]
    fn ctrl_n_starts_a_new_session() {
        let mut app = app();
        app.note(app.theme.dim, "earlier output");
        app.push_event(Event::TurnStart {
            model: "test".into(),
        });
        app.push_event(Event::Reasoning("old pending reasoning".into()));
        app.push_event(Event::Text("old partial answer".into()));
        app.stats = Some(super::Stats {
            compactions: 7,
            ..super::Stats::default()
        });
        app.last_growth = Some((10.0, 1000));
        app.pending_prompt = Some("old queued task".into());
        assert!(!app.lines.is_empty());
        assert_eq!(app.on_key(ctrl(KeyCode::Char('n'))), KeyAction::NewSession);
        assert!(
            !app.lines
                .iter()
                .any(|l| l.line.to_string().contains("earlier output")),
            "old transcript is cleared"
        );
        assert_eq!(app.status, "idle");
        assert_eq!(app.overlay, Overlay::None);
        assert!(!app.running);
        assert!(app.spinner().is_none());
        assert!(app.stats.is_none());
        assert!(app.last_growth.is_none());
        assert!(app.pending_prompt.is_none());
        // A fresh session resets the presentation overrides (display-only);
        // visibility is never a permanent state, changeable at any time.
        assert!(app.reasoning_override.is_none());
        assert!(app.tool_override.is_none());
        app.flush_pending();
        let text = rendered_text(&app).join("\n");
        assert!(!text.contains("old partial answer"));
        assert!(!text.contains("old pending reasoning"));
    }

    #[test]
    fn streamed_text_fragments_accumulate_into_one_line() {
        // Regression: streamed word fragments used to become one line each.
        let mut app = app();
        let before = app.lines.len();
        app.push_event(Event::Text("one ".to_owned()));
        app.push_event(Event::Text("two ".to_owned()));
        app.push_event(Event::Text("three".to_owned()));
        // The fragments are still pending (no newline, no flush trigger yet),
        // and once flushed they form a single transcript line.
        app.flush_pending_text();
        assert_eq!(
            app.lines.len() - before,
            1,
            "the streamed sentence occupies exactly one line"
        );
        assert!(
            app.lines
                .iter()
                .any(|line| line.line.to_string().contains("one two three"))
        );
    }

    #[test]
    fn one_tasks_streamed_answer_renders_as_a_single_markdown_block() {
        // A single task's answer — prose, a code block, more prose — is
        // flushed as ONE Markdown render, so it reads as one block of
        // output, not disconnected paragraphs each padded with blank
        // rows. The whole answer occupies a single `MarkdownRow::Start`
        // block, and no blank row is inserted around the code block.
        let mut app = clean_app();
        app.push_event(Event::Text(
            "Para one.\n\n```rust\nlet x = 1;\n```\n\nPara two.\n\n".to_owned(),
        ));
        let starts = app
            .lines
            .iter()
            .filter(|line| matches!(line.md, Some(MarkdownRow::Start(_))))
            .count();
        assert_eq!(
            starts,
            1,
            "one answer is one Markdown block: {:?}",
            rendered_text(&app)
        );
        let rows = rendered_text(&app);
        assert!(
            rows.iter().any(|row| row.contains("Para one."))
                && rows.iter().any(|row| row.contains("let x = 1;"))
                && rows.iter().any(|row| row.contains("Para two.")),
            "all parts of the answer are present: {rows:?}"
        );
        let code_at = rows
            .iter()
            .position(|row| row.contains("let x = 1;"))
            .unwrap();
        assert!(
            !rows[..code_at].last().is_some_and(|row| row.is_empty()),
            "no blank row is inserted before the code block: {rows:?}"
        );
        assert!(
            !rows[code_at + 1..]
                .first()
                .is_some_and(|row| row.is_empty()),
            "no blank row is inserted after the code block: {rows:?}"
        );
    }

    #[test]
    fn text_newlines_flush_complete_paragraphs() {
        let mut app = app();
        let before = app.lines.len();
        // A blank line is a paragraph boundary; the first paragraph flushes
        // immediately, the second stays pending until the next flush trigger.
        app.push_event(Event::Text("para one\n\npara two".to_owned()));
        assert!(
            app.lines
                .iter()
                .any(|line| line.line.to_string().contains("para one"))
        );
        assert!(
            !app.lines
                .iter()
                .any(|line| line.line.to_string().contains("para two"))
        );
        app.push_event(Event::Finished {
            message: "done".to_owned(),
        });
        assert!(
            app.lines
                .iter()
                .any(|line| line.line.to_string().contains("para two"))
        );
        assert!(app.lines.len() > before);
    }

    #[test]
    /// Regression: streamed fragments that each end with a newline (as a model
    /// frequently emits) must concatenate into flowing text rather than one
    /// short row per token.
    fn streamed_newlines_concatenate_into_flowing_text() {
        let mut app = app();
        for frag in ["The ", "quick\n", "brown\n", "fox"] {
            app.push_event(Event::Text(frag.to_owned()));
        }
        // No blank line yet: nothing flushed, still pending.
        app.flush_pending_text();
        assert!(
            app.lines
                .iter()
                .any(|line| line.line.to_string() == "The quick brown fox"),
            "tokens should concatenate horizontally, not one per line:\n{:?}",
            app.lines
                .iter()
                .map(|l| l.line.to_string())
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn oversized_prompt_is_rejected() {
        let mut app = app();
        let long = "x".repeat(super::MAX_PROMPT_CHARS + 1);
        app.editor.insert_str(&long);
        assert_eq!(app.on_key(ctrl(KeyCode::Enter)), KeyAction::Submit);
        assert!(app.take_pending_prompt().is_none());
        assert!(
            app.lines
                .iter()
                .any(|line| line.line.to_string().contains("shorten it"))
        );
        // The editor keeps the text so the user can trim it.
        assert_eq!(editor_text(&app), long);
    }

    #[test]
    fn collapse_then_reveal_reasoning_restores_lines() {
        let mut app = app();
        app.push_event(Event::Reasoning("a reason".to_owned()));
        app.push_event(Event::Text("an answer".to_owned()));
        assert!(
            app.lines
                .iter()
                .any(|line| line.kind == LineKind::Reasoning)
        );

        // Collapse is display-only: the presentation hides the reasoning
        // behind its placeholder, while the logged truth retains it.
        app.set_collapse_reasoning(true);
        assert!(app.can_reveal_reasoning());
        assert!(
            !app.presented_rows()
                .iter()
                .any(|line| line.kind == LineKind::Reasoning),
            "collapse hides reasoning in the presentation"
        );
        assert!(
            app.presented_rows()
                .iter()
                .any(|line| line.kind == LineKind::Placeholder),
            "collapse leaves its placeholder in the presentation"
        );
        assert!(
            app.lines
                .iter()
                .any(|line| line.kind == LineKind::Reasoning),
            "everything is always logged either way"
        );

        // Reveal re-presents the logged reasoning.
        app.set_collapse_reasoning(false);
        assert!(
            app.presented_rows()
                .iter()
                .any(|line| line.kind == LineKind::Reasoning),
            "reveal restores the reasoning in the presentation"
        );
    }

    #[test]
    fn collapsing_reasoning_preserves_answers_tools_and_notices() {
        let mut app = app();
        app.push_event(Event::Note("before reasoning".into()));
        app.push_event(Event::Reasoning("first reason".into()));
        app.push_event(Event::Text("first answer".into()));
        app.push_event(Event::ToolCall {
            description: "inspect a file".into(),
            name: "read_file".into(),
            detail: None,
        });
        app.push_event(Event::Reasoning("second reason".into()));
        app.push_event(Event::Text("second answer".into()));
        app.push_event(Event::Finished {
            message: "done".into(),
        });
        // The default presentation mode is AutoCompact. A result arrival
        // (the final answer here) transiently collapses every reasoning and
        // tool-input run behind its placeholder so focus stays on the result,
        // without forcing the per-class override — the user's tri-state
        // choice is the durable state and sticks until the user picks another
        // choice or the session terminates. Everything is always logged
        // either way (display-only).
        let logged: Vec<_> = app.lines.iter().map(|row| row.line.to_string()).collect();
        let presented = presented_text(&app);
        // The result (answer and final message) stays presented.
        assert!(
            presented.iter().any(|row| row.contains("first answer"))
                && presented.iter().any(|row| row.contains("second answer"))
                && presented.iter().any(|row| row.contains("done")),
            "the result stays presented: {presented:?}"
        );
        // The user's override is untouched by the result arrival (no forced
        // revert to hide): it stays `last` (None) — the durable default.
        assert!(
            app.reasoning_override.is_none() && app.tool_override.is_none(),
            "a result arrival does not change the user's presentation choice"
        );
        // Under AutoCompact (no override) the result arrival collapses every
        // reasoning run — latest and prior alike — behind its placeholder.
        assert!(
            !presented.iter().any(|row| row.contains("second reason")),
            "the latest reasoning collapses on the result arrival: {presented:?}"
        );
        assert!(
            !presented.iter().any(|row| row.contains("first reason")),
            "the prior reasoning collapses on the result arrival: {presented:?}"
        );
        assert!(
            presented.iter().any(|row| row.contains("thinking hidden")),
            "the reasoning collapses behind its placeholder: {presented:?}"
        );
        assert!(
            app.reasoning_result_collapsed,
            "the collapse is the transient result-arrival state, not the override"
        );
        // The logged truth is retained either way (display-only).
        assert_eq!(
            app.lines
                .iter()
                .map(|row| row.line.to_string())
                .collect::<Vec<_>>(),
            logged,
            "the logged truth is unchanged by display-only presentation"
        );
        // The user picks `show` for thinking (the menu `v` hotkey): last ->
        // show. The override sticks and every reasoning run is presented as
        // logged.
        app.open_menu();
        app.on_key(ch(KeyCode::Char('v')));
        assert_eq!(app.reasoning_override, Some(true));
        assert_eq!(app.content_state_label(true), "show");
        app.on_key(ch(KeyCode::Esc));
        let shown = presented_text(&app);
        assert!(
            shown.iter().any(|row| row.contains("first reason"))
                && shown.iter().any(|row| row.contains("second reason")),
            "show presents every reasoning run: {shown:?}"
        );
        assert!(
            !shown.iter().any(|row| row.contains("thinking hidden")),
            "show presents no reasoning placeholder: {shown:?}"
        );
        // The user picks `hide` for thinking (the menu `v` hotkey): show ->
        // hide. The override sticks and every reasoning run collapses behind
        // its placeholder, including the latest.
        app.open_menu();
        app.on_key(ch(KeyCode::Char('v')));
        assert_eq!(app.reasoning_override, Some(false));
        assert_eq!(app.content_state_label(true), "hide");
        app.on_key(ch(KeyCode::Esc));
        let hidden = presented_text(&app);
        assert!(
            !hidden.iter().any(|row| row.contains("first reason"))
                && !hidden.iter().any(|row| row.contains("second reason")),
            "hide collapses every reasoning run: {hidden:?}"
        );
        assert!(
            hidden.iter().any(|row| row.contains("thinking hidden")),
            "hide presents the reasoning placeholder: {hidden:?}"
        );
        // The user picks `last` for thinking (the menu `v` hotkey): hide ->
        // last. The override is removed so the mode decides; the choice sticks
        // here too (it is the user's pick, not a forced revert).
        app.open_menu();
        app.on_key(ch(KeyCode::Char('v')));
        assert!(app.reasoning_override.is_none());
        assert_eq!(app.content_state_label(true), "last");
        app.on_key(ch(KeyCode::Esc));
        // The choice survived a new session: it is durable state, not reset by
        // a new session starting. Re-pick `show`, start a new session, and the
        // `show` choice persists.
        app.open_menu();
        app.on_key(ch(KeyCode::Char('v')));
        assert_eq!(app.reasoning_override, Some(true));
        app.on_key(ch(KeyCode::Esc));
        assert_eq!(app.on_key(ctrl(KeyCode::Char('n'))), KeyAction::NewSession);
        assert!(
            !app.lines.is_empty() || app.status == "idle",
            "the new session started"
        );
        assert_eq!(
            app.reasoning_override,
            Some(true),
            "the user's `show` choice persists across a new session"
        );
        assert_eq!(app.content_state_label(true), "show");
    }

    #[test]
    fn stats_line_is_empty_until_progress_then_reports_values() {
        let idle = app();
        assert!(idle.stats_line().is_empty());

        let mut app = app();
        app.push_event(Event::Progress {
            token_accounting: crate::session::TokenAccounting::Provider,
            input_tokens: 0,
            output_tokens: 0,
            context_tokens: 100,
            context_limit: 8192,
            context_utilization: 0.02,
            compaction_progress: 0.0,
            telemetry: Default::default(),
            compactions: 0,
            // The one consolidated figure: the same value on both fields,
            // as real events carry it.
            generation_tokens_per_sec: 95.0,
            average_tokens_per_sec: 95.0,
            total_tokens: 512,
            elapsed_secs: 225.5,
        });
        let line = app.stats_line();
        // One consolidated speed column: the single figure, no avg column.
        assert!(line.contains("95 t/s"));
        assert!(!line.contains("avg"));
        assert!(line.contains("8.19k"));
        assert!(line.contains("512 tok"));
        assert!(line.contains("3:46"));
        assert!(line.contains("compactions 0"));
        assert!(!line.contains("compaction "));
        app.stats.as_mut().unwrap().token_accounting = crate::session::TokenAccounting::Unavailable;
        let line = app.stats_line();
        assert!(line.contains("512 tok observed (partial)"));
        assert!(line.contains("? t/s"));
        app.stats.as_mut().unwrap().token_accounting = crate::session::TokenAccounting::Estimated;
        assert!(app.stats_line().contains("~512 tok"));
    }

    #[test]
    fn stats_line_shows_compaction_only_when_in_play() {
        // Past the warm-up threshold (progress > 0) the compaction field
        // appears with its bar, percent, and ETA.
        let mut active = app();
        active.push_event(Event::Progress {
            token_accounting: crate::session::TokenAccounting::Provider,
            input_tokens: 0,
            output_tokens: 0,
            context_tokens: 6300,
            context_limit: 8192,
            context_utilization: 0.77,
            compaction_progress: 0.08,
            telemetry: Default::default(),
            compactions: 0,
            generation_tokens_per_sec: 40.0,
            average_tokens_per_sec: 90.0,
            total_tokens: 4096,
            elapsed_secs: 45.0,
        });
        active.push_event(Event::Progress {
            token_accounting: crate::session::TokenAccounting::Provider,
            input_tokens: 0,
            output_tokens: 0,
            context_tokens: 7300,
            context_limit: 8192,
            context_utilization: 0.89,
            compaction_progress: 0.33,
            telemetry: Default::default(),
            compactions: 0,
            generation_tokens_per_sec: 40.0,
            average_tokens_per_sec: 90.0,
            total_tokens: 4700,
            elapsed_secs: 95.0,
        });
        assert!(active.stats_line().contains("compaction"));
        // A flat session that never crossed warm-up shows no compaction field.
        let mut idle = app();
        idle.push_event(Event::Progress {
            token_accounting: crate::session::TokenAccounting::Provider,
            input_tokens: 0,
            output_tokens: 0,
            context_tokens: 2000,
            context_limit: 8192,
            context_utilization: 0.24,
            compaction_progress: 0.0,
            telemetry: Default::default(),
            compactions: 0,
            generation_tokens_per_sec: 40.0,
            average_tokens_per_sec: 90.0,
            total_tokens: 512,
            elapsed_secs: 10.0,
        });
        assert!(!idle.stats_line().contains("compaction "));
        idle.stats.as_mut().unwrap().compactions = 7;
        assert!(idle.stats_line().contains("compactions 7"));
        assert!(!idle.stats_line().contains("compaction "));
    }

    #[test]
    fn stats_line_fields_hold_fixed_width_columns() {
        // The bar re-renders constantly; magnitudes must not shift columns.
        let push = |app: &mut App, ctx: usize, rate: f64, avg: f64, total: u64| {
            app.push_event(Event::Progress {
                token_accounting: crate::session::TokenAccounting::Provider,
                input_tokens: 0,
                output_tokens: 0,
                context_tokens: ctx,
                context_limit: 32768,
                context_utilization: 0.3,
                compaction_progress: 0.0,
                telemetry: Default::default(),
                compactions: 0,
                generation_tokens_per_sec: rate,
                average_tokens_per_sec: avg,
                total_tokens: total,
                elapsed_secs: 10.0,
            });
        };
        let mut app = app();
        push(&mut app, 3000, 12.0, 95.0, 512);
        let first = app.stats_line();
        push(&mut app, 9000, 350.0, 1500.0, 123456);
        let second = app.stats_line();
        // Each field keeps its position: the offset of the "ctx" column is
        // identical in both frames (the speed field is fixed-width),
        // and the row is a single line.
        let cut = |line: &str| line.find("ctx").expect("ctx field");
        assert_eq!(cut(&first), cut(&second));
        assert_eq!(first.lines().count(), 1);
        assert_eq!(second.lines().count(), 1);
        // Human-readable units appear for large counts (trailing zeros trimmed).
        assert!(second.contains("123.5k tok"));
        // The one consolidated speed column, fixed-width across magnitudes:
        // the displayed figure is the single rate field (350 here).
        assert!(second.contains("350 t/s"));
        assert!(!second.contains("avg"));
        assert!(second.contains("9k/32.77k"));
    }

    #[test]
    fn stats_line_reports_phase_one_liners_for_prefill_output_and_thinking() {
        // With provider phase measurements present, the line reports each
        // phase separately: prefill (time and evaluated-token rate),
        // output (the generation rate), and thinking (generation tokens
        // at that rate) — mirroring the prefill figure rather than one
        // blended speed.
        let mut app = app();
        let telemetry = sav::runtime::ProgressTelemetry {
            prompt_seconds: Some(2.0),
            prompt_eval_tokens: Some(300),
            generation_tokens: Some(200),
            ..Default::default()
        };
        app.push_event(Event::Progress {
            token_accounting: crate::session::TokenAccounting::Provider,
            input_tokens: 300,
            output_tokens: 200,
            context_tokens: 500,
            context_limit: 8192,
            context_utilization: 0.06,
            compaction_progress: 0.0,
            telemetry,
            compactions: 0,
            generation_tokens_per_sec: 95.0,
            average_tokens_per_sec: 95.0,
            total_tokens: 500,
            elapsed_secs: 12.0,
        });
        let line = app.stats_line();
        assert!(line.contains("prefill 2.0s · 150 t/s"), "{line}");
        assert!(line.contains("output 95 t/s"), "{line}");
        assert!(line.contains("thinking 200 tok · 95 t/s"), "{line}");
    }

    #[test]
    fn stats_line_omits_phase_one_liners_without_measurements() {
        // A phase with no measurement is omitted rather than shown as a
        // misleading zero: no telemetry at all means no phase figures.
        // A prefill time is still shown on its own, but without an
        // evaluated-token count (or with a zero time) it does not
        // fabricate a rate.
        let mut unmeasured = app();
        unmeasured.push_event(Event::Progress {
            token_accounting: crate::session::TokenAccounting::Provider,
            input_tokens: 0,
            output_tokens: 0,
            context_tokens: 100,
            context_limit: 8192,
            context_utilization: 0.02,
            compaction_progress: 0.0,
            telemetry: Default::default(),
            compactions: 0,
            generation_tokens_per_sec: 0.0,
            average_tokens_per_sec: 0.0,
            total_tokens: 0,
            elapsed_secs: 1.0,
        });
        let line = unmeasured.stats_line();
        assert!(!line.contains("prefill"), "{line}");
        assert!(!line.contains("output"), "{line}");
        assert!(!line.contains("thinking"), "{line}");

        let mut zero_time = app();
        let telemetry = sav::runtime::ProgressTelemetry {
            prompt_seconds: Some(0.0),
            prompt_eval_tokens: Some(300),
            ..Default::default()
        };
        zero_time.push_event(Event::Progress {
            token_accounting: crate::session::TokenAccounting::Provider,
            input_tokens: 0,
            output_tokens: 0,
            context_tokens: 100,
            context_limit: 8192,
            context_utilization: 0.02,
            compaction_progress: 0.0,
            telemetry,
            compactions: 0,
            generation_tokens_per_sec: 0.0,
            average_tokens_per_sec: 0.0,
            total_tokens: 0,
            elapsed_secs: 1.0,
        });
        // The time is shown, but no rate is fabricated from a zero time.
        assert!(
            zero_time.stats_line().contains("prefill 0.0s"),
            "{}",
            zero_time.stats_line()
        );
        assert!(
            !zero_time.stats_line().contains("prefill 0.0s ·"),
            "{}",
            zero_time.stats_line()
        );
    }

    #[test]
    fn eta_is_none_without_a_prior_sample() {
        let mut app = app();
        app.push_event(Event::Progress {
            token_accounting: crate::session::TokenAccounting::Provider,
            input_tokens: 0,
            output_tokens: 0,
            context_tokens: 4000,
            context_limit: 8192,
            context_utilization: 0.5,
            compaction_progress: 0.4,
            telemetry: Default::default(),
            compactions: 0,
            generation_tokens_per_sec: 50.0,
            average_tokens_per_sec: 50.0,
            total_tokens: 1024,
            elapsed_secs: 20.0,
        });
        assert_eq!(app.stats.unwrap().eta_secs, None);
    }

    #[test]
    fn eta_estimates_time_to_limit_when_climbing_past_warmup() {
        let mut app = app();
        // First sample: establishes the growth baseline.
        app.push_event(Event::Progress {
            token_accounting: crate::session::TokenAccounting::Provider,
            input_tokens: 0,
            output_tokens: 0,
            context_tokens: 3000,
            context_limit: 8192,
            context_utilization: 0.4,
            compaction_progress: 0.3,
            telemetry: Default::default(),
            compactions: 0,
            generation_tokens_per_sec: 50.0,
            average_tokens_per_sec: 50.0,
            total_tokens: 1024,
            elapsed_secs: 10.0,
        });
        // Second sample, 10s later: 1000 tokens added => 100 tok/s.
        app.push_event(Event::Progress {
            token_accounting: crate::session::TokenAccounting::Provider,
            input_tokens: 0,
            output_tokens: 0,
            context_tokens: 4000,
            context_limit: 8192,
            context_utilization: 0.5,
            compaction_progress: 0.45,
            telemetry: Default::default(),
            compactions: 0,
            generation_tokens_per_sec: 50.0,
            average_tokens_per_sec: 50.0,
            total_tokens: 2048,
            elapsed_secs: 20.0,
        });
        let eta = app.stats.unwrap().eta_secs;
        // 4192 tokens remain at 100 tok/s => ~42s.
        let secs = eta.expect("an ETA should be forecast while climbing");
        assert!((40.0..44.0).contains(&secs), "eta was {secs}");
    }

    #[test]
    fn eta_is_none_when_growth_is_flat() {
        let mut app = app();
        let push = |app: &mut App, ctx: usize, elapsed: f64| {
            app.push_event(Event::Progress {
                token_accounting: crate::session::TokenAccounting::Provider,
                input_tokens: 0,
                output_tokens: 0,
                context_tokens: ctx,
                context_limit: 8192,
                context_utilization: 0.5,
                compaction_progress: 0.4,
                telemetry: Default::default(),
                compactions: 0,
                generation_tokens_per_sec: 50.0,
                average_tokens_per_sec: 50.0,
                total_tokens: 1024,
                elapsed_secs: elapsed,
            });
        };
        push(&mut app, 4000, 10.0);
        push(&mut app, 4000, 20.0);
        assert_eq!(app.stats.unwrap().eta_secs, None);
    }

    #[test]
    fn eta_is_none_after_a_compaction_reset() {
        let mut app = app();
        let push = |app: &mut App, ctx: usize, elapsed: f64| {
            app.push_event(Event::Progress {
                token_accounting: crate::session::TokenAccounting::Provider,
                input_tokens: 0,
                output_tokens: 0,
                context_tokens: ctx,
                context_limit: 8192,
                context_utilization: 0.5,
                compaction_progress: 0.4,
                telemetry: Default::default(),
                compactions: 0,
                generation_tokens_per_sec: 50.0,
                average_tokens_per_sec: 50.0,
                total_tokens: 1024,
                elapsed_secs: elapsed,
            });
        };
        push(&mut app, 4000, 10.0);
        // A compaction rolled the context back down.
        push(&mut app, 2500, 20.0);
        assert_eq!(app.stats.unwrap().eta_secs, None);
    }

    #[test]
    fn eta_suffix_appears_in_stats_line_only_when_climbing() {
        let mut app = app_at(60);
        let push = |app: &mut App, ctx: usize, elapsed: f64| {
            app.push_event(Event::Progress {
                token_accounting: crate::session::TokenAccounting::Provider,
                input_tokens: 0,
                output_tokens: 0,
                context_tokens: ctx,
                context_limit: 8192,
                context_utilization: 0.5,
                compaction_progress: 0.4,
                telemetry: Default::default(),
                compactions: 0,
                generation_tokens_per_sec: 50.0,
                average_tokens_per_sec: 50.0,
                total_tokens: 1024,
                elapsed_secs: elapsed,
            });
        };
        push(&mut app, 6292, 10.0);
        assert!(!app.stats_line().contains("(in"));
        // 100s later: 1000 tokens added => 10 tok/s; 900 remain => 90s ETA.
        push(&mut app, 7292, 110.0);
        assert!(app.stats_line().contains("(in 1m30s"));
    }

    #[test]
    fn format_number_uses_short_units_and_trims_trailing_zeros() {
        assert_eq!(format_number(0.0), "0");
        assert_eq!(format_number(42.4), "42");
        assert_eq!(format_number(999.9), "1000");
        assert_eq!(format_number(1_000.0), "1k");
        assert_eq!(format_number(1_500.0), "1.5k");
        assert_eq!(format_number(123_456.0), "123.5k");
        assert_eq!(format_number(1_000_000.0), "1M");
        assert_eq!(format_number(452_000.0), "452k");
        assert_eq!(format_number(1_050_000.0), "1.05M");
        assert_eq!(format_number(1_500_000_000.0), "1.5G");
    }

    #[test]
    fn wrap_keeps_fitting_words_on_one_line() {
        // Regression: a previously broken append path replaced the accumulated
        // line with each new word, collapsing a sentence to its last word.
        assert_eq!(
            super::wrap("one two three", 20),
            vec!["one two three".to_owned()]
        );
    }

    #[test]
    fn wrap_wraps_when_a_line_overflows() {
        let rendered = super::wrap("alpha beta gamma", 10);
        assert_eq!(rendered, vec!["alpha beta".to_owned(), "gamma".to_owned()]);
    }

    #[test]
    fn wrap_keeps_the_source_indentation_on_continuation_lines() {
        // A two-space text block keeps its indentation on every physical line.
        assert_eq!(
            super::wrap("  hello world foo bar", 12),
            vec![
                "  hello".to_owned(),
                "  world foo".to_owned(),
                "  bar".to_owned()
            ]
        );
        // Multi-paragraph input keeps each paragraph's own indentation.
        assert_eq!(
            super::wrap("a b c\n  d e f g", 6),
            vec!["a b c".to_owned(), "  d e".to_owned(), "  f g".to_owned()]
        );
    }

    #[test]
    fn narrower_width_rewraps_the_transcript_into_more_lines() {
        // Same content at two widths: the narrower view must wrap into more
        // transcript rows. Using two independent apps avoids confounding the
        // init note and re-wrap with a resize measurement.
        let mut wide = app();
        let mut narrow = app();
        narrow.resize(20, 24);
        let text = "alpha beta gamma delta epsilon zeta eta theta iota kappa".to_owned();
        wide.push_event(Event::Text(text.clone()));
        wide.flush_pending_text();
        narrow.push_event(Event::Text(text));
        narrow.flush_pending_text();
        let wide_lines = wide.line_count();
        let narrow_lines = narrow.line_count();
        assert!(
            narrow_lines > wide_lines,
            "a narrower width should rewrap into more lines (wide={wide_lines}, narrow={narrow_lines})"
        );
    }

    #[test]
    fn streamed_reasoning_concatenates_into_flowing_lines() {
        // Regression: each reasoning delta used to wrap into its own row, so
        // thinking broke into one short line per fragment.
        let mut app = app();
        let before = app.lines.len();
        for frag in ["The ", "quick ", "brown ", "fox"] {
            app.push_event(Event::Reasoning(frag.to_owned()));
        }
        // Still pending: no blank line to flush a reasoning paragraph yet.
        assert_eq!(app.lines.len(), before);
        // A non-reasoning event flushes the accumulated reasoning, concatenated.
        app.push_event(Event::Finished {
            message: "done".to_owned(),
        });
        let reasoning: Vec<String> = app
            .lines
            .iter()
            .filter(|line| line.kind == LineKind::Reasoning)
            .map(|line| {
                line.line
                    .to_string()
                    .strip_prefix(REASONING_EDGE_FIRST)
                    .unwrap_or(line.line.to_string().as_str())
                    .to_owned()
            })
            .collect();
        assert!(
            reasoning.iter().any(|line| line == "The quick brown fox"),
            "reasoning should concatenate horizontally, not one row per delta:\n{:?}",
            app.lines
                .iter()
                .map(|l| l.line.to_string())
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn wrapped_reasoning_lines_use_continuation_edge() {
        // Soft-wrapped reasoning lines should use the continuation edge (│)
        // on all lines after the first, which uses the block edge (▌).
        let mut app = app();
        // A long reasoning line that will wrap at 80 columns.
        let long_text = "This is a very long reasoning line that should wrap across multiple rows in the terminal. It contains enough text to force several line breaks when wrapped.";
        app.push_event(Event::Reasoning(long_text.to_owned()));
        app.push_event(Event::Finished {
            message: "done".to_owned(),
        });
        let reasoning_lines: Vec<&ScreenLine> = app
            .lines
            .iter()
            .filter(|line| line.kind == LineKind::Reasoning)
            .collect();
        assert!(
            reasoning_lines.len() > 1,
            "reasoning should wrap into multiple lines"
        );
        // First line should have the block edge.
        let first = reasoning_lines[0].line.to_string();
        assert!(
            first.starts_with(REASONING_EDGE_FIRST),
            "first reasoning line should have block edge: {:?}",
            first
        );
        // Continuation lines should have the bar edge.
        for line in &reasoning_lines[1..] {
            let text = line.line.to_string();
            assert!(
                text.starts_with(REASONING_EDGE_CONT),
                "continuation reasoning line should have bar edge: {:?}",
                text
            );
        }
    }

    #[test]
    fn auto_follows_new_output_to_the_bottom() {
        // By default the transcript is pinned to the newest line: appending far
        // more rows than fit must keep the view at the bottom.
        let mut app = app();
        assert!(app.following);
        for i in 0..50 {
            app.push_event(Event::Note(format!("line {i}")));
        }
        assert_eq!(app.scroll, app.bottom_offset());
        assert!(app.following);
    }

    #[test]
    fn scrolling_unpins_and_stays_put() {
        let mut app = app();
        for i in 0..50 {
            app.push_event(Event::Note(format!("line {i}")));
        }
        assert_eq!(app.scroll, app.bottom_offset());
        // Scroll up to read older output: auto-follow must unpin.
        app.scroll_up(10);
        assert!(!app.following);
        let pinned = app.scroll;
        // New output arrives; the view must not jump back down.
        app.push_event(Event::Note("newest line".to_owned()));
        assert_eq!(app.scroll, pinned);
        assert!(!app.following);
    }

    #[test]
    fn a_scrolled_up_view_stays_stable_when_new_output_arrives() {
        // The transcript must not "move" while the user is scrolled up reading
        // historical data. A new result arrival (which under auto-compact would
        // collapse prior reasoning/tool blocks and reflow rows) must leave a
        // scrolled-up, non-following view unchanged: the same rows at the same
        // offset, regardless of incoming data.
        let mut app = app();
        app.push_event(Event::Note("start".to_owned()));
        app.push_event(Event::Reasoning("reason block A".to_owned()));
        app.push_event(Event::Text("answer A".to_owned()));
        for i in 0..30 {
            app.push_event(Event::Note(format!("hist {i}")));
        }
        // Scroll up to read older output: auto-follow unpins.
        app.scroll_up(6);
        assert!(!app.following);
        let pinned = app.scroll;
        let before = presented_text(&app);
        // New output arrives, including a reasoning block and a final result.
        app.push_event(Event::Reasoning("reason block B".to_owned()));
        app.push_event(Event::Text("answer B".to_owned()));
        app.push_event(Event::Finished {
            message: "done".to_owned(),
        });
        let after = presented_text(&app);
        // The scroll offset stays put.
        assert_eq!(app.scroll, pinned, "the view stays at the same offset");
        // The presented rows the user was reading are unchanged: the prior
        // reasoning is NOT collapsed out from under a scrolled-up reader, so
        // the rows at the pinned offset read identically before and after.
        assert_eq!(
            before[pinned as usize..(pinned as usize + 6).min(before.len())],
            after[pinned as usize..(pinned as usize + 6).min(after.len())],
            "the historical rows under the reader stay unchanged"
        );
        // Everything is still logged either way (display-only): the logged truth
        // grew with the new output.
        assert!(
            app.lines.len() > before.len(),
            "new output is logged regardless"
        );
    }

    #[test]
    fn ctrl_end_refollows_to_the_bottom() {
        let mut app = app();
        for i in 0..50 {
            app.push_event(Event::Note(format!("line {i}")));
        }
        app.scroll_up(15);
        assert!(!app.following);
        let above_bottom = app.scroll;
        assert!(above_bottom < app.bottom_offset());
        // Ctrl+End jumps to the newest output and resumes auto-follow.
        app.on_key(ctrl(KeyCode::End));
        assert_eq!(app.scroll, app.bottom_offset());
        assert!(app.following);
    }

    #[test]
    fn scrolling_up_from_bottom_under_auto_compact_moves_exact_lines_without_jumping() {
        let mut app = app();
        for turn in 0..10 {
            app.push_event(Event::Reasoning(format!(
                "turn {turn} reasoning A\nturn {turn} reasoning B\nturn {turn} reasoning C\nturn {turn} reasoning D\n"
            )));
            app.push_event(Event::ToolCall {
                name: "shell".to_owned(),
                description: format!("command {turn}"),
                detail: None,
            });
            app.push_event(Event::ToolResult {
                name: "shell".to_owned(),
                description: format!("output {turn}"),
                failed: false,
            });
            app.push_event(Event::Text(format!("answer {turn}\n\n")));
        }
        for i in 0..10 {
            app.push_event(Event::Note(format!("tail {i}")));
        }
        assert!(app.following);
        let before_rows = presented_text(&app);
        let bottom = app.scroll;
        assert_eq!(bottom, app.bottom_offset());
        assert!(bottom >= 6, "expected scrollable transcript: {bottom}");

        // Scrolling up by 3 lines must keep the exact presented rows and step
        // back by exactly 3 lines — never exploding prior collapsed runs.
        app.scroll_up(3);
        assert!(!app.following);
        let after_up_rows = presented_text(&app);
        assert_eq!(
            after_up_rows, before_rows,
            "unpinning by scrolling up must not expand prior collapsed runs"
        );
        assert_eq!(
            app.scroll,
            bottom - 3,
            "scrolling up from bottom must move by the exact delta"
        );

        // Ctrl+End re-pins and lands at the live bottom (never past the end).
        app.on_key(ctrl(KeyCode::End));
        assert!(app.following);
        assert_eq!(app.scroll, app.bottom_offset());
        assert!(usize::from(app.scroll) <= app.presented_rows().len());

        // Scroll up again, then scroll back down to the end, then up again:
        // neither Ctrl+End nor scroll_down may leave a stale offset or jump.
        app.scroll_up(3);
        assert_eq!(app.scroll, bottom - 3);
        app.scroll_down(3);
        assert!(app.following);
        assert_eq!(app.scroll, app.bottom_offset());
        app.scroll_up(2);
        assert!(!app.following);
        assert_eq!(app.scroll, bottom - 2);
        assert_eq!(presented_text(&app), before_rows);
    }

    #[test]
    fn ctrl_end_and_scroll_down_recompute_bottom_after_re_pinning_frozen_runs() {
        let mut app = app();
        app.push_event(Event::Reasoning(
            "first block line 1\nfirst block line 2\nfirst block line 3\nfirst block line 4\n"
                .to_owned(),
        ));
        for i in 0..30 {
            app.push_event(Event::Note(format!("row {i}")));
        }
        // Unpin while the first reasoning block is still the latest (open).
        app.scroll_up(4);
        assert!(!app.following);
        let frozen_len = app.presented_rows().len();

        // A newer reasoning block arrives while scrolled up; the first block
        // remains open so the scrolled-up view stays stable. The paragraph
        // boundary is the blank line: streaming semantics flush a completed
        // block only when it ends at a blank line, so the second run reaches
        // the transcript as a logged block with its terminating blank line.
        app.push_event(Event::Reasoning(
            "second block line 1\nsecond block line 2\n\n".to_owned(),
        ));
        assert!(app.presented_rows().len() > frozen_len);

        // Pressing Ctrl+End re-pins, collapses the first reasoning block, and
        // computes the bottom offset against the collapsed live presentation.
        app.on_key(ctrl(KeyCode::End));
        assert!(app.following);
        assert_eq!(app.scroll, app.bottom_offset());

        // Same when reaching the bottom via scroll_down from a frozen state.
        app.scroll_up(5);
        app.push_event(Event::Reasoning(
            "third block line 1\nthird block line 2\n".to_owned(),
        ));
        app.scroll_down(u16::MAX);
        assert!(app.following);
        assert_eq!(app.scroll, app.bottom_offset());
    }

    #[test]
    fn ctrl_home_unpins_live_output_without_moving_the_editor() {
        let mut app = app();
        app.editor.insert_str("keep this prompt");
        let cursor = app.editor.cursor();
        for i in 0..50 {
            app.push_event(Event::Note(format!("line {i}")));
        }
        app.on_key(ctrl(KeyCode::Home));
        assert_eq!(app.scroll, 0);
        assert!(!app.following);
        assert_eq!(app.editor.cursor(), cursor);
        app.push_event(Event::Note("later output".to_owned()));
        assert_eq!(app.scroll, 0);
        app.on_key(ctrl(KeyCode::End));
        assert_eq!(app.scroll, app.bottom_offset());
        assert!(app.following);
    }

    #[test]
    fn ctrl_s_cycles_the_theme() {
        let dir = tempfile::tempdir().expect("temp themes dir").keep();
        std::fs::write(dir.join("dark.toml"), TEST_THEME_TOML).expect("write dark theme");
        std::fs::write(
            dir.join("light.toml"),
            TEST_THEME_TOML
                .replace("#010203", "#ffffff")
                .replace("white", "black"),
        )
        .expect("write light theme");

        let mut app = app();
        app.set_theme_catalog(Some(dir));
        app.select_theme(0);
        assert_eq!(app.theme.name, "dark");
        app.on_key(ctrl(KeyCode::Char('s')));
        assert_eq!(app.theme.name, "light");
        app.on_key(ctrl(KeyCode::Char('s')));
        assert_eq!(app.theme.name, "terminal");
        app.on_key(ctrl(KeyCode::Char('s')));
        assert_eq!(app.theme.name, "dark");
    }

    #[test]
    fn copy_strips_frame_and_trailing_whitespace_from_transcript() {
        let mut app = clean_app();
        // `push_wrapped` appends one pre-wrapped row per line, so each argument
        // line becomes a distinct transcript row without depending on markdown
        // (where a single `\n` is a soft break, i.e. a space).
        app.push_wrapped(app.theme.dim, "alpha");
        app.push_wrapped(app.theme.dim, "beta");
        // A final row that ends with genuine trailing spaces, to prove copy
        // trims the padding that sits between the content and the box border.
        app.push_wrapped(app.theme.dim, "trailing spaces   ");
        app.copy_to_clipboard();
        let escape = app
            .take_pending_osc_52()
            .expect("a clipboard escape is staged");
        // The escape is OSC 52: `\x1b]52;c;<base64>\x07`.
        assert!(escape.starts_with("\u{1b}]52;c;"));
        assert!(escape.ends_with('\u{7}'));
        assert!(
            !escape.contains('\u{2502}'),
            "no box frame char: {escape:?}"
        );
        assert!(
            !escape.ends_with('\n'),
            "no trailing newline in escape: {escape:?}"
        );
        // The base64 payload starts at byte 7 (after the ESC byte and `]52;c;`)
        // and runs to the final byte before the ST bell.
        let payload = &escape.as_bytes()[7..escape.len() - 1];
        let decoded = base64_decode(std::str::from_utf8(payload).unwrap());
        assert_eq!(
            decoded, "alpha\nbeta\ntrailing spaces",
            "trailing whitespace is stripped and no trailing line break is kept"
        );
        // A second copy with nothing new staged must not resend a stale escape.
        app.copy_to_clipboard();
        assert!(app.take_pending_osc_52().is_none());
    }

    #[test]
    fn copy_with_empty_transcript_stages_nothing() {
        let mut app = clean_app();
        app.copy_to_clipboard();
        assert!(app.take_pending_osc_52().is_none());
    }

    fn rendered_text(app: &App) -> Vec<String> {
        app.lines.iter().map(|line| line.line.to_string()).collect()
    }

    /// The text the transcript *presents* for display (visibility-mode and
    /// override-filtered). Visibility is strictly display-only: `rendered_text`
    /// is the always-logged truth, this is what the user sees at any point.
    fn presented_text(app: &App) -> Vec<String> {
        app.presented_rows()
            .iter()
            .map(|line| line.line.to_string())
            .collect()
    }

    /// The rendered text with the thinking-edge prefixes stripped, so text
    /// assertions compare content rather than decoration.
    fn text_without_edges(rows: &[String]) -> String {
        rows.iter()
            .map(|row| {
                row.strip_prefix(REASONING_EDGE_FIRST)
                    .or_else(|| row.strip_prefix(REASONING_EDGE_CONT))
                    .unwrap_or(row)
            })
            .collect()
    }

    /// A reasoning row as the transcript builds it: edge plus tint.
    fn reasoning(text: &str) -> ScreenLine {
        ScreenLine::reasoning(REASONING_EDGE_FIRST, text, &Theme::dark())
    }

    #[test]
    fn markdown_fence_renders_a_marked_code_block() {
        let mut app = clean_app();
        let before = app.lines.len();
        app.push_event(Event::Text("```rust\nfn main() {}\n```".to_owned()));
        app.flush_pending_text();
        // Blad's code panel has shaded cap rows, not a language-label row.
        let lines = rendered_text(&app);
        assert_eq!(
            lines.len() - before,
            3,
            "a fenced panel has top cap, source and bottom cap: {lines:?}"
        );
        assert!(
            lines[1].contains("fn main() {}"),
            "the source is shown: {lines:?}"
        );
        assert!(lines[0].trim().is_empty() && lines[2].trim().is_empty());
        for row in &app.lines[before..] {
            assert!(
                row.line.spans.iter().any(|span| span.style.bg.is_some()),
                "every code-panel row retains its background"
            );
        }
    }

    #[test]
    fn markdown_fence_streamed_across_fragments_flushes_whole() {
        let mut app = clean_app();
        // The closing fence arrives later; an open fence must stay pending.
        app.push_event(Event::Text("```sh\necho hi".to_owned()));
        assert_eq!(
            app.lines.len(),
            0,
            "an unclosed fence renders nothing: {:?}",
            rendered_text(&app)
        );
        app.push_event(Event::Text("\n```".to_owned()));
        app.flush_pending_text();
        let lines = rendered_text(&app);
        assert!(
            lines.iter().any(|line| line.contains("echo hi")),
            "the block renders whole once the fence closes: {lines:?}"
        );
    }

    #[test]
    fn incomplete_markdown_fence_openers_wait_without_panicking() {
        for opener in ["```", "```rust", "~~~", "~~~text", "\n\n```rust"] {
            assert_eq!(next_block_end(opener), None);
            let mut app = clean_app();
            app.push_event(Event::Text(opener.to_owned()));
            assert!(app.lines.is_empty());
        }
    }

    #[test]
    fn markdown_fence_block_length_includes_leading_newlines() {
        for lead in ["\n", "\n\n", "\n\n\n"] {
            let block = format!("{lead}```rust\nfn main() {{}}\n```");
            assert_eq!(next_block_end(&block), Some(block.len()));
        }
    }

    #[test]
    fn long_words_preserve_order_and_indentation_when_wrapped() {
        assert_eq!(wrap("  abcdefghij", 6), vec!["  abcd", "  efgh", "  ij"]);
    }

    #[test]
    fn wrapping_preserves_graphemes_and_uses_terminal_cells() {
        let text = "a\u{301}你好👩\u{200d}💻b";
        let rows = wrap(text, 4);
        assert_eq!(rows.concat(), text);
        assert!(rows.iter().all(|row| Span::raw(row).width() <= 4));
        assert!(!rows.iter().any(|row| row.starts_with('\u{301}')));
    }

    #[test]
    fn resize_preserves_plain_notices_and_reasoning_after_markdown() {
        let mut app = clean_app();
        app.push_markdown_block("**answer** with a few words".to_owned());
        app.lines.push(ScreenLine::plain(
            "notice sentinel",
            Style::default(),
            LineKind::Normal,
            app.theme.panel_bg,
        ));
        app.lines.push(reasoning("reasoning sentinel"));
        for width in [30, 60, 22, 50] {
            app.resize(width, 24);
            let rows = rendered_text(&app).join("\n");
            assert!(rows.contains("answer"), "{rows:?}");
            assert!(rows.contains("notice sentinel"), "{rows:?}");
            assert!(
                app.lines.iter().any(|row| {
                    row.kind == LineKind::Reasoning
                        && row.line.to_string().contains("reasoning sentinel")
                }),
                "{rows:?}"
            );
        }
    }

    #[test]
    fn resize_keeps_narrow_transcript_rows_bounded() {
        let mut app = clean_app();
        for _ in 0..4000 {
            app.lines.push(ScreenLine::plain(
                "abcdefghijklmnopqrst",
                Style::default(),
                LineKind::Normal,
                app.theme.panel_bg,
            ));
        }
        app.resize(4, 24);
        assert!(app.lines.len() <= MAX_LINES);
        // The inner width is the full width minus the top-edge row's border
        // column, so at width 4 rows wrap to at most 3 cells.
        assert!(app.lines.iter().all(|row| row.line.width() <= 3));
    }

    #[test]
    fn revealed_reasoning_reflows_at_the_current_width() {
        let mut app = clean_app();
        app.lines.push(reasoning("abcdefghijklmnopqrst"));
        app.set_collapse_reasoning(true);
        app.resize(8, 24);
        app.set_collapse_reasoning(false);
        // Rows carry a two-cell edge plus at most five cells of text.
        assert!(app.lines.iter().all(|row| row.line.width() <= 7));
        assert_eq!(
            text_without_edges(&rendered_text(&app)),
            "abcdefghijklmnopqrst"
        );
    }

    #[test]
    fn evicted_placeholders_do_not_restore_the_wrong_reasoning() {
        let mut app = clean_app();
        app.lines.push(reasoning("discarded"));
        for _ in 0..MAX_LINES {
            app.lines.push(ScreenLine::plain(
                "filler",
                Style::default(),
                LineKind::Normal,
                app.theme.panel_bg,
            ));
        }
        app.lines.push(reasoning("kept"));
        app.set_collapse_reasoning(true);
        app.maybe_truncate();
        app.set_collapse_reasoning(false);
        let rows = rendered_text(&app);
        assert!(rows.iter().any(|row| row.contains("kept")));
        assert!(!rows.iter().any(|row| row.contains("discarded")));
        assert!(app.lines.len() <= MAX_LINES);
    }

    #[test]
    fn wrapped_placeholders_keep_distinct_reasoning_runs_in_order() {
        let mut app = clean_app();
        app.lines.push(reasoning("first"));
        app.lines.push(ScreenLine::plain(
            "between",
            Style::default(),
            LineKind::Normal,
            app.theme.panel_bg,
        ));
        app.lines.push(reasoning("second"));
        app.set_collapse_reasoning(true);
        app.resize(8, 24);
        app.resize(10, 24);
        app.set_collapse_reasoning(false);
        let text = text_without_edges(&rendered_text(&app));
        assert_eq!(text, "firstbetweensecond");
    }

    #[test]
    fn initial_collapsed_placeholders_fit_the_current_width() {
        let mut app = clean_app();
        app.resize(8, 24);
        app.lines.push(reasoning("first"));
        app.lines.push(ScreenLine::plain(
            "mid",
            Style::default(),
            LineKind::Normal,
            app.theme.panel_bg,
        ));
        app.lines.push(reasoning("second"));
        app.set_collapse_reasoning(true);
        // Collapse is display-only: the presented placeholder stands in for the
        // collapsed reasoning and fits the current narrow width; the logged
        // truth retains its reasoning rows regardless of the presentation.
        assert!(
            app.presented_rows().iter().all(|row| row.line.width() <= 7),
            "the collapsed placeholder fits the current width"
        );
        assert!(
            app.lines.iter().any(|row| row.kind == LineKind::Reasoning),
            "everything is always logged either way"
        );
        app.set_collapse_reasoning(false);
        assert_eq!(
            text_without_edges(&presented_text(&app)),
            "firstmidsecond",
            "reveal re-presents the whole logged transcript"
        );
    }

    #[test]
    fn replay_keys_advance_and_keep_large_row_offsets() {
        let mut app = clean_app();
        app.overlay = Overlay::Replay;
        app.replay_lines = vec!["row".to_owned(); 70_000];
        app.on_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert_eq!(app.replay_scroll, 1);
        app.on_key(KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE));
        assert_eq!(app.replay_scroll, 1 + usize::from(app.visible_rows()));
        assert!(app.replay_bottom() > usize::from(u16::MAX));
    }

    #[test]
    fn replay_boundary_keys_reach_large_wrapped_extents() {
        let mut app = clean_app();
        app.resize(20, 14);
        app.overlay = Overlay::Replay;
        app.replay_title = "a long session title that wraps".to_owned();
        app.replay_lines = vec!["this source line wraps across several rows".to_owned(); 35_000];
        app.on_key(ctrl(KeyCode::End));
        assert!(app.replay_scroll > usize::from(u16::MAX));
        assert_eq!(app.replay_scroll, app.replay_bottom());
        app.on_key(ctrl(KeyCode::Home));
        assert_eq!(app.replay_scroll, 0);
        app.on_key(KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE));
        assert_eq!(app.replay_scroll, 0);
        app.on_key(ctrl(KeyCode::End));
        app.on_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert_eq!(app.replay_scroll, app.replay_bottom());
        app.on_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert_eq!(app.overlay, Overlay::History);
    }

    #[test]
    fn replay_resize_clamps_the_offset_and_short_histories_stay_at_zero() {
        let mut app = clean_app();
        app.resize(20, 14);
        app.overlay = Overlay::Replay;
        app.replay_lines = vec!["long source content wraps in a narrow viewport".to_owned(); 40];
        app.on_key(ctrl(KeyCode::End));
        let narrow_bottom = app.replay_scroll;
        app.resize(100, 30);
        assert!(narrow_bottom > app.replay_bottom());
        assert_eq!(app.replay_scroll, app.replay_bottom());
        for lines in [Vec::new(), vec!["short".to_owned()]] {
            app.replay_lines = lines;
            app.on_key(ctrl(KeyCode::End));
            assert_eq!(app.replay_scroll, 0);
            app.on_key(ctrl(KeyCode::Home));
            assert_eq!(app.replay_scroll, 0);
        }
    }

    #[test]
    fn replay_arrow_page_and_mouse_scrolling_preserve_their_semantics() {
        let mut app = clean_app();
        app.overlay = Overlay::Replay;
        app.replay_lines = vec!["row".to_owned(); 100];
        let page = usize::from(app.visible_rows());
        app.on_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert_eq!(app.replay_scroll, 1);
        app.on_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
        assert_eq!(app.replay_scroll, 0);
        app.on_key(KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE));
        assert_eq!(app.replay_scroll, page);
        app.on_key(KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE));
        assert_eq!(app.replay_scroll, 0);
        app.scroll_down(3);
        assert_eq!(app.replay_scroll, 3);
        app.scroll_up(2);
        assert_eq!(app.replay_scroll, 1);
        app.on_key(ctrl(KeyCode::End));
        app.scroll_down(3);
        assert_eq!(app.replay_scroll, app.replay_bottom());
        app.on_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert_eq!(app.overlay, Overlay::History);
    }

    #[test]
    fn markdown_heading_and_bold_render_as_formatted_rows() {
        let mut app = clean_app();
        app.push_event(Event::Text("# Title\n\n**bold** text".to_owned()));
        app.flush_pending_text();
        let lines = rendered_text(&app);
        // Blad keeps the ATX marker on heading rows, styled as a heading.
        assert_eq!(lines[0], "# Title", "the heading row: {lines:?}");
        let bold_row = app
            .lines
            .iter()
            .find(|line| line.line.to_string().contains("bold"))
            .expect("the bold paragraph rendered");
        assert!(
            bold_row.line.spans.len() > 1,
            "bold text is a distinct styled span, not plain text: {:?}",
            bold_row.line.spans
        );
    }

    #[test]
    fn streamed_outcome_uses_blad_for_yaml_and_the_reason() {
        let mut app = app();
        app.push_event(Event::Text("{\"outcome\":\"blocked\",\n\n".into()));
        assert!(
            !app.lines
                .iter()
                .any(|row| row.line.to_string().contains("blocked")),
            "a JSON fragment must not be shown as prose"
        );
        app.push_event(Event::Text(
            r#""reason":"**Review needed**","path":"**literal**"}"#.into(),
        ));
        app.push_diagnostic("WARN **literal log text**");
        app.flush_pending();

        let lines = app
            .lines
            .iter()
            .map(|row| row.line.to_string())
            .collect::<Vec<_>>();
        let text = lines.join("\n");
        for part in [
            "outcome: blocked",
            "reason: |-",
            "Review needed",
            "**literal**",
            "WARN **literal log text**",
        ] {
            assert!(text.contains(part), "{text}");
        }
        assert!(
            !text.contains("**Review needed**") && !text.contains("\"outcome\""),
            "{text}"
        );
        let reason = &app
            .lines
            .iter()
            .find(|row| row.line.to_string().contains("Review needed"))
            .unwrap()
            .line;
        for word in ["Review", "needed"] {
            assert!(
                reason.spans.iter().any(|span| {
                    span.content.contains(word)
                        && span
                            .style
                            .add_modifier
                            .contains(ratatui::style::Modifier::BOLD)
                }),
                "reason must be styled as Markdown: {:?}",
                reason.spans
            );
        }
    }

    #[test]
    fn markdown_table_renders_header_separator_and_row() {
        let mut app = clean_app();
        app.push_event(Event::Text(
            "| a | b |\n| --- | --- |\n| 1 | 2 |\n".to_owned(),
        ));
        app.flush_pending_text();
        let lines = rendered_text(&app);
        // Borderless layout: no `─` separator row at all. The header is
        // distinguished by its inverted background and the data rows by the
        // zebra tint, so the body follows the header directly with no rule
        // between them.
        let separator_idx = lines.iter().position(|l| l.contains('─'));
        assert!(
            separator_idx.is_none(),
            "no separator row is drawn (the inverted header replaces it), got {separator_idx:?}"
        );
        // Header row first, then the data row, each with a column separator.
        let header_idx = lines
            .iter()
            .position(|l| l.contains("a") && l.contains("b"))
            .expect("a header row exists");
        let data_idx = lines
            .iter()
            .position(|l| l.contains("1") && l.contains("2"))
            .expect("a data row exists");
        assert!(data_idx > header_idx, "data row follows header");
        assert!(
            lines[header_idx].contains(" | "),
            "header row has a column separator between cells"
        );
        assert!(
            lines[data_idx].contains(" | "),
            "data row has a column separator between cells"
        );
    }

    /// Groups are decoded four characters at a time into bytes. A full group of
    /// four chars yields three bytes; a trailing group of three (`XXX=`) yields
    /// two, and of two (`XX==`) yields one. Sextets are zero-padded to four so
    /// the 24-bit layout is fixed and the real bytes occupy the top bits in
    /// order; the trailing padding sextets decode to zeros that the match discards.
    fn base64_decode(input: &str) -> String {
        const TABLE: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let vals: Vec<u32> = input
            .bytes()
            .filter(|&b| b != b'=' && b != b'\n' && b != b'\r')
            .map(|b| {
                TABLE
                    .find(b as char)
                    .map(|i| i as u32)
                    .expect("non-base64 character in escape")
            })
            .collect();
        let mut out: Vec<u8> = Vec::new();
        for group in vals.chunks(4) {
            // Zero-pad to four sextets so the 24-bit layout is fixed. The padding
            // sextets decode to zero bytes that the match discards, so a 2-byte tail
            // yields 1 output byte and a 3-byte tail yields 2.
            let mut sextets = [0u32; 4];
            for (slot, value) in sextets.iter_mut().zip(group.iter()) {
                *slot = *value;
            }
            let n: u32 = (sextets[0] << 18) | (sextets[1] << 12) | (sextets[2] << 6) | sextets[3];
            match group.len() {
                4 => {
                    out.push((n >> 16) as u8);
                    out.push((n >> 8) as u8);
                    out.push(n as u8);
                }
                3 => {
                    out.push((n >> 16) as u8);
                    out.push((n >> 8) as u8);
                }
                2 => out.push((n >> 16) as u8),
                _ => {}
            }
        }
        String::from_utf8(out).expect("base64 payload is utf-8")
    }

    #[test]
    fn ctrl_q_quits_even_when_a_turn_is_running() {
        // Ctrl-Q is the reliable exit: it quits whether or not a turn runs,
        // unlike Ctrl+C which needs a second press once idle.
        let mut running = app();
        running.running = true;
        running.status = "thinking".to_owned();
        assert_eq!(running.on_key(ctrl(KeyCode::Char('q'))), KeyAction::Quit);
        assert!(running.should_quit);
    }

    #[test]
    fn ctrl_q_quits_when_idle() {
        let mut app = app();
        assert_eq!(app.on_key(ctrl(KeyCode::Char('q'))), KeyAction::Quit);
        assert!(app.should_quit);
    }

    #[test]
    fn esc_when_idle_opens_the_action_menu() {
        let mut app = app();
        assert_eq!(app.on_key(ch(KeyCode::Esc)), KeyAction::Idle);
        assert_eq!(app.overlay, Overlay::Menu);
        assert_eq!(app.menu_selection, 0);
    }

    #[test]
    fn esc_when_help_is_open_closes_help_and_skips_the_menu() {
        // Help keeps priority: Esc closes it and returns to the prompt, rather
        // than dropping straight into the menu.
        let mut app = app();
        app.show_help = true;
        assert_eq!(app.on_key(ch(KeyCode::Esc)), KeyAction::Idle);
        assert!(!app.show_help);
        assert_eq!(app.overlay, Overlay::None);
    }

    #[test]
    fn menu_esc_and_r_return_to_the_prompt() {
        let mut app = app();
        app.open_menu();
        assert_eq!(app.on_key(ch(KeyCode::Esc)), KeyAction::Idle);
        assert_eq!(app.overlay, Overlay::None);
        app.open_menu();
        assert_eq!(app.on_key(ch(KeyCode::Char('r'))), KeyAction::Idle);
        assert_eq!(app.overlay, Overlay::None);
    }

    #[test]
    fn menu_navigation_clamps_at_both_ends() {
        let mut app = app();
        app.open_menu();
        // Navigate down until the selection clamps at the last item (the hidden
        // Cancel item is skipped when not running, so the count varies with the
        // menu layout).
        while app.menu_selection < MENU_ITEMS.len() - 1 {
            app.on_key(ch(KeyCode::Down));
        }
        assert_eq!(app.menu_selection, MENU_ITEMS.len() - 1);
        while app.menu_selection > 0 {
            app.on_key(ch(KeyCode::Up));
        }
        assert_eq!(app.menu_selection, 0);
    }

    #[test]
    fn menu_n_hotkey_starts_a_new_session_and_leaves_the_menu() {
        let mut app = app();
        app.note(app.theme.dim, "earlier output that should vanish");
        assert!(!app.lines.is_empty());
        app.open_menu();
        assert_eq!(app.on_key(ch(KeyCode::Char('n'))), KeyAction::NewSession);
        assert!(
            !app.lines
                .iter()
                .any(|l| l.line.to_string().contains("earlier output")),
            "old transcript is cleared"
        );
        assert_eq!(app.status, "idle");
        // Selecting an item leaves the menu: the user is back at the prompt.
        assert_eq!(app.overlay, Overlay::None);
    }

    #[test]
    fn menu_enter_on_new_session_leaves_the_menu() {
        let mut app = app();
        app.note(app.theme.dim, "earlier output that should vanish");
        app.open_menu();
        // Move to "New session" (index 2 in the new menu layout).
        for _ in 0..2 {
            app.on_key(ch(KeyCode::Down));
        }
        assert_eq!(app.menu_selection, 2);
        assert_eq!(app.on_key(ch(KeyCode::Enter)), KeyAction::NewSession);
        assert!(
            !app.lines
                .iter()
                .any(|l| l.line.to_string().contains("earlier output")),
            "old transcript is cleared"
        );
        assert_eq!(app.overlay, Overlay::None);
    }

    #[test]
    fn menu_enter_on_quit_selection_quits() {
        let mut app = app();
        app.open_menu();
        // Move to the Quit action by navigating down past the thinking and
        // tool-output tri-state entries and the hidden Cancel item (skipped when
        // not running), landing on the Quit index.
        while app.menu_selection != MENU_QUIT_INDEX {
            app.on_key(ch(KeyCode::Down));
        }
        assert_eq!(app.menu_selection, MENU_QUIT_INDEX);
        app.on_key(ch(KeyCode::Enter));
        assert!(app.should_quit);
    }

    #[test]
    fn menu_history_hotkey_opens_the_history_overlay() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("session-1.log"),
            "== session refac finished: 2 turns, 20 tokens, 1s, ok ==\n",
        )
        .unwrap();
        let mut app = app();
        app.set_log_dir(dir.path().to_path_buf());
        app.open_menu();
        app.on_key(ch(KeyCode::Char('h')));
        assert_eq!(app.overlay, Overlay::History);
        assert_eq!(app.history_items.len(), 1);
    }

    #[test]
    fn menu_thinking_entry_cycles_the_tri_state() {
        // Thinking is a single tri-state entry: selecting it and pressing Enter
        // cycles `last` -> `show` -> `hide` -> `last`. The override is the state.
        let mut app = app();
        app.open_menu();
        // Default: no override, so the reasoning class reads `last`.
        assert!(app.reasoning_override.is_none());
        assert_eq!(app.content_state_label(true), "last");
        // Navigate to the Thinking entry and press Enter to cycle.
        while app.menu_selection != MENU_THINKING_INDEX {
            app.on_key(ch(KeyCode::Down));
        }
        app.on_key(ch(KeyCode::Enter));
        assert_eq!(app.reasoning_override, Some(true));
        assert_eq!(app.content_state_label(true), "show");
        // A further Enter cycles to `hide`.
        app.on_key(ch(KeyCode::Enter));
        assert_eq!(app.reasoning_override, Some(false));
        assert_eq!(app.content_state_label(true), "hide");
        // A further Enter cycles back to `last` (override removed).
        app.on_key(ch(KeyCode::Enter));
        assert!(app.reasoning_override.is_none());
        assert_eq!(app.content_state_label(true), "last");
    }

    #[test]
    fn menu_tool_output_entry_cycles_the_tri_state_independently() {
        // Tool output is a single tri-state entry cycling in the same manner,
        // independent of the thinking class.
        let mut app = app();
        app.open_menu();
        assert!(app.tool_override.is_none());
        assert_eq!(app.content_state_label(false), "last");
        while app.menu_selection != MENU_TOOL_INDEX {
            app.on_key(ch(KeyCode::Down));
        }
        app.on_key(ch(KeyCode::Enter));
        assert_eq!(app.tool_override, Some(true));
        assert_eq!(app.content_state_label(false), "show");
        app.on_key(ch(KeyCode::Enter));
        assert_eq!(app.tool_override, Some(false));
        assert_eq!(app.content_state_label(false), "hide");
        app.on_key(ch(KeyCode::Enter));
        assert!(app.tool_override.is_none());
        assert_eq!(app.content_state_label(false), "last");
        // Cycling tool output leaves the thinking class untouched.
        assert!(app.reasoning_override.is_none());
    }

    #[test]
    fn menu_hotkeys_v_and_o_cycle_the_tri_state() {
        // The `v` hotkey cycles the thinking tri-state and `o` cycles the
        // tool-output tri-state, each from the menu.
        let mut app = app();
        app.open_menu();
        app.on_key(ch(KeyCode::Char('v')));
        assert_eq!(app.reasoning_override, Some(true));
        assert_eq!(app.content_state_label(true), "show");
        app.on_key(ch(KeyCode::Char('v')));
        assert_eq!(app.reasoning_override, Some(false));
        app.on_key(ch(KeyCode::Char('v')));
        assert!(app.reasoning_override.is_none());
        app.on_key(ch(KeyCode::Char('o')));
        assert_eq!(app.tool_override, Some(true));
        assert_eq!(app.content_state_label(false), "show");
        // The former `x` / `l` collapse hotkeys are gone (no separate entries).
    }

    #[test]
    fn history_esc_returns_to_the_menu() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("session-1.log"),
            "== session s finished: cancelled/failed ==\n",
        )
        .unwrap();
        let mut app = app();
        app.set_log_dir(dir.path().to_path_buf());
        app.open_history();
        assert_eq!(app.overlay, Overlay::History);
        assert_eq!(app.on_key(ch(KeyCode::Esc)), KeyAction::Idle);
        assert_eq!(app.overlay, Overlay::Menu);
    }

    #[test]
    fn history_enter_replays_the_selected_transcript() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("session-1.log"),
            "== session demo started 0s ago ==\nyou: refactor the parser\n\u{2192} tool: shell\n\u{2713} tool shell finished\n",
        )
        .unwrap();
        let mut app = app();
        app.set_log_dir(dir.path().to_path_buf());
        app.open_history();
        app.on_key(ch(KeyCode::Enter));
        assert_eq!(app.overlay, Overlay::Replay);
        assert_eq!(app.replay_title, "demo");
        assert!(
            app.replay_lines
                .iter()
                .any(|l| l.contains("refactor the parser")),
            "replay shows the transcript content:\n{:?}",
            app.replay_lines
        );
    }

    #[test]
    fn replay_esc_returns_to_the_history_list() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("session-1.log"),
            "== session demo started 0s ago ==\nhello there\n",
        )
        .unwrap();
        let mut app = app();
        app.set_log_dir(dir.path().to_path_buf());
        app.open_history();
        app.on_key(ch(KeyCode::Enter));
        assert_eq!(app.overlay, Overlay::Replay);
        assert_eq!(app.on_key(ch(KeyCode::Esc)), KeyAction::Idle);
        assert_eq!(app.overlay, Overlay::History);
    }

    #[test]
    fn open_history_notes_when_no_sessions_exist() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app();
        app.set_log_dir(dir.path().to_path_buf());
        app.open_history();
        assert_eq!(app.overlay, Overlay::History);
        assert!(app.history_items.is_empty());
        assert!(
            app.lines
                .iter()
                .any(|line| line.line.to_string().contains("no past sessions found")),
            "a helpful note appears when history is empty"
        );
    }

    #[test]
    fn submitted_prompt_keeps_the_user_line_structure() {
        // A multi-line prompt the user wrote with single newlines: Markdown
        // renders those as soft breaks (one folded paragraph), so the
        // transcript loses the line structure. The submission converts each
        // single newline into a hard break, so the rendered prompt keeps the
        // lines exactly as the user wrote them.
        let mut app = clean_app();
        app.editor.insert_str("first line");
        app.on_key(key(KeyCode::Enter, KeyModifiers::SHIFT));
        app.editor.insert_str("second line");
        assert_eq!(editor_text(&app), "first line\nsecond line");
        app.on_key(ctrl(KeyCode::Enter));
        let rows = rendered_text(&app);
        assert!(
            rows.iter().any(|row| row == "first line")
                && rows.iter().any(|row| row == "second line"),
            "each authored line renders as its own row: {rows:?}"
        );
    }

    #[test]
    fn authored_hard_breaks_and_blank_paragraphs_survive_submission() {
        // A prompt that already carries a hard break (two trailing spaces)
        // and a blank paragraph separation: both must be preserved exactly,
        // not doubled or folded.
        let mut app = clean_app();
        app.editor.insert_str("hard break line  ");
        app.on_key(key(KeyCode::Enter, KeyModifiers::SHIFT));
        app.on_key(key(KeyCode::Enter, KeyModifiers::SHIFT));
        app.editor.insert_str("after the gap");
        app.on_key(ctrl(KeyCode::Enter));
        let rows = rendered_text(&app);
        assert!(
            rows.iter().any(|row| row == "hard break line"),
            "the authored hard break renders as its own row: {rows:?}"
        );
        assert!(
            rows.iter().any(|row| row == "after the gap"),
            "the paragraph after the gap renders: {rows:?}"
        );
        // The pending prompt keeps the user's original text (history too).
        assert_eq!(
            app.take_pending_prompt().as_deref(),
            Some("hard break line  \n\nafter the gap"),
            "the dispatched prompt is the user's text, not the rendered form"
        );
    }

    #[test]
    fn prompt_rows_carry_the_prompt_voice_and_kind() {
        let mut app = clean_app();
        app.editor.insert_str("hello world");
        app.on_key(ctrl(KeyCode::Enter));
        let prompt_rows: Vec<&ScreenLine> = app
            .lines
            .iter()
            .filter(|line| line.kind == LineKind::Prompt)
            .collect();
        assert!(
            !prompt_rows.is_empty(),
            "the prompt block is logged as prompt rows: {:?}",
            rendered_text(&app)
        );
        for row in &prompt_rows {
            // The prompt voice rides on the row's line style, so plain prose
            // renders in it; the "You:" cue carries the voice on its span.
            assert_eq!(
                row.line.style.fg,
                Some(app.theme.prompt.fg.unwrap_or_default()),
                "prompt rows carry the prompt voice: {:?}",
                row.line.to_string()
            );
        }
    }

    #[test]
    fn theme_switch_recolours_prompt_rows_with_the_new_voice() {
        let mut app = clean_app();
        app.editor.insert_str("keep this prompt");
        app.on_key(ctrl(KeyCode::Enter));
        let before: Vec<String> = rendered_text(&app);
        let voice = app.theme.prompt.fg.unwrap_or_default();
        assert!(
            app.lines.iter().any(|line| line.kind == LineKind::Prompt),
            "prompt rows exist before the switch"
        );
        app.apply_theme(Theme::light());
        let new_voice = app.theme.prompt.fg.unwrap_or_default();
        assert_ne!(
            voice, new_voice,
            "the two themes declare different prompt voices"
        );
        let rows = rendered_text(&app);
        assert_eq!(
            before, rows,
            "a theme switch does not change the prompt text"
        );
        assert!(
            app.lines
                .iter()
                .filter(|line| line.kind == LineKind::Prompt)
                .all(|line| line.line.style.fg == Some(new_voice)),
            "prompt rows take the new theme's voice: {:?}",
            app.lines
                .iter()
                .map(|line| line.line.to_string())
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn prompt_resize_rerenders_with_the_voice_and_structure() {
        let mut app = clean_app();
        app.editor.insert_str("first line");
        app.on_key(key(KeyCode::Enter, KeyModifiers::SHIFT));
        app.editor.insert_str("second line");
        app.on_key(ctrl(KeyCode::Enter));
        let before = rendered_text(&app);
        assert!(
            before.iter().any(|row| row == "first line")
                && before.iter().any(|row| row == "second line"),
            "the structure survives before the resize: {before:?}"
        );
        app.resize(40, 24);
        let after = rendered_text(&app);
        assert!(
            after.iter().any(|row| row == "first line")
                && after.iter().any(|row| row == "second line"),
            "the structure survives the resize: {after:?}"
        );
        assert!(
            app.lines
                .iter()
                .filter(|line| line.kind == LineKind::Prompt)
                .all(|line| line.line.style.fg == Some(app.theme.prompt.fg.unwrap_or_default())),
            "the prompt voice survives the resize"
        );
    }

    #[test]
    fn editor_typed_text_carries_the_prompt_style() {
        let app = app();
        assert_eq!(
            app.editor.style(),
            app.theme.prompt,
            "typed prompt text carries the theme's prompt style"
        );
    }
}
