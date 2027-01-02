//! Rendering for the terminal UI.
//!
//! The layout is deliberately quiet: the transcript and prompt areas are
//! panels with a single top edge (no left, right, or bottom borders), so they
//! gain a row and a column of content compared to a fully boxed panel. Each
//! top edge leads with a two-cell `──` run before its title, so the edge reads
//! as a border line. The
//! theme's panel background fills everything, the standard black (or white in
//! the light theme) is the default for all output, and only thinking (a left
//! edge plus a muted tint) and highlighted code (an indentation plus a patch)
//! stand apart from it. A scrollbar rides the right edge of the transcript
//! panel at all times, sized to the panel and tracking the current window into
//! the full transcript.

use ratatui::layout::{Alignment, Constraint, Rect};
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};
use unicode_width::UnicodeWidthStr;

use super::app::{
    App, LineKind, MENU_CANCEL_INDEX, MENU_HOTKEYS, MENU_ITEMS, MENU_THINKING_INDEX,
    MENU_TOOL_INDEX, Overlay, REPLAY_HINT, prompt_block_title, wrap,
};

/// Rows reserved for the multiline prompt editor around the transcript.
const INPUT_ROWS: u16 = 4;

/// Extends one transcript row to the panel's full inner width so its
/// background reads as a solid block: ratatui styles cells only up to the
/// last span, so a short row would otherwise show a short patch of tint.
/// Spans with their own background (highlighted code) keep it, so code
/// patches stay distinct inside the row background.
fn full_width_line(line: &Line<'static>, bg: ratatui::style::Color, width: usize) -> Line<'static> {
    let mut line = line.clone();
    line.style = line.style.patch(Style::default().bg(bg));
    let current = line.width();
    if current < width {
        line.spans.push(Span::styled(
            " ".repeat(width - current),
            Style::default().bg(bg),
        ));
    }
    line
}

/// The full top edge of a top-only panel, so it reads as a border line: a
/// two-cell horizontal-line lead, then the title in its own style, then the
/// rest of the edge in the border style. It is overlaid on the panel because
/// ratatui draws a left-aligned title over the border's opening cells, erasing
/// the edge's start; keeping the title span in its native style preserves the
/// per-panel title styling (muted transcript title, bold overlay titles).
pub(crate) fn panel_top_edge(
    title: String,
    title_style: Style,
    border_style: Style,
    width: usize,
) -> Line<'static> {
    let lead = "──";
    let rest = width.saturating_sub(lead.chars().count() + title.width());
    Line::from(vec![
        Span::styled(lead, border_style),
        Span::styled(title, title_style),
        Span::styled("─".repeat(rest), border_style),
    ])
}

fn final_result_foreground(background: Color) -> Color {
    let Color::Rgb(r, g, b) = background else {
        return Color::Reset;
    };
    let linear = |channel| {
        let srgb = f64::from(channel) / 255.0;
        if srgb <= 0.04045 {
            srgb / 12.92
        } else {
            ((srgb + 0.055) / 1.055).powf(2.4)
        }
    };
    let luminance = 0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b);
    // Compare contrast ratios against black and white in relative luminance.
    if (luminance + 0.05) / 0.05 >= 1.05 / (luminance + 0.05) {
        Color::Rgb(0, 0, 0)
    } else {
        Color::Rgb(255, 255, 255)
    }
}

fn final_result_rule(width: usize, foreground: Color) -> Line<'static> {
    let style = Style::default().fg(foreground);
    let title = if width > "Final result".len() + 4 {
        "Final result"
    } else {
        "Result"
    };
    if width > title.len() + 4 {
        panel_top_edge(format!(" {title} "), style.bold(), style, width)
    } else if width >= title.len() {
        Line::from(Span::styled(title, style.bold()))
    } else {
        Line::from(Span::styled("─".repeat(width), style))
    }
}

/// Renders one frame of the application.
pub fn render(f: &mut ratatui::Frame, app: &App) {
    render_in(f, app, f.area(), true);
}

/// Draws the standalone Skott interface in a viewport of a host frame.
/// Only a focused, editable pane should own the terminal cursor.
pub fn render_in(f: &mut ratatui::Frame, app: &App, area: Rect, cursor: bool) {
    render_view(f, app, area, cursor, None);
}

/// Draw an observed agent in a host's frame, with no input editor or cursor.
pub fn render_observed_in(f: &mut ratatui::Frame, app: &App, area: Rect, reason: &str) {
    render_view(f, app, area, false, Some(reason));
}

fn render_view(
    f: &mut ratatui::Frame,
    app: &App,
    area: Rect,
    cursor: bool,
    observed: Option<&str>,
) {
    if area.is_empty() {
        return;
    }
    // Paint the whole frame with the theme's panel background and plain-text
    // foreground before anything else draws. Without this, any cell no later
    // widget happens to style (a short menu row, the gap below the last
    // transcript line, the prompt box's own background) keeps ratatui's
    // `Color::Reset`, which the terminal renders in *its own* default colors
    // — commonly a dark gray, not the theme's black — rather than the
    // theme's explicit background. One base fill guarantees every cell has an
    // explicit, theme-chosen color.
    f.render_widget(
        Block::default().style(
            Style::default()
                .bg(app.theme.panel_bg)
                .fg(app.theme.menu_plain.fg.unwrap_or_default()),
        ),
        area,
    );
    let vertical = ratatui::layout::Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(1),
        Constraint::Length(if observed.is_some() { 1 } else { INPUT_ROWS }),
    ]);
    let areas = vertical.split(area);
    // A four-constraint layout yields exactly four areas; `first_chunk`
    // degrades a short split to `None` instead of panicking on an index.
    let Some([header_area, stats_area, transcript_area, input_area]) =
        areas.as_ref().first_chunk().copied()
    else {
        return;
    };

    render_header(f, app, header_area);
    render_stats(f, app, stats_area);
    match if observed.is_some() {
        (false, Overlay::None)
    } else {
        (app.show_help, app.overlay)
    } {
        // The help overlay keeps its own dedicated rendering and scroll state.
        (true, _) => render_help(f, app, transcript_area),
        (false, Overlay::History) => render_history(f, app, transcript_area),
        (false, Overlay::Replay) => render_replay(f, app, transcript_area),
        (false, Overlay::Menu) => {
            render_transcript(f, app, transcript_area);
            render_menu(f, app, transcript_area);
        }
        (false, Overlay::ModelPicker) => {
            render_transcript(f, app, transcript_area);
            render_model_picker(f, app, transcript_area);
        }
        (false, Overlay::EffortPicker) => {
            render_transcript(f, app, transcript_area);
            render_effort_picker(f, app, transcript_area);
        }
        (false, Overlay::ThemePicker) => {
            render_transcript(f, app, transcript_area);
            render_theme_picker(f, app, transcript_area);
        }
        (false, Overlay::About) => {
            render_transcript(f, app, transcript_area);
            render_about(f, app, transcript_area);
        }
        (false, Overlay::None) => render_transcript(f, app, transcript_area),
    }
    if let Some(reason) = observed {
        f.render_widget(
            Paragraph::new(format!("{reason} · v thinking · o tools"))
                .style(Style::default().fg(app.theme.dim)),
            input_area,
        );
    } else {
        render_input(f, app, input_area, cursor);
    }
}

/// The live stats bar: working speed, average throughput, and context
/// utilization, with compaction shown only while it is in play. Shown even
/// before the first turn so the overview is always present.
fn render_stats(f: &mut ratatui::Frame, app: &App, area: Rect) {
    let stats_text = app.stats_line_for_width(usize::from(area.width));
    let text = if stats_text.is_empty() {
        " ⚡      — t/s   ·   ctx 0% —/—   ·   compactions 0".to_owned()
    } else {
        stats_text
    };
    let block = Block::default();
    let paragraph = Paragraph::new(Line::from(Span::styled(
        text,
        Style::default().fg(app.theme.stats),
    )))
    .block(block);
    f.render_widget(paragraph, area);
}

fn render_header(f: &mut ratatui::Frame, app: &App, area: Rect) {
    // A leading spinner that advances with wall-clock time gives a motion cue
    // an idle header lacks, so "is it working?" is answerable at a glance: it
    // spins only while a turn generates and stops on any terminal event.
    let spinner = match app.spinner() {
        Some(frame) => Span::styled(frame, Style::default().fg(app.theme.spinner).bold()),
        None => Span::from(" "),
    };
    let model = if app.running {
        app.theme.model_active
    } else {
        app.theme.model
    };
    let model_label = app
        .model
        .clone()
        .unwrap_or_else(|| "(none — press Tab)".to_owned());
    let title = Line::from(vec![
        Span::styled(
            format!("{} [{}] model: ", spinner, app.execution_scope.label()),
            app.theme.title,
        ),
        Span::styled(
            model_label,
            app.theme.title.patch(Style::default().fg(model)),
        ),
        Span::styled(
            format!(" · thinking: {} · {}", app.effort_label(), app.status),
            app.theme.title,
        ),
    ]);
    let block = Block::default()
        .borders(Borders::BOTTOM)
        .border_style(Style::default().fg(app.theme.panel_border))
        .title(title);
    f.render_widget(block, area);
}

fn render_transcript(f: &mut ratatui::Frame, app: &App, area: Rect) {
    // The panel's single top edge consumes no columns; the full width is the
    // inner content every transcript row's background must fill.
    let inner_width = usize::from(area.width.max(1));
    // The transcript presents the visibility-mode-filtered rows (reasoning and
    // tool output collapse/expand per the mode and any per-class override).
    // Visibility is strictly display-only: `app.lines` stays the always-logged
    // truth, so everything is logged either way and the title count below is
    // the honest logged count.
    let presented = app.presented_rows();
    let result_fg = final_result_foreground(app.theme.panel_bg);
    let lines: Vec<Line> = presented
        .iter()
        .map(|row| {
            if row.kind == LineKind::FinalResult {
                return full_width_line(
                    &final_result_rule(inner_width, result_fg),
                    row.bg,
                    inner_width,
                );
            }
            let mut line = full_width_line(&row.line, row.bg, inner_width);
            if row.kind == LineKind::FinalAnswer {
                line.style = line.style.fg(result_fg);
            }
            line
        })
        .collect();
    let block = Block::default()
        .borders(Borders::TOP)
        .border_style(Style::default().fg(app.theme.panel_border))
        .title(Span::styled(
            format!(" transcript [{}] ", app.lines.len()),
            Style::default().fg(app.theme.dim),
        ));
    let viewport = usize::from(area.height.saturating_sub(1));
    let max_scroll = presented
        .len()
        .saturating_sub(viewport)
        .min(usize::from(u16::MAX));
    let scroll = usize::from(app.scroll).min(max_scroll);
    let paragraph = Paragraph::new(Text::from(lines))
        .block(block)
        .scroll((scroll as u16, 0));
    f.render_widget(paragraph, area);
    // Ratatui draws the left-aligned title over the border's opening cells,
    // erasing the edge's start. Overlay the full edge so it reads as a border
    // line: a two-cell horizontal-line lead, the (muted) title, and the rest.
    let border = Style::default().fg(app.theme.panel_border);
    let edge = panel_top_edge(
        format!(" transcript [{}] ", app.lines.len()),
        Style::default().fg(app.theme.dim),
        border,
        inner_width,
    );
    f.render_widget(
        &edge,
        Rect::new(area.left(), area.top(), inner_width as u16, 1),
    );
    // The scroll location rides the top edge's right end (Blad-style), replacing
    // the right-edge scrollbar: a short `[P%] La-b/t STATE` marker reports where
    // the view sits without consuming a content column.
    if area.width > 0 && viewport > 0 {
        let location = location_indicator(presented.len(), scroll, viewport, app.theme.scrollbar);
        f.render_widget(
            Paragraph::new(Line::from(location)).alignment(Alignment::Right),
            Rect::new(area.left(), area.top(), inner_width as u16, 1),
        );
    }
}

/// The compact scroll location indicator, in the manner Blad shows position:
/// a percentage plus the visible line range and a top/scroll/bottom state. The
/// scrollbar is no longer drawn on the right edge by default; instead this short
/// location rides the panel's top edge, so the view reports where it sits without
/// occupying a content column. `[P%] La-b/t STATE`.
fn location_indicator(rows: usize, offset: usize, viewport: usize, style: Style) -> Span<'static> {
    let total = rows;
    let visible = viewport;
    let start = offset.min(total.saturating_sub(visible));
    let end = start.saturating_add(visible).min(total);
    let percentage = if total > visible {
        (start as f64 / (total - visible) as f64) * 100.0
    } else {
        100.0
    };
    let state = if start == 0 {
        "TOP"
    } else if end >= total {
        "BOTTOM"
    } else {
        "SCROLL"
    };
    let start_1 = if total == 0 { 0 } else { start + 1 };
    Span::styled(
        format!("[{percentage:5.1}%] L{start_1}-{end}/{total} {state} "),
        style,
    )
}

fn render_input(f: &mut ratatui::Frame, app: &App, area: Rect, cursor: bool) {
    f.render_widget(&app.editor, area);
    // The prompt box draws its title through ratatui's block title, which
    // erases the border's opening cells — so, like the transcript, overlay the
    // full edge (a two-cell horizontal-line lead, the title, then the rest)
    // onto the top border row to keep both top borders consistent.
    let inner_width = usize::from(area.width.max(1));
    let edge = panel_top_edge(
        prompt_block_title(),
        Style::default().fg(app.theme.dim),
        Style::default().fg(app.theme.panel_border),
        inner_width,
    );
    f.render_widget(
        &edge,
        Rect::new(area.left(), area.top(), inner_width as u16, 1),
    );
    // The editor reports the terminal-relative cursor position from the most
    // recent render; park the real terminal cursor there so typing is visible.
    if cursor && let Some(position) = app.editor.rendered_cursor_position() {
        f.set_cursor_position(position);
    }
}

fn render_help(f: &mut ratatui::Frame, app: &App, area: Rect) {
    let theme = &app.theme;
    let config_path = app
        .config_path
        .as_ref()
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_else(|| "(none found)".to_owned());
    let config_hint = format!(
        "  {} models are configured; Tab / Shift+Tab switch model and effort per prompt.",
        app.models.len()
    );
    let lines = vec![
        Line::from(Span::styled("skott help", theme.title)),
        Line::from(""),
        Line::from("  Ctrl+Enter       send / steer"),
        Line::from("  Enter            submit on a blank line, else a newline"),
        Line::from("  Shift+Enter      always insert a blank line"),
        Line::from("  Tab / Shift+Tab  next model / next thinking effort (per prompt)"),
        Line::from("  Ctrl+P           previous prompt history"),
        Line::from("  Ctrl+N           start a new session (fresh model conversation)"),
        Line::from("  Ctrl+C           cancel a running turn, or quit when idle"),
        Line::from("  Ctrl+D           quit when the prompt is empty"),
        Line::from("  PageUp / PageDown scroll the transcript"),
        Line::from("  Ctrl+Home / Ctrl+End jump to the beginning / end (also in replay)"),
        Line::from("  Ctrl+L           clear the transcript"),
        Line::from("  Click             toggles expand/collapse of a region"),
        Line::from("  Ctrl+S           cycle through all available UI themes"),
        Line::from("  Esc              open the menu (model / effort / session /"),
        Line::from("                       history / theme / reveal / collapse / quit)"),
        Line::from("  Ctrl+H           toggle this help"),
        Line::from(""),
        Line::from("  The top bar shows model, thinking effort, and status."),
        Line::from(""),
        Line::from("  Configuration (add agents / models here):"),
        Line::from(format!("    {config_path}")),
        Line::from("    Add a [[models]] entry: id, provider (llama-server or"),
        Line::from("    ollama), base_url, provider model name, deadline_secs."),
        Line::from("    Set theme = \"dark\" (default) or \"light\" for the UI palette;"),
        Line::from("    the --theme flag overrides it for one run."),
        Line::from("    Reuse agents declared in Kvist's kvist.toml:"),
        Line::from("    skott --import-kvist  (prints [[models]] to paste)."),
        Line::from("    Settings are retained per user (theme, show/hide state"),
        Line::from("    of thinking and tool output, selected model, and the"),
        Line::from("    preferred thinking effort per agent) across projects,"),
        Line::from("    working directories, attempts, prompts, sessions, and"),
        Line::from("    invocations of Skott; an explicit flag overrides them"),
        Line::from("    for one run."),
        Line::from(config_hint),
        Line::from(""),
        Line::from("  The stats bar shows: the one consolidated speed figure"),
        Line::from("  (t/s, session-wide generation throughput over decode"),
        Line::from("  time, like llama-server's, stable across the whole"),
        Line::from("  session), ctx (context utilization of the model window),"),
        Line::from("  compactions (successful reductions in this conversation),"),
        Line::from("  cumulative processed tokens, and elapsed time. The"),
        Line::from("  compaction field appears only while the live context is"),
        Line::from("  past the warm-up threshold, with an 'in ...' ETA while the"),
        Line::from("  context steadily climbs toward the limit; it is suppressed"),
        Line::from("  when the context is flat or was just rolled back by a"),
        Line::from("  compaction, so the number is honest"),
        Line::from(""),
        Line::from("  Transcript regions (reasoning, tool output) are"),
        Line::from("  presented by a visibility mode, display-only:"),
        Line::from("  auto-compact (default) keeps the latest region open"),
        Line::from("  until a newer one arrives, then collapses any prior"),
        Line::from("  collapsed (never shown unless expanded), expanded"),
        Line::from("  (always shown unless collapsed), hidden (never"),
        Line::from("  presented, not even a placeholder). Everything is"),
        Line::from("  always logged either way; a region's state can be"),
        Line::from("  changed at any time. Click a region to toggle"),
        Line::from("  its expand/collapse."),
        Line::from(""),
        Line::from("  Compaction keeps the model's context bounded by rolling"),
        Line::from("  complete tool groups into a lossy, nonbinding summary."),
        Line::from("  Sandboxed tasks have no default run cutoff. Optional"),
        Line::from("  --max-turns, --max-run-secs and --max-run-tokens bound work."),
        Line::from("  Guidance renews turn allowance, not task time/token caps."),
        Line::from("  Private transcripts are bounded and may contain secrets;"),
        Line::from("  --no-logs disables them. Visibility is display-only:"),
        Line::from("  everything is logged either way; the menu's reveal"),
        Line::from("  and collapse items change the presentation."),
        Line::from(match app.execution_scope {
            crate::session_log::ExecutionScope::SandboxedWorkspace => {
                "  Sandboxed tools deny network."
            }
            _ => "  Do not assume sandbox network confinement.",
        }),
        Line::from("  While running, submissions guide the active task."),
        Line::from("  Guidance keeps the objective, effects and prompt budgets."),
        Line::from("  Model/effort changes apply after completion; new session cancels."),
        Line::from(match app.execution_scope {
            crate::session_log::ExecutionScope::HostUnconfined => {
                "  WARNING: HOST UNCONFINED. Shell tools have real host privileges; writes and network are not sandbox constrained."
            }
            crate::session_log::ExecutionScope::SandboxedWorkspace => {
                "  Writes: working directory only."
            }
            crate::session_log::ExecutionScope::Unspecified => {
                "  Execution scope is unspecified; do not assume confinement."
            }
        }),
    ];
    let block = Block::default()
        .borders(Borders::TOP)
        .border_style(Style::default().fg(theme.panel_border))
        .title(Span::styled(" help", theme.title));
    // The scroll clamp must use the wrapped line count, not the logical line
    // count: on a narrow terminal each long line renders as several physical
    // lines, so `lines.len()` would undercount and hide the bottom of the help.
    let inner_width = area.width.max(1);
    let inner_height = area.height.saturating_sub(1).max(1);
    let paragraph = Paragraph::new(Text::from(lines))
        .block(block)
        .alignment(Alignment::Left)
        .wrap(Wrap { trim: false });
    let content_height = paragraph.line_count(inner_width) as u16;
    let scroll = app
        .help_scroll
        .min(content_height.saturating_sub(inner_height));
    f.render_widget(paragraph.scroll((scroll, 0)), area);
    let edge = panel_top_edge(
        " help".to_owned(),
        theme.title,
        Style::default().fg(theme.panel_border),
        usize::from(inner_width),
    );
    f.render_widget(&edge, Rect::new(area.left(), area.top(), inner_width, 1));
}

/// The action overlay menu, reached with Esc. Items are navigated with the
/// The `Esc` action menu: a compact pop-up list of session operations
/// selectable with arrow keys or `j`/`k`, activated with Enter, or via their
/// single-letter hotkeys; Esc or `b` returns to the prompt.
fn render_menu(f: &mut ratatui::Frame, app: &App, area: Rect) {
    let theme = &app.theme;
    // Build the menu lines with conditional cancel item.
    let mut lines: Vec<Line> = vec![
        Line::from(Span::styled(" skott menu ", theme.title)),
        Line::from(""),
        Line::from("  up/down or j/k select · enter act · esc / b return"),
        Line::from(""),
    ];
    for (index, item) in MENU_ITEMS.iter().enumerate() {
        // Skip the cancel item if not running.
        if index == MENU_CANCEL_INDEX && !app.running {
            continue;
        }
        let selected = index == app.menu_selection;
        let style = if selected {
            theme.menu_selected
        } else {
            theme.menu_plain
        };
        let marker = if selected { "> " } else { "  " };
        let hotkey = MENU_HOTKEYS[index];
        // The thinking and tool-output entries are tri-state (`show` / `hide` /
        // `last`); each entry states its current setting so the single entry
        // communicates the present choice. Selecting it and pressing Enter (or
        // its hotkey) cycles between the three states.
        let label = match index {
            MENU_THINKING_INDEX => format!(" {item}: {} ", app.content_state_label(true)),
            MENU_TOOL_INDEX => format!(" {item}: {} ", app.content_state_label(false)),
            _ => format!(" {item} "),
        };
        lines.push(Line::from(Span::styled(
            format!("  {marker}{label}({hotkey})"),
            style,
        )));
    }
    // Render the menu as a centered pop-up box.
    let menu_height = lines.len() as u16 + 2;
    let menu_width = 40;
    let y_offset = if area.height >= menu_height + 2 {
        (area.height - menu_height) / 2
    } else {
        1
    };
    let x_offset = if area.width >= menu_width + 4 {
        (area.width - menu_width) / 2
    } else {
        2
    };
    let menu_area = Rect::new(
        area.x + x_offset,
        area.y + y_offset,
        menu_width.min(area.width - x_offset * 2),
        menu_height.min(area.height - y_offset),
    );
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(theme.panel_border))
        .title(Span::styled(" menu", theme.title))
        .style(Style::default().bg(theme.panel_bg));
    let paragraph = Paragraph::new(Text::from(lines))
        .block(block)
        .style(Style::default().bg(theme.panel_bg))
        .alignment(Alignment::Left)
        .wrap(Wrap { trim: false });
    f.render_widget(paragraph, menu_area);
}

/// The about dialog: shows version, build date, commit SHA, and repository.
fn render_about(f: &mut ratatui::Frame, app: &App, area: Rect) {
    let theme = &app.theme;
    let version = env!("CARGO_PKG_VERSION");
    let git_sha = env!("GIT_SHA");
    let git_dirty = env!("GIT_DIRTY");
    let build_date = env!("BUILD_DATE");
    let repo = "https://github.com/Fairglow/kvist";

    let dirty_suffix = if git_dirty == "true" { " (dirty)" } else { "" };

    let lines: Vec<Line> = vec![
        Line::from(Span::styled(" skott ", theme.title)),
        Line::from(""),
        Line::from(format!(
            "  Version:   {}",
            Span::styled(version, theme.title)
        )),
        Line::from(format!(
            "  Build:     {}",
            Span::styled(build_date, theme.title)
        )),
        Line::from(format!(
            "  Commit:    {}{}",
            Span::styled(git_sha, theme.title),
            Span::from(dirty_suffix)
        )),
        Line::from(format!("  Repo:      {}", Span::styled(repo, theme.title))),
        Line::from(""),
        Line::from("  Esc or Enter to close"),
    ];

    let about_height = lines.len() as u16 + 2;
    let about_width = 50;
    let y_offset = if area.height >= about_height + 2 {
        (area.height - about_height) / 2
    } else {
        1
    };
    let x_offset = if area.width >= about_width + 4 {
        (area.width - about_width) / 2
    } else {
        2
    };
    let about_area = Rect::new(
        area.x + x_offset,
        area.y + y_offset,
        about_width.min(area.width - x_offset * 2),
        about_height.min(area.height - y_offset),
    );
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(theme.panel_border))
        .title(Span::styled(" about", theme.title))
        .style(Style::default().bg(theme.panel_bg));
    let paragraph = Paragraph::new(Text::from(lines))
        .block(block)
        .style(Style::default().bg(theme.panel_bg))
        .alignment(Alignment::Left)
        .wrap(Wrap { trim: false });
    f.render_widget(paragraph, about_area);
}

/// The model picker: a pop-up list of configured model ids. Enter selects
/// the highlighted model; Esc returns to the menu.
fn render_model_picker(f: &mut ratatui::Frame, app: &App, area: Rect) {
    let theme = &app.theme;
    let mut lines: Vec<Line> = vec![
        Line::from(Span::styled(" select model ", theme.title)),
        Line::from(""),
    ];
    for (index, model) in app.models.iter().enumerate() {
        let selected = index == app.model_selection;
        let style = if selected {
            theme.menu_selected
        } else {
            theme.menu_plain
        };
        let marker = if selected { "> " } else { "  " };
        let current = if app.model.as_deref() == Some(model.as_str()) {
            " (current)"
        } else {
            ""
        };
        lines.push(Line::from(Span::styled(
            format!("  {marker}{model}{current}"),
            style,
        )));
    }
    // Centered pop-up box.
    let picker_height = lines.len() as u16 + 2;
    let picker_width = 50;
    let y_offset = if area.height >= picker_height + 2 {
        (area.height - picker_height) / 2
    } else {
        1
    };
    let x_offset = if area.width >= picker_width + 4 {
        (area.width - picker_width) / 2
    } else {
        2
    };
    let picker_area = Rect::new(
        area.x + x_offset,
        area.y + y_offset,
        picker_width.min(area.width - x_offset * 2),
        picker_height.min(area.height - y_offset),
    );
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(theme.panel_border))
        .title(Span::styled(" models", theme.title))
        .style(Style::default().bg(theme.panel_bg));
    let paragraph = Paragraph::new(Text::from(lines))
        .block(block)
        .alignment(Alignment::Left)
        .wrap(Wrap { trim: false });
    f.render_widget(paragraph, picker_area);
}

/// The effort picker: a pop-up list of reasoning effort levels. Enter selects
/// the highlighted effort; Esc returns to the menu.
fn render_effort_picker(f: &mut ratatui::Frame, app: &App, area: Rect) {
    let theme = &app.theme;
    let mut lines: Vec<Line> = vec![
        Line::from(Span::styled(" thinking effort ", theme.title)),
        Line::from(""),
    ];
    for (index, effort) in crate::tui::app::EFFORTS.iter().enumerate() {
        let selected = index == app.effort_selection;
        let style = if selected {
            theme.menu_selected
        } else {
            theme.menu_plain
        };
        let marker = if selected { "> " } else { "  " };
        let current = if *effort == app.effort {
            " (current)"
        } else {
            ""
        };
        lines.push(Line::from(Span::styled(
            format!("  {marker}{}{current}", effort.as_str()),
            style,
        )));
    }
    // Centered pop-up box.
    let picker_height = lines.len() as u16 + 2;
    let picker_width = 35;
    let y_offset = if area.height >= picker_height + 2 {
        (area.height - picker_height) / 2
    } else {
        1
    };
    let x_offset = if area.width >= picker_width + 4 {
        (area.width - picker_width) / 2
    } else {
        2
    };
    let picker_area = Rect::new(
        area.x + x_offset,
        area.y + y_offset,
        picker_width.min(area.width - x_offset * 2),
        picker_height.min(area.height - y_offset),
    );
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(theme.panel_border))
        .title(Span::styled(" effort", theme.title))
        .style(Style::default().bg(theme.panel_bg));
    let paragraph = Paragraph::new(Text::from(lines))
        .block(block)
        .alignment(Alignment::Left)
        .wrap(Wrap { trim: false });
    f.render_widget(paragraph, picker_area);
}

/// The session-history overlay: a scrollable list of past transcripts. Enter
/// replays the highlighted session; Esc returns to the action menu.
fn render_history(f: &mut ratatui::Frame, app: &App, area: Rect) {
    let theme = &app.theme;
    let mut lines: Vec<Line> = vec![
        Line::from(Span::styled(" session history ", theme.title)),
        Line::from(""),
        Line::from("  up/down or j/k select · enter replay · esc back"),
        Line::from(""),
    ];
    if app.history_items.is_empty() {
        lines.push(Line::from(Span::styled(
            "  no past sessions found",
            Style::default().fg(theme.warn),
        )));
    } else {
        for (index, item) in app.history_items.iter().enumerate() {
            let selected = index == app.history_selection;
            let style = if selected {
                theme.menu_selected
            } else {
                theme.menu_plain
            };
            let marker = if selected { "> " } else { "  " };
            lines.push(Line::from(Span::styled(
                format!("  {marker}{}  {}", item.id, item.describe()),
                style,
            )));
        }
    }
    let block = Block::default()
        .borders(Borders::TOP)
        .border_style(Style::default().fg(theme.panel_border))
        .title(Span::styled(" sessions", theme.title));
    // The scroll clamp must use the wrapped line count so long session ids
    // that wrap onto several physical lines stay reachable.
    let inner_width = area.width.max(1);
    let inner_height = area.height.saturating_sub(1).max(1);
    let rows = visible_overlay_rows(
        lines.into_iter(),
        inner_width,
        inner_height,
        app.history_scroll,
    );
    let paragraph = Paragraph::new(Text::from(rows))
        .block(block)
        .alignment(Alignment::Left);
    f.render_widget(paragraph, area);
    let edge = panel_top_edge(
        " sessions".to_owned(),
        theme.title,
        Style::default().fg(theme.panel_border),
        usize::from(inner_width),
    );
    f.render_widget(&edge, Rect::new(area.left(), area.top(), inner_width, 1));
}

/// The theme-picker overlay, reached from the menu's "Theme" item: every
/// theme name the app discovered, highlighting the one in effect. Enter
/// applies the highlighted theme and returns to the prompt; Esc backs out to
/// the menu without changing anything.
fn render_theme_picker(f: &mut ratatui::Frame, app: &App, area: Rect) {
    let theme = &app.theme;
    let mut lines: Vec<Line> = vec![
        Line::from(Span::styled(" themes ", theme.title)),
        Line::from(""),
        Line::from("  up/down or j/k select · enter apply · esc back"),
        Line::from(""),
    ];
    for (index, name) in app.available_themes.iter().enumerate() {
        let selected = index == app.theme_selection;
        let style = if selected {
            theme.menu_selected
        } else {
            theme.menu_plain
        };
        let marker = if selected { "> " } else { "  " };
        let current = if *name == theme.name {
            "  (current)"
        } else {
            ""
        };
        lines.push(Line::from(Span::styled(
            format!("  {marker}{name}{current}"),
            style,
        )));
    }
    let block = Block::default()
        .borders(Borders::TOP)
        .border_style(Style::default().fg(theme.panel_border))
        .title(Span::styled(" themes", theme.title));
    let paragraph = Paragraph::new(Text::from(lines))
        .block(block)
        .alignment(Alignment::Left)
        .wrap(Wrap { trim: false });
    f.render_widget(paragraph, area);
    let edge = panel_top_edge(
        " themes".to_owned(),
        theme.title,
        Style::default().fg(theme.panel_border),
        usize::from(area.width.max(1)),
    );
    f.render_widget(
        &edge,
        Rect::new(area.left(), area.top(), area.width.max(1), 1),
    );
}

/// A read-only replay of one past session's transcript. Esc returns to the
/// session-history list; navigation scrolls the transcript.
fn render_replay(f: &mut ratatui::Frame, app: &App, area: Rect) {
    let theme = &app.theme;
    let mut lines: Vec<Line> = Vec::new();
    lines.push(Line::from(Span::styled(
        format!(" replay {} ", app.replay_title),
        theme.title,
    )));
    lines.push(Line::from(""));
    lines.push(Line::from(REPLAY_HINT));
    lines.push(Line::from(""));
    let content = app.replay_lines.iter().map(|line| {
        Line::from(Span::styled(
            line.as_str(),
            Style::default().fg(theme.menu_plain.fg.unwrap_or_default()),
        ))
    });
    let block = Block::default()
        .borders(Borders::TOP)
        .border_style(Style::default().fg(theme.panel_border))
        .title(Span::styled(" replay", theme.title));
    // The scroll clamp must use the wrapped line count so long replayed lines
    // that wrap onto several physical lines stay reachable.
    let inner_width = area.width.saturating_sub(1).max(1);
    let inner_height = area.height.saturating_sub(1).max(1);
    let rows = visible_overlay_rows(
        lines.into_iter().chain(content),
        inner_width,
        inner_height,
        app.replay_scroll,
    );
    let paragraph = Paragraph::new(Text::from(rows)).alignment(Alignment::Left);
    f.render_widget(block, area);
    let content_area = Rect::new(
        area.left(),
        area.top().saturating_add(1),
        area.width.saturating_sub(1),
        area.height.saturating_sub(1),
    );
    f.render_widget(paragraph, content_area);
    let edge = panel_top_edge(
        format!(" replay {} ", app.replay_title),
        theme.title,
        Style::default().fg(theme.panel_border),
        usize::from(area.width),
    );
    f.render_widget(&edge, Rect::new(area.left(), area.top(), area.width, 1));
    // The scroll location rides the replay top edge's right end (Blad-style),
    // replacing the right-edge scrollbar: a short `[P%] La-b/t STATE` marker.
    let viewport = usize::from(area.height.saturating_sub(1));
    if area.width > 0 && viewport > 0 {
        let location = location_indicator(
            app.replay_row_count(),
            app.replay_scroll,
            viewport,
            theme.scrollbar,
        );
        f.render_widget(
            Paragraph::new(Line::from(location)).alignment(Alignment::Right),
            Rect::new(area.left(), area.top(), area.width, 1),
        );
    }
}

fn visible_overlay_rows<'a>(
    lines: impl Iterator<Item = Line<'a>> + Clone,
    width: u16,
    height: u16,
    offset: usize,
) -> Vec<Line<'static>> {
    let count = lines
        .clone()
        .map(|line| wrap(&line.to_string(), usize::from(width)).len())
        .sum::<usize>();
    let start = offset.min(count.saturating_sub(usize::from(height)));
    lines
        .flat_map(|line| {
            let style = line
                .spans
                .first()
                .map_or(line.style, |span| line.style.patch(span.style));
            wrap(&line.to_string(), usize::from(width))
                .into_iter()
                .map(move |text| Line::styled(text, style))
        })
        .skip(start)
        .take(usize::from(height))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::render;
    use crate::session::Event;
    use crate::tui::app::{App, Overlay};
    use crate::tui::theme::Theme;
    use crossterm::event::KeyCode;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::text::Line;
    use sav::ReasoningEffort;
    use std::path::PathBuf;

    /// Draws one frame and returns the test backend for inspection.
    fn draw(app: &App) -> TestBackend {
        // Frame the app in its own reported size so tall frames actually render
        // tall (a fixed size would ignore the app's height).
        let backend = TestBackend::new(app.width, app.height);
        let mut terminal = Terminal::new(backend).expect("test terminal");
        terminal
            .draw(|frame| render(frame, app))
            .expect("frame draws");
        terminal.backend().clone()
    }

    /// An app with one transcript row of content, for layout assertions.
    fn app_with_row(width: u16, height: u16) -> App {
        let mut app = new_app(width, height);
        app.lines.push(crate::tui::app::ScreenLine {
            line: Line::from("one line of output"),
            kind: crate::tui::app::LineKind::Normal,
            md: None,
            bg: app.theme.panel_bg,
            reasoning_first: false,
            sequence: None,
        });
        app
    }

    #[test]
    fn menu_states_the_thinking_and_tool_tri_state_labels() {
        // Thinking and tool output are each a single tri-state entry; the menu
        // states the current `show` / `hide` / `last` setting so the one entry
        // communicates the present choice.
        // A tall frame so every menu item (including Tool output) is within the
        // centered menu box's visible window.
        let mut app = app_with_row(60, 30);
        app.overlay = Overlay::Menu;
        // Default: no override, so both classes read `last`.
        let text = buffer_text(&draw(&app));
        assert!(
            text.contains("Thinking: last") && text.contains("Tool output: last"),
            "menu states the default `last` tri-state:\n{text}"
        );
        // The former separate reveal/collapse entries are gone: one entry each.
        assert!(
            !text.contains("Reveal thinking")
                && !text.contains("Collapse thinking")
                && !text.contains("Reveal tool output")
                && !text.contains("Collapse tool output"),
            "no separate reveal/collapse entries:\n{text}"
        );
        // Cycling to `show` then `hide` updates the stated label.
        app.cycle_content_state(true);
        let text = buffer_text(&draw(&app));
        assert!(
            text.contains("Thinking: show"),
            "thinking cycled to `show`:\n{text}"
        );
        app.cycle_content_state(true);
        let text = buffer_text(&draw(&app));
        assert!(
            text.contains("Thinking: hide"),
            "thinking cycled to `hide`:\n{text}"
        );
        app.cycle_content_state(true);
        let text = buffer_text(&draw(&app));
        assert!(
            text.contains("Thinking: last"),
            "thinking cycled back to `last`:\n{text}"
        );
        // Tool output cycles independently in the same manner.
        app.cycle_content_state(false);
        let text = buffer_text(&draw(&app));
        assert!(
            text.contains("Tool output: show"),
            "tool output cycled to `show`:\n{text}"
        );
    }

    fn new_app(width: u16, height: u16) -> App {
        // Test fixtures never touch the real per-user settings store.
        let mut app = App::new(
            &["local".to_owned()],
            Some("local"),
            ReasoningEffort::Medium,
            None,
            width,
            height,
            Theme::dark(),
        );
        app.settings_path = None;
        app
    }

    #[test]
    fn stats_row_shows_live_content_when_populated() {
        // The stats bar must render real statistics on its single row, not just a
        // border or heading, so the user sees working speed, context, and total
        // tokens while the session runs.
        let mut app = new_app(100, 30);
        app.push_event(Event::Progress {
            token_accounting: crate::session::TokenAccounting::Provider,
            input_tokens: 25000,
            output_tokens: 2000,
            context_tokens: 30000,
            context_limit: 81920,
            context_utilization: 0.366,
            compaction_progress: 0.0,
            telemetry: Default::default(),
            compactions: 0,
            generation_tokens_per_sec: 62.0,
            average_tokens_per_sec: 214.0,
            total_tokens: 45200,
            elapsed_secs: 332.5,
        });
        let backend = draw(&app);
        let text = buffer_text(&backend);
        // Row 0 is the header, row 1 is the stats bar.
        let stats_row = text.lines().nth(1).expect("stats row");
        assert!(
            stats_row.contains("62 t/s")
                && !stats_row.contains("avg")
                && stats_row.contains("81.92k")
                && stats_row.contains("compactions 0")
                && stats_row.contains("45.2k tok"),
            "stats content must be visible, got: {stats_row:?}"
        );
    }

    #[test]
    fn stats_row_is_placeholder_when_idle() {
        // Before any progress the stats bar shows a static placeholder hint,
        // and it names no field (compaction in particular) that a live row
        // would hide.
        let app = new_app(100, 30);
        let backend = draw(&app);
        let text = buffer_text(&backend);
        let stats_row = text.lines().nth(1).expect("stats row");
        assert!(
            stats_row.contains("t/s")
                && stats_row.contains("ctx")
                && !stats_row.contains("compaction "),
            "placeholder:\n{stats_row:?}"
        );
    }

    #[test]
    fn execution_scope_stays_visible_on_narrow_terminals() {
        let mut app = new_app(20, 12);
        app.execution_scope = crate::session_log::ExecutionScope::HostUnconfined;
        let text = buffer_text(&draw(&app));
        assert!(text.lines().next().unwrap().contains("HOST UNCONFINED"));
        app.execution_scope = crate::session_log::ExecutionScope::SandboxedWorkspace;
        assert!(
            buffer_text(&draw(&app))
                .lines()
                .next()
                .unwrap()
                .contains("SANDBOX")
        );
    }

    fn buffer_text(backend: &TestBackend) -> String {
        let buffer = backend.buffer();
        let mut out = String::new();
        for y in 0..buffer.area.height {
            for x in 0..buffer.area.width {
                match buffer.cell((x, y)) {
                    Some(cell) => out.push_str(cell.symbol()),
                    None => out.push(' '),
                }
            }
            out.push('\n');
        }
        out
    }

    #[test]
    fn panels_use_only_a_top_edge_and_the_location_indicator_rides_the_edge() {
        let app = app_with_row(40, 12);
        let text = buffer_text(&draw(&app));
        let lines: Vec<&str> = text.lines().collect();
        // Rows: header(0), stats(1), transcript box(2..=8 with INPUT_ROWS=4
        // -> transcript is 12-1-1-4=6 rows: 2..=7), prompt(8..=11).
        let transcript_top = lines[2];
        let transcript_bottom = lines[7];
        let prompt_top = lines[8];
        // The top edge carries a run of ─ with the title inlined, and no
        // corner or vertical borders anywhere on it.
        assert_eq!(
            transcript_top.chars().count(),
            40,
            "transcript top row:\n{text}"
        );
        // The edge leads with a run of horizontal-line cells; the trailing border
        // run is now occupied by the scroll location indicator on the right end,
        // so a two-cell run (the lead) still reads as a border line.
        assert!(
            transcript_top.contains("──"),
            "transcript top edge leads with horizontal-line cells:\n{text}"
        );
        // The edge opens with a run of horizontal-line cells before the title,
        // so it reads as a border line rather than starting with the title.
        assert!(
            transcript_top.starts_with("──"),
            "top edge must lead with horizontal-line cells:\n{text}"
        );
        assert!(
            !transcript_top.contains('┌')
                && !transcript_top.contains('┐')
                && !transcript_top.contains('│'),
            "no corner or side borders:\n{text}"
        );
        // The bottom row of each panel is content, not a border.
        assert!(
            !transcript_bottom.contains('─'),
            "bottom border gone:\n{text}"
        );
        assert!(
            !prompt_top.contains('│'),
            "no left border on the prompt:\n{text}"
        );
        // Like the transcript, the prompt's top edge leads with a run of
        // horizontal-line cells before its title, so both top borders read the
        // same way (a border line that opens with `──`).
        assert!(
            prompt_top.starts_with("──"),
            "prompt top edge must lead with horizontal-line cells:\n{text}"
        );
        // The scrollbar is no longer drawn on the right edge by default. Instead
        // the compact scroll location indicator (Blad-style) rides the top edge's
        // right end, and the transcript content rows carry no scrollbar symbols.
        assert!(
            transcript_top.contains("[100.0%]")
                && transcript_top.contains("L1-4/4")
                && transcript_top.contains("TOP"),
            "location indicator on the top edge:\n{text}"
        );
        for row in lines[3..=7].iter() {
            let last = row.chars().last().expect("row has a last cell");
            assert!(
                !matches!(last, '▼' | '▲' | '│' | '█'),
                "no scrollbar on the content rows (got {last:?}):\n{text}"
            );
        }
    }

    #[test]
    fn replay_shows_location_and_does_not_cover_the_wrapped_tail() {
        use crossterm::event::{KeyEvent, KeyModifiers};
        for theme in [Theme::dark(), Theme::light()] {
            let mut app = new_app(20, 14);
            app.theme = theme;
            app.overlay = Overlay::Replay;
            app.replay_title = "a title that wraps over multiple rows".to_owned();
            app.replay_lines = vec!["abcdefghijklmnopqrs".to_owned(); 40];
            app.replay_lines.push("TAIL-12345678901234Z".to_owned());
            app.on_key(KeyEvent::new(KeyCode::End, KeyModifiers::CONTROL));
            let backend = draw(&app);
            let buffer = backend.buffer();
            // The scrollbar is no longer drawn on the right edge; the compact
            // scroll location indicator (Blad-style) rides the replay top edge's
            // right end (frame row 2), themed with the scrollbar colour.
            let top_text = buffer_text(&backend);
            let top_row = top_text.lines().nth(2).expect("top edge row");
            assert!(
                top_row.contains('%'),
                "location indicator on the replay top edge:\n{top_text}"
            );
            // The content rows carry no scrollbar symbols.
            for y in 3..10 {
                let cell = buffer.cell((19, y)).expect("content cell");
                assert!(
                    !matches!(cell.symbol(), "▲" | "▼" | "│" | "█"),
                    "no scrollbar on the replay content rows at row {y}:\n{}",
                    buffer_text(&backend)
                );
            }
            let visible_content: String = (3..10)
                .map(|y| {
                    (0..19)
                        .map(|x| buffer.cell((x, y)).unwrap().symbol())
                        .collect::<String>()
                        .trim_end()
                        .to_owned()
                })
                .collect();
            assert!(
                visible_content.contains("TAIL-12345678901234Z"),
                "the final source character must not be overwritten:\n{}",
                buffer_text(&backend)
            );
            let bottom = buffer.clone();
            app.on_key(KeyEvent::new(KeyCode::Home, KeyModifiers::CONTROL));
            let top = draw(&app);
            assert_ne!(top.buffer(), &bottom);
            assert!(buffer_text(&top).contains("replay"));
            app.on_key(KeyEvent::new(KeyCode::End, KeyModifiers::CONTROL));
            assert_eq!(draw(&app).buffer(), &bottom);
        }
    }

    #[test]
    fn replay_location_handles_empty_short_and_one_column_views() {
        for width in [1, 2, 40] {
            for lines in [Vec::new(), vec!["short".to_owned()]] {
                let mut app = new_app(width, 14);
                app.overlay = Overlay::Replay;
                app.replay_lines = lines;
                let backend = draw(&app);
                // No scrollbar on the content rows; the location indicator rides
                // the top edge (frame row 2) and degrades gracefully on short and
                // one-column views without panicking.
                let cell = backend.buffer().cell((width.saturating_sub(1), 3)).unwrap();
                assert!(
                    !matches!(cell.symbol(), "▲" | "▼" | "│" | "█"),
                    "no scrollbar on a short/one-column replay view at width {width}:\n{}",
                    buffer_text(&backend)
                );
            }
        }
    }

    #[test]
    fn replay_long_history_tail_remains_reachable_after_resize() {
        use crossterm::event::{KeyEvent, KeyModifiers};
        let mut app = new_app(20, 14);
        app.overlay = Overlay::Replay;
        app.replay_lines = vec!["a row that wraps on narrow terminals".to_owned(); 35_000];
        app.replay_lines.push("FINAL-TAIL".to_owned());
        for (width, height) in [(20, 14), (100, 30), (12, 12)] {
            app.resize(width, height);
            app.on_key(KeyEvent::new(KeyCode::End, KeyModifiers::CONTROL));
            let text = buffer_text(&draw(&app));
            assert!(
                text.contains("FINAL-TAIL"),
                "tail at {width}x{height}:\n{text}"
            );
        }
    }

    #[test]
    fn help_overlay_wraps_long_lines_inside_the_border() {
        let mut app = new_app(40, 45);
        app.show_help = true;
        app.config_path = Some(PathBuf::from(
            "/opt/very/deep/llama/server/path/with/a/long/skott.toml",
        ));
        // The help content is taller than the first page, so scroll one page
        // down to reveal the wrapped path tail inside the box.
        app.scroll_down(1);
        let text = buffer_text(&draw(&app));
        // The path is far longer than the inner width; with soft wrapping its
        // tail stays visible inside the box instead of being truncated.
        assert!(text.contains("skott.toml"), "wrapped tail missing:\n{text}");
        // Every rendered line stays inside the border width: soft wrapping,
        // never truncation.
        for line in text.lines() {
            assert!(line.chars().count() <= 40, "line overflows: {line:?}");
        }
    }

    #[test]
    fn help_overlay_scroll_reaches_the_wrapped_bottom() {
        let mut app = new_app(40, 12);
        app.show_help = true;
        app.config_path = Some(PathBuf::from(
            "/opt/very/deep/llama/server/path/with/a/long/skott.toml",
        ));
        // The help content is taller than the transcript box, so scrolling
        // down must reach its wrapped bottom. Scroll until the bottom line is
        // visible, robust to any growth of the documented content.
        let mut reached = false;
        for _ in 0..80 {
            app.scroll_down(1);
            if buffer_text(&draw(&app)).contains("Writes: working directory only.") {
                reached = true;
                break;
            }
        }
        let text = buffer_text(&draw(&app));
        assert!(reached, "wrapped bottom not reachable:\n{text}");
        assert!(app.help_scroll > 0, "help scrolled");
        assert!(
            text.contains("Writes: working directory only."),
            "wrapped bottom reachable:\n{text}"
        );
    }

    #[test]
    fn history_wraps_long_session_entries_inside_the_border() {
        let mut app = new_app(40, 12);
        app.overlay = Overlay::History;
        // Scroll past the end; the clamp must account for the wrapped item
        // rows so the wrapped tail of the long entry stays visible.
        app.history_scroll = 10_000;
        app.history_items = vec![crate::history::SessionEntry {
            id: "a session identifier that is much longer than the forty column panel".to_owned(),
            path: PathBuf::from("missing.jsonl"),
            turns: None,
            tokens: None,
            success: None,
        }];
        let text = buffer_text(&draw(&app));
        assert!(
            text.contains("forty column panel"),
            "wrapped tail missing:\n{text}"
        );
        for line in text.lines() {
            assert!(line.chars().count() <= 40, "line overflows: {line:?}");
        }
    }

    #[test]
    fn frame_shows_header_editor_text_and_parked_cursor() {
        let mut app = App::new(
            &["local".to_owned(), "ollama".to_owned()],
            Some("local"),
            ReasoningEffort::Medium,
            None,
            60,
            20,
            Theme::dark(),
        );
        app.settings_path = None;
        app.editor.insert_str("hello world");
        let mut backend = draw(&app);
        let text = buffer_text(&backend);
        // Header reports the selection; the editor shows the prompt text.
        assert!(
            text.contains("model: local"),
            "header shows the model:\n{text}"
        );
        assert!(
            text.contains("thinking: medium"),
            "header shows the effort:\n{text}"
        );
        assert!(
            text.contains("hello world"),
            "editor shows the typed text:\n{text}"
        );
        // The terminal cursor is parked exactly where the editor says it is.
        let expected = app
            .editor
            .rendered_cursor_position()
            .expect("cursor visible after render");
        backend.assert_cursor_position(expected);
    }

    #[test]
    fn help_overlay_documents_configuration_and_import() {
        let mut app = App::new(
            &["local".to_owned()],
            Some("local"),
            ReasoningEffort::Medium,
            Some(std::path::PathBuf::from("/cfg/skott.toml")),
            60,
            52,
            Theme::dark(),
        );
        app.settings_path = None;
        app.on_key(crossterm::event::KeyEvent::new(
            KeyCode::Char('h'),
            crossterm::event::KeyModifiers::CONTROL,
        ));
        assert!(app.show_help);
        let backend = draw(&app);
        let text = buffer_text(&backend);
        assert!(text.contains("Ctrl+Enter"), "help lists the send key:");
        assert!(
            text.contains("/cfg/skott.toml"),
            "help names the config path:"
        );
        assert!(
            text.contains("--import-kvist"),
            "help documents reusing Kvist agents:"
        );
        assert!(
            text.contains("theme"),
            "help documents the theming support:"
        );
    }

    #[test]
    fn help_overlay_is_scrollable_top_and_bottom() {
        // On a short frame the help overflows the transcript box; scrolling
        // reaches content that is not visible at scroll zero.
        let mut app = App::new(
            &["local".to_owned()],
            Some("local"),
            ReasoningEffort::Medium,
            Some(std::path::PathBuf::from("/cfg/skott.toml")),
            60,
            20,
            Theme::dark(),
        );
        app.settings_path = None;
        app.on_key(crossterm::event::KeyEvent::new(
            KeyCode::Char('h'),
            crossterm::event::KeyModifiers::CONTROL,
        ));
        // Top of the help is visible without scrolling.
        assert!(
            buffer_text(&draw(&app)).contains("skott help"),
            "top of help visible at scroll 0"
        );
        // Scrolling down several pages reaches the bottom of the help.
        for _ in 0..8 {
            app.on_key(crossterm::event::KeyEvent::new(
                KeyCode::PageDown,
                crossterm::event::KeyModifiers::NONE,
            ));
        }
        let text = buffer_text(&draw(&app));
        assert!(app.help_scroll > 0, "help scrolled");
        assert!(
            text.contains("Writes: working directory only."),
            "bottom of the help is reachable:\n{text}"
        );
    }

    #[test]
    fn transcript_row_backgrounds_follow_the_theme() {
        // Ordinary output sits on the theme's panel background, thinking on its
        // tint, so the two areas stand apart from the black default.
        let mut app = new_app(60, 12);
        app.push_event(Event::Reasoning("thinking…".to_owned()));
        // The trailing blank line flushes the answer paragraph to the
        // transcript (streamed text accumulates until paragraph boundaries).
        app.push_event(Event::Text("an answer\n\n".to_owned()));
        let backend = draw(&app);
        let buffer = backend.buffer();
        // Find the row that shows the reasoning line; its first cell carries
        // the reasoning tint, while an answer row carries the panel background.
        let cell_bg = |x: u16, y: u16| -> Option<ratatui::style::Color> {
            buffer.cell((x, y)).and_then(|cell| cell.style().bg)
        };
        let text = buffer_text(&backend);
        let reasoning_y = text
            .lines()
            .position(|line| line.contains("thinking…"))
            .expect("reasoning visible");
        let answer_y = text
            .lines()
            .position(|line| line.contains("an answer"))
            .expect("answer visible");
        assert_eq!(
            cell_bg(0, reasoning_y as u16),
            Some(app.theme.reasoning_bg),
            "reasoning strip carries its tint"
        );
        assert_eq!(
            cell_bg(0, answer_y as u16),
            Some(app.theme.panel_bg),
            "ordinary output carries the panel background"
        );
    }

    #[test]
    fn final_result_is_labeled_and_high_contrast_across_theme_changes() {
        use ratatui::style::{Color, Modifier};

        let mut app = new_app(60, 20);
        app.push_event(Event::Note("before answer".into()));
        app.push_event(Event::Finished {
            message: "Answer with **emphasis**.".into(),
        });
        let notice_fg = app.theme.dim;
        for (theme, width, label, fg) in [
            (Theme::dark(), 60, "Final result", Color::Rgb(255, 255, 255)),
            (Theme::light(), 14, "Result", Color::Rgb(0, 0, 0)),
            (Theme::terminal(), 30, "Final result", Color::Reset),
        ] {
            app.use_host_theme(theme);
            app.resize(width, 20);
            let backend = draw(&app);
            let buffer = backend.buffer();
            let text = buffer_text(&backend);
            let rule = text.lines().position(|row| row.contains(label)).unwrap() as u16;
            let last_cell = buffer.cell((width - 1, rule)).unwrap();
            assert_eq!(last_cell.symbol(), "─", "{text}");
            assert_eq!(last_cell.fg, fg, "{text}");
            assert_eq!(buffer.cell((0, rule + 1)).unwrap().fg, fg, "{text}");
            let (emphasis_row, emphasis_col) = text
                .lines()
                .enumerate()
                .find_map(|(y, row)| row.find("emphasis").map(|x| (y as u16, x as u16)))
                .unwrap();
            assert!(
                buffer
                    .cell((emphasis_col, emphasis_row))
                    .unwrap()
                    .modifier
                    .contains(Modifier::BOLD),
                "{text}"
            );
            assert_eq!(buffer.cell((0, rule - 1)).unwrap().fg, notice_fg, "{text}");
        }
    }

    /// Regression test for the "hidden background" bug: every cell in every
    /// view must carry an explicit theme background rather than falling
    /// through to `Color::Reset`, which lets the terminal's own ambient
    /// default color leak through. The full-frame base fill at the top of
    /// `render()` is what guarantees this for panels that never set their
    /// own `.bg(...)` (menu, help, history, replay, stats, header, prompt).
    #[test]
    fn every_cell_in_every_overlay_carries_an_explicit_background() {
        for overlay in [
            Overlay::None,
            Overlay::Menu,
            Overlay::History,
            Overlay::Replay,
            Overlay::ThemePicker,
        ] {
            let mut app = app_with_row(60, 20);
            app.overlay = overlay;
            if overlay == Overlay::ThemePicker {
                app.set_theme_catalog(None);
            }
            let backend = draw(&app);
            let buffer = backend.buffer();
            for y in 0..app.height {
                for x in 0..app.width {
                    let bg = buffer.cell((x, y)).and_then(|cell| cell.style().bg);
                    assert!(
                        bg.is_some(),
                        "cell ({x}, {y}) under overlay {overlay:?} has no explicit \
                         background and would leak the terminal's default color"
                    );
                }
            }
        }
    }

    #[test]
    fn ctrl_end_with_collapsed_runs_renders_latest_output_never_blank() {
        let mut app = App::new(
            &["demo".to_owned()],
            Some("demo"),
            ReasoningEffort::Medium,
            None,
            80,
            24,
            Theme::dark(),
        );
        app.settings_path = None;
        for turn in 0..8 {
            app.push_event(Event::Reasoning(format!(
                "turn {turn} reasoning line 1\nturn {turn} reasoning line 2\nturn {turn} reasoning line 3\nturn {turn} reasoning line 4\n"
            )));
            app.push_event(Event::ToolCall {
                name: "shell".to_owned(),
                description: format!("run command {turn}"),
                detail: None,
            });
            app.push_event(Event::ToolResult {
                name: "shell".to_owned(),
                description: format!("result {turn}"),
                failed: false,
            });
            app.push_event(Event::Text(format!("answer for turn {turn}\n\n")));
        }
        app.push_event(Event::Note("final visible tail marker".to_owned()));
        app.scroll_up(3);
        app.on_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::End,
            crossterm::event::KeyModifiers::CONTROL,
        ));
        let text = buffer_text(&draw(&app));
        assert!(
            text.contains("final visible tail marker"),
            "Ctrl+End must render the latest transcript output rather than a blank screen:\n{text}"
        );
    }
}
