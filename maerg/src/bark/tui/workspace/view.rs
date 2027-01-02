use std::io;

use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span, Text},
    widgets::{
        Block, Borders, Clear, List, ListItem, ListState, Paragraph, Scrollbar,
        ScrollbarOrientation, ScrollbarState,
    },
};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use super::super::render;
use super::{Overlay, Workspace};
use crate::presentation::sanitize;
use crate::skott_embedded::ActivePane;

fn centered(area: Rect) -> Rect {
    let width = area.width.saturating_sub(4).min(100);
    let height = area.height.saturating_sub(4);
    Rect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    )
}

impl Workspace {
    #[cfg(test)]
    pub(super) fn draw(&mut self, frame: &mut Frame<'_>) -> io::Result<()> {
        self.draw_in(frame, frame.area())
    }

    pub(super) fn draw_in(&mut self, frame: &mut Frame<'_>, area: Rect) -> io::Result<()> {
        let (kvist, skott) = match self.pane {
            ActivePane::Kvist => (area, Rect::ZERO),
            ActivePane::Skott => (Rect::ZERO, area),
            ActivePane::Both => {
                let columns = [Constraint::Percentage(50), Constraint::Percentage(50)];
                let panes = if area.width >= 83 {
                    Layout::horizontal(columns).split(area)
                } else {
                    Layout::vertical(columns).split(area)
                };
                (panes[0], panes[1])
            }
        };
        self.skott_area = skott;
        self.history_area = Rect::ZERO;
        if !kvist.is_empty() {
            self.draw_kvist(frame, kvist)?;
        }
        if !skott.is_empty() {
            let cursor = self.overlay.is_none() && self.skott_focused();
            if self.task_skott.shown {
                self.task_skott.draw(frame, skott, cursor, None);
            } else {
                let app = self.free_app();
                if app.width != skott.width || app.height != skott.height {
                    app.resize(skott.width, skott.height);
                }
                skott::tui::render_in(frame, app, skott, cursor);
            }
        }
        self.draw_overlay(frame, area)
    }

    pub(super) fn draw_kvist(&mut self, frame: &mut Frame<'_>, area: Rect) -> io::Result<()> {
        let (base, accent) = super::super::render::chrome(self.theme);
        let raised = render::panel(self.theme);
        let selected = render::selection(self.theme);
        let border = render::border(self.theme);
        frame.render_widget(Block::default().style(base), area);
        let parts = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(3),
        ])
        .split(area);
        let task_progress = self
            .task_progress
            .as_ref()
            .and_then(super::RunProgress::current);
        let heading = if let Some(progress) = task_progress {
            let completion = progress.state.as_ref().map_or_else(
                |_| "progress unavailable".into(),
                |state| {
                    let percent = (state.completed * 100)
                        .checked_div(state.total)
                        .unwrap_or(0);
                    format!("{}/{} complete ({percent}%)", state.completed, state.total)
                },
            );
            format!(" Kvist | {} | {completion}", progress.component)
        } else {
            format!(
                " Kvist | {} | {} | {}",
                self.focus().as_deref().unwrap_or("(project)"),
                self.state_label,
                self.progress
            )
        };
        frame.render_widget(
            Paragraph::new(sanitize(&heading))
                .style(raised.fg(accent).add_modifier(Modifier::BOLD)),
            parts[0],
        );
        let run = self
            .running
            .as_ref()
            .map(|run| format!(" | RUNNING {}s", run.started.elapsed().as_secs()))
            .unwrap_or_default();
        let mut stats = if let Some(progress) = task_progress {
            match &progress.state {
                Ok(state) => match &state.active {
                    Some((position, id)) => format!(" Task {position}/{}: {id}{run}", state.total),
                    None => format!(" No active task{run}"),
                },
                Err(error) => format!(" Task progress unavailable: {error}"),
            }
        } else {
            format!(
                " {} | {} | sandbox: {} | model: {} | locks: {} live / {} stale{}",
                self.state.branch().unwrap_or("no-vcs"),
                self.decision_announcement(),
                self.status.sandbox_backend,
                self.status.default_model,
                self.status.live_locks,
                self.status.stale_locks,
                run,
            )
        };
        if let Some(progress) = &self.task_progress {
            let count = progress
                .awaiting_decisions()
                .map_or_else(|| "unavailable".into(), |count| count.to_string());
            stats = format!(" Tasks awaiting decisions: {count} |{}", stats);
        }
        frame.render_widget(
            Paragraph::new(sanitize(&stats)).style(raised.patch(render::secondary(self.theme))),
            parts[1],
        );
        let body = parts[2];
        let width = body.width.saturating_sub(2).max(1);
        if width != self.width {
            self.width = width;
            self.dirty = true;
        }
        self.render_kvist_body(frame, body, base, border, accent)?;
        let footer = parts[3];
        let answering = self.accepting_answers();
        let editor = if answering {
            &self.input
        } else {
            self.parked_input.as_ref().unwrap_or(&self.input)
        };
        let label = if answering { "answer> " } else { "> " };
        let input = Block::default()
            .borders(Borders::TOP)
            .title(" Command ")
            .style(raised)
            .border_style(border);
        let input_area = input.inner(footer);
        frame.render_widget(input, footer);
        let display = if answering && self.mask_answers {
            "*".repeat(editor.text[..editor.cursor].graphemes(true).count())
        } else {
            editor.text.replace(['\n', '\r', '\t'], " ")
        };
        let cursor = if answering && self.mask_answers {
            display.len()
        } else {
            editor.cursor
        };
        let available = usize::from(input_area.width)
            .saturating_sub(label.len())
            .max(1);
        let mut start = cursor;
        let mut columns = 0;
        for (index, grapheme) in display[..cursor].grapheme_indices(true).rev() {
            let width = grapheme.width();
            if columns + width >= available {
                break;
            }
            start = index;
            columns += width;
        }
        let text = format!("{label}{}", &display[start..]);
        frame.render_widget(
            Paragraph::new(sanitize(&text)).style(raised),
            Rect {
                height: 1,
                ..input_area
            },
        );
        if self.overlay.is_none()
            && (self.embedded || !self.skott_focused())
            && !input_area.is_empty()
        {
            frame.set_cursor_position((
                input_area
                    .x
                    .saturating_add((label.len() + columns) as u16)
                    .min(area.right().saturating_sub(1)),
                input_area.y.min(area.bottom().saturating_sub(1)),
            ));
        }
        let hints = if self.notice.is_empty() {
            super::bindings::footer()
        } else {
            self.notice.clone()
        };
        frame.render_widget(
            Paragraph::new(sanitize(&hints)).style(raised.patch(render::secondary(self.theme))),
            Rect {
                y: input_area.y.saturating_add(1),
                height: 1,
                ..input_area
            },
        );
        if !self.candidates.is_empty() && self.overlay.is_none() {
            let height = (self.candidates.len().min(8) as u16 + 2).min(body.height);
            let popup = Rect {
                x: body.x,
                y: body.bottom().saturating_sub(height),
                width: body.width.min(100),
                height,
            };
            frame.render_widget(Clear, popup);
            let list = List::new(self.candidates.iter().map(|candidate| {
                ListItem::new(Line::from(vec![
                    Span::styled(sanitize(&candidate.value), Style::default().fg(accent)),
                    Span::raw(format!(
                        "  {}",
                        sanitize(candidate.description.as_deref().unwrap_or(""))
                    )),
                ]))
            }))
            .block(
                Block::bordered().title(" Completion: Tab / arrows; Enter selects; Esc dismisses "),
            )
            .style(raised)
            .highlight_style(selected);
            let mut state = ListState::default().with_selected(Some(self.candidate));
            frame.render_stateful_widget(list, popup, &mut state);
        }
        Ok(())
    }

    pub(super) fn draw_overlay(&mut self, frame: &mut Frame<'_>, area: Rect) -> io::Result<()> {
        let raised = render::panel(self.theme);
        let selected = render::selection(self.theme);
        let border = render::border(self.theme);
        if let Some(overlay) = &mut self.overlay {
            let popup = centered(area);
            frame.render_widget(Clear, popup);
            match overlay {
                Overlay::Menu(menu) => {
                    let block = Block::bordered()
                        .title(format!(" {} ", sanitize(&menu.title)))
                        .title_bottom(" arrows / Enter | Esc back | Shift+F1 help ")
                        .border_style(border)
                        .style(raised);
                    let mut inner = block.inner(popup);
                    frame.render_widget(block, popup);
                    let visible = menu.visible();
                    if menu.page.searchable() && inner.height > 0 {
                        frame.render_widget(
                            Paragraph::new(format!(
                                "Filter: {}  ({} matches)",
                                sanitize(&menu.query),
                                visible.len()
                            ))
                            .style(raised),
                            Rect { height: 1, ..inner },
                        );
                        inner.y = inner.y.saturating_add(1);
                        inner.height = inner.height.saturating_sub(1);
                    }
                    let height = usize::from(inner.height);
                    let start = menu.selected.saturating_add(1).saturating_sub(height);
                    let end = (start + height).min(visible.len());
                    let list = List::new(visible[start.min(end)..end].iter().map(|&index| {
                        let entry = &menu.choices[index];
                        ListItem::new(format!(
                            "{}{}",
                            if entry.current { "[current] " } else { "" },
                            sanitize(&entry.label)
                        ))
                    }))
                    .style(raised)
                    .highlight_style(selected);
                    let mut state = ListState::default().with_selected(
                        (!visible.is_empty()).then_some(menu.selected.saturating_sub(start)),
                    );
                    frame.render_stateful_widget(list, inner, &mut state);
                    if visible.is_empty() {
                        frame.render_widget(
                            Paragraph::new("No matching entries").style(raised),
                            inner,
                        );
                    }
                }
                Overlay::Confirm { prompt, scroll, .. } => {
                    *scroll = document(
                        frame,
                        popup,
                        "Confirm: y / n / Esc",
                        &format!("{prompt}\n\n**y:** proceed. **n / Esc:** cancel."),
                        *scroll,
                        self.theme,
                        self.preference,
                    )?;
                }
                Overlay::RunPolicy {
                    prompt,
                    approval,
                    scroll,
                    ..
                } => {
                    *scroll = document(
                        frame,
                        popup,
                        "Confirm: y / n / Esc",
                        &format!("{prompt}\n\n{}", approval.question()),
                        *scroll,
                        self.theme,
                        self.preference,
                    )?;
                }
                Overlay::Quit => {
                    frame.render_widget(
                        Paragraph::new("A command is running. Cancel it and quit?\n\nTask effects are not rolled back; review/recovery may be required.\n\ny: cancel and quit     n / Esc: keep running")
                            .block(Block::bordered().title(" Quit workspace ").border_style(border))
                            .style(raised).wrap(ratatui::widgets::Wrap { trim: false }), popup
                    );
                }
                Overlay::Help { scroll } => {
                    *scroll = document(
                        frame,
                        popup,
                        "Keyboard help",
                        &super::actions::view_help(),
                        *scroll,
                        self.theme,
                        self.preference,
                    )?;
                }
                Overlay::Details {
                    title,
                    markdown,
                    scroll,
                } => {
                    *scroll = document(
                        frame,
                        popup,
                        title,
                        markdown,
                        *scroll,
                        self.theme,
                        self.preference,
                    )?;
                }
            }
        }
        Ok(())
    }

    /// Renders the scrollable, disk-persisted command transcript.
    fn render_kvist_body(
        &mut self,
        frame: &mut Frame<'_>,
        body: Rect,
        base: Style,
        border: Style,
        accent: Color,
    ) -> io::Result<()> {
        let title = format!(
            " Transcript {}/{} | {}{} ",
            self.segment + 1,
            self.transcript.latest() + 1,
            if self.follow { "following" } else { "paused" },
            if self.last_failed {
                " | last command failed"
            } else {
                ""
            },
        );
        let panel = Block::default()
            .borders(Borders::TOP)
            .title(title)
            .border_style(border)
            .style(base);
        let mut inner = panel.inner(body);
        inner.width = inner.width.saturating_sub(1);
        frame.render_widget(panel, body);
        self.viewport = usize::from(inner.height).max(1);
        let bottom = self.rendered.lines.len().saturating_sub(self.viewport);
        if self.follow {
            self.scroll = bottom;
        } else {
            self.scroll = self.scroll.min(bottom);
        }
        let end = (self.scroll + self.viewport).min(self.rendered.lines.len());
        let lines = self
            .rendered
            .lines
            .get(self.scroll..end)
            .unwrap_or_default()
            .to_vec();
        frame.render_widget(
            Paragraph::new(Text::from(lines))
                .style(base)
                .scroll((0, self.horizontal)),
            inner,
        );
        self.history_area = body;
        let segments = self.transcript.latest() as f64 + 1.0;
        let lines = self.rendered.lines.len().max(self.viewport) as f64;
        let position = (self.segment as f64 + self.scroll as f64 / lines) / segments;
        let visible = self.viewport as f64 / lines / segments;
        let mut scrollbar = ScrollbarState::new(65_536)
            .position((position * 65_536.0) as usize)
            .viewport_content_length((visible * 65_536.0).max(1.0) as usize);
        frame.render_stateful_widget(
            Scrollbar::new(ScrollbarOrientation::VerticalRight)
                .begin_symbol(None)
                .end_symbol(None)
                .thumb_style(Style::default().fg(accent))
                .track_style(border),
            body,
            &mut scrollbar,
        );
        Ok(())
    }
}

fn document(
    frame: &mut Frame<'_>,
    area: Rect,
    title: &str,
    source: &str,
    scroll: usize,
    theme: crate::bark::Theme,
    preference: crate::bark::response::OutputPreference,
) -> io::Result<usize> {
    let style = render::panel(theme);
    let block = Block::bordered()
        .title(format!(
            " {} | arrows / PgUp / PgDn | Esc back ",
            sanitize(title)
        ))
        .border_style(render::border(theme))
        .style(style);
    let inner = block.inner(area);
    let text = render::markdown(source, inner.width, theme, preference)?;
    let start = scroll.min(text.lines.len().saturating_sub(usize::from(inner.height)));
    let end = (start + usize::from(inner.height)).min(text.lines.len());
    frame.render_widget(block, area);
    frame.render_widget(
        Paragraph::new(Text::from(text.lines[start..end].to_vec())).style(style),
        inner,
    );
    Ok(start)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};

    #[test]
    fn split_keeps_live_and_final_model_details_in_skott() {
        use serde_json::json;
        use std::io::Write;

        let dir = tempfile::tempdir().unwrap();
        let mut workspace = Workspace::new(dir.path()).unwrap();
        let feed = crate::workspace_feed::Reader::new().unwrap();
        let mut writer = std::fs::File::options()
            .append(true)
            .open(feed.path())
            .unwrap();
        workspace.task_skott.shown = true;
        workspace.task_skott.feed = Some(feed);
        workspace.select_pane(ActivePane::Both);
        let mut send = |events: &[serde_json::Value]| {
            for event in events {
                writeln!(writer, "{event}").unwrap();
            }
        };
        send(&[
            json!({"type":"workspace_task_start","data":{"component":".","task":"test-task"}}),
            json!({"type":"workspace_turn","data":1}),
            json!({"type":"model_request","data":{"model":"fixture","estimated_input_tokens":9,"reasoning_effort":"xhigh"}}),
            json!({"type":"reasoning","data":"Only in Skott.\n\n"}),
            json!({"type":"text","data":"Visible model answer.\n\n"}),
            json!({"type":"workspace_tool_call","data":{"name":"read_file","description":"read_file src/lib.rs (lines 2–5)"}}),
            json!({"type":"workspace_tool_call","data":{"name":"edit_file","description":"edit_file tests/example.rs"}}),
            json!({"type":"tool_dispatch","data":{"name":"read_file","call_id":"read"}}),
            json!({"type":"tool_result","data":{"name":"edit_file","not_executed":true}}),
            json!({"type":"model_result","data":{
                "usage":{"input_tokens":10,"output_tokens":5,"total_tokens":15},
                "timings":{"generation_seconds":0.5},
                "performance":"llama-server: prefill 0.250s (4 tok, 16.0 tok/s)"
            }}),
            json!({"type":"context_compaction","data":{"notice":"Context compaction 1: local preparation 0.001s."}}),
        ]);
        let mut terminal = Terminal::new(TestBackend::new(200, 30)).unwrap();
        let mut capture = |workspace: &mut Workspace| {
            workspace.pump_task_view().unwrap();
            workspace.rendered = workspace.render_transcript().unwrap();
            terminal
                .draw(|frame| workspace.draw(frame).unwrap())
                .unwrap();
            let buffer = terminal.backend().buffer();
            let pane = |start, end| {
                buffer
                    .content()
                    .as_chunks::<200>()
                    .0
                    .iter()
                    .flat_map(|row| row[start..end].iter().map(|cell| cell.symbol()))
                    .collect::<String>()
            };
            (pane(0, 100), pane(100, 200))
        };
        let (bark, first) = capture(&mut workspace);
        assert!(first.contains("Turn 1 | 1 attempts"));
        assert!(first.contains("thinking: xhigh"), "{first}");
        for detail in ["Turn 1", "tool output", "Visible model answer", "prefill"] {
            assert!(!bark.contains(detail), "agent detail in Bark: {bark}");
        }
        workspace
            .skott_key(crossterm::event::KeyCode::BackTab.into())
            .unwrap();
        assert!(capture(&mut workspace).1.contains("thinking: xhigh"));
        assert!(first.contains("Visible model answer."));
        // Under AutoCompact a result arrival transiently collapses every
        // reasoning and tool-input run behind its placeholder so focus stays
        // on the result, without forcing the user's per-class choice: the
        // override is untouched, and the next user presentation change or new
        // content of the class reopens the run. The result stays open and
        // everything remains display-only over the logged rows.
        assert!(
            !first.contains("read_file src/lib.rs"),
            "tool input collapses on the result arrival: {first}"
        );
        assert!(
            !first.contains("edit_file tests/example.rs"),
            "tool input collapses on the result arrival: {first}"
        );
        assert!(
            first.contains("tool output hidden"),
            "tool input collapses behind its placeholder: {first}"
        );
        assert!(first.contains("edit_file (not executed) failed"));
        assert!(first.contains("llama-server: prefill 0.250s (4 tok, 16.0 tok/s)"));
        assert!(first.contains("Context compaction 1: local preparation 0.001s."));
        assert!(first.contains("prompt · Enter send"));
        assert_eq!(
            workspace
                .task_skott
                .app
                .stats
                .unwrap()
                .generation_tokens_per_sec,
            Some(10.0)
        );
        send(&[
            json!({"type":"tool_recovery","data":{
                "notice":"Repeated read; Kvist is continuing the task.",
                "feedback":"Private recovery prompt."
            }}),
            json!({"type":"tool_recovery","data":{"notice":null,"feedback":"Another private prompt."}}),
            json!({"type":"workspace_turn","data":2}),
            json!({"type":"model_request","data":{"model":"fixture","estimated_input_tokens":18,"reasoning_effort":"none"}}),
        ]);
        let (bark, second) = capture(&mut workspace);
        assert!(second.contains("Turn 2 | 2 attempts"));
        assert!(second.contains("thinking: none"), "{second}");
        assert!(second.contains("Repeated read; Kvist is continuing the task."));
        assert!(!second.contains("private prompt") && !second.contains("Private recovery prompt"));
        assert!(!second.contains("Turn 1"));
        assert!(!bark.contains("2 attempts") && !bark.contains("Repeated read;"));
        send(&[
            json!({"type":"model_result","data":{"usage":{"input_tokens":18,"output_tokens":2,"total_tokens":20}}}),
            json!({"type":"workspace_task_end","data":{"elapsed":2.5}}),
        ]);
        let (bark, done) = capture(&mut workspace);
        assert!(!done.contains("Turn 2"));
        assert!(
            done.contains("2 turns | 2 attempts | 2 tools | 28 in / 7 out | 2.5s"),
            "{done}"
        );
        assert!(!bark.contains("Task statistics"));
        assert!(!workspace.source.contains("Task statistics"));
        assert!(!workspace.source.contains("Visible model answer."));
        assert!(!workspace.source.contains("Repeated read;"));
        send(&[json!({"type":"workspace_task_start","data":{"component":".","task":"next-task"}})]);
        let (_, next) = capture(&mut workspace);
        assert!(next.contains("thinking: unknown"));
        assert!(!next.contains("thinking: none"));
    }

    #[test]
    fn long_confirmations_can_scroll_to_all_source_and_consumer_warnings() {
        let dir = tempfile::tempdir().unwrap();
        let mut workspace = Workspace::new(dir.path()).unwrap();
        workspace.overlay = Some(super::super::Overlay::Confirm {
            prompt: format!(
                "Remove model?\n\n{}\nUnknown consumers.",
                "Source details continue here.\n".repeat(40)
            ),
            arguments: vec![],
            scroll: 0,
        });
        let mut terminal = Terminal::new(TestBackend::new(40, 12)).unwrap();
        let mut capture = |workspace: &mut Workspace| {
            terminal
                .draw(|frame| workspace.draw(frame).unwrap())
                .unwrap();
            terminal
                .backend()
                .buffer()
                .content()
                .iter()
                .map(|cell| cell.symbol())
                .collect::<String>()
        };
        assert!(!capture(&mut workspace).contains("Unknown consumers."));
        workspace
            .overlay_key(crossterm::event::KeyCode::End.into())
            .unwrap();
        assert!(capture(&mut workspace).contains("Unknown consumers."));
        let Some(super::super::Overlay::Confirm { scroll: bottom, .. }) = &workspace.overlay else {
            panic!("expected confirmation");
        };
        let bottom = *bottom;
        assert!(bottom > 0 && bottom < usize::MAX);
        workspace
            .overlay_key(crossterm::event::KeyCode::Up.into())
            .unwrap();
        let Some(super::super::Overlay::Confirm { scroll, .. }) = &workspace.overlay else {
            panic!("expected confirmation");
        };
        assert_eq!(*scroll, bottom - 1);
    }

    #[test]
    fn nested_settings_back_restores_parent_cursor_and_command_draft() {
        let dir = tempfile::tempdir().unwrap();
        let mut workspace = Workspace::new(dir.path()).unwrap();
        workspace.input.set("status --format json");
        workspace
            .open_menu(super::super::menus::Page::Root)
            .unwrap();
        for _ in 0..3 {
            workspace
                .overlay_key(crossterm::event::KeyCode::Down.into())
                .unwrap();
        }
        workspace
            .overlay_key(crossterm::event::KeyCode::Enter.into())
            .unwrap();
        workspace
            .overlay_key(crossterm::event::KeyCode::Esc.into())
            .unwrap();
        let Some(super::super::Overlay::Menu(menu)) = &workspace.overlay else {
            panic!("expected parent menu");
        };
        assert_eq!(menu.selected, 3);
        assert_eq!(workspace.input.text, "status --format json");
    }

    #[test]
    fn theme_picker_preselects_current_value() {
        let dir = tempfile::tempdir().unwrap();
        let mut workspace = Workspace::new(dir.path()).unwrap();
        workspace.set_theme("light").unwrap();
        workspace
            .open_menu(super::super::menus::Page::Theme)
            .unwrap();
        let Some(super::super::Overlay::Menu(menu)) = &workspace.overlay else {
            panic!("expected theme picker");
        };
        assert_eq!(menu.choices[menu.selected].label, "light");
        assert!(menu.choices[menu.selected].current);
    }

    #[test]
    fn layout_has_status_transcript_scrollbar_and_command_footer() {
        let dir = tempfile::tempdir().unwrap();
        let mut workspace = Workspace::new(dir.path()).unwrap();
        workspace.notice.clear();
        workspace.source = "# Rendered heading\n\n**Markdown** transcript.\n".into();
        workspace.rendered = super::super::super::render::markdown(
            &workspace.source,
            77,
            crate::bark::Theme::dark(),
            workspace.preference,
        )
        .unwrap();
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        terminal
            .draw(|frame| workspace.draw(frame).unwrap())
            .unwrap();
        let buffer = terminal.backend().buffer();
        let text = (0..24)
            .map(|row| {
                (0..80)
                    .map(|column| buffer[(column, row)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        for expected in [
            "Kvist",
            "(project)",
            "sandbox:",
            "model:",
            "Transcript",
            "Rendered heading",
            "Command",
            "F1 help",
        ] {
            assert!(text.contains(expected), "{expected}: {text}");
        }
        assert!(!text.contains("**Markdown**"));
    }

    #[test]
    fn history_seek_spans_all_segments_and_focus_reopens_private_history() {
        let dir = tempfile::tempdir().unwrap();
        crate::init::initialize(dir.path()).unwrap();
        let mut workspace = Workspace::new(dir.path()).unwrap();
        workspace.append(&"first\n\n".repeat(160_000)).unwrap();
        let last = workspace.transcript.latest();
        assert!(last > 0);
        workspace.seek_history(0, 100).unwrap();
        assert_eq!(workspace.segment, 0);
        workspace.seek_history(100, 100).unwrap();
        assert_eq!(workspace.segment, last);
        workspace.change_focus(Some(".".into())).unwrap();
        workspace.append("# Component only\n").unwrap();
        workspace.history = vec!["status".into()];
        workspace
            .transcript
            .save_history(&workspace.history)
            .unwrap();
        workspace.change_focus(None).unwrap();
        assert!(!workspace.source.contains("# Component only"));
        workspace.change_focus(Some(".".into())).unwrap();
        assert!(workspace.source.contains("# Component only"));
        assert_eq!(workspace.history, ["status"]);
    }

    #[test]
    fn skott_view_tracks_terminal_resizes_split_panes_and_mouse_scroll() {
        let dir = tempfile::tempdir().unwrap();
        let mut workspace = Workspace::new(dir.path()).unwrap();
        let (mut embedded, _prompts) = crate::skott_embedded::tests::start_stubbed();
        // A long agent transcript: streamed answer paragraphs are retained
        // as Markdown blocks with their source, so a narrower pane must
        // re-wrap them into more rows.
        let paragraph = "the agent is working through a long sequence of steps that the \
        user wants to review while the model is generating output for the task at \
        hand and every one of these lines needs to stay readable when the user \
        scrolls through the transcript later in the session and compares the \
        reasoning against the result";
        for i in 0..12 {
            embedded
                .app_mut()
                .push_event(skott::session::Event::Text(format!(
                    "Paragraph {i}: {paragraph}\n\n"
                )));
        }
        workspace.skott = Some(embedded);
        workspace.select_pane(ActivePane::Skott);

        let mut terminal = Terminal::new(TestBackend::new(200, 30)).unwrap();
        terminal
            .draw(|frame| workspace.draw(frame).unwrap())
            .unwrap();
        assert_eq!(workspace.skott_app().width, 200);
        assert_eq!(workspace.skott_app().height, 30);

        // Mouse wheel on the Skott view scrolls the Skott transcript, not the
        // Kvist transcript: scrolling back unpins auto-follow, and the Kvist
        // scroll offset is left untouched.
        let kvist_scroll = workspace.scroll;
        let lines = workspace.skott.as_ref().unwrap().app.lines.len();
        let skott_bottom = workspace.skott_app().scroll;
        workspace.mouse_scroll(true, true).unwrap();
        assert_eq!(
            workspace.scroll, kvist_scroll,
            "Kvist transcript must not move"
        );
        assert_eq!(workspace.skott_app().scroll, skott_bottom - 3);
        workspace.mouse_scroll(false, true).unwrap();
        assert_eq!(workspace.skott_app().scroll, skott_bottom);

        // A narrower terminal re-wraps both transcripts: the Skott app reflows
        // its rows at the new pane width, and the Kvist width tracks the pane.
        let narrow = TestBackend::new(100, 30);
        let mut terminal = Terminal::new(narrow).unwrap();
        terminal
            .draw(|frame| workspace.draw(frame).unwrap())
            .unwrap();
        assert_eq!(workspace.skott_app().width, 100);
        assert!(
            workspace.skott.as_ref().unwrap().app.lines.len() > lines,
            "the Skott transcript must re-wrap at the narrower pane"
        );

        // The side-by-side split shrinks both panes again: the Skott app
        // re-wraps at the half-width pane, and the Kvist transcript follows.
        workspace.select_pane(ActivePane::Both);
        terminal
            .draw(|frame| workspace.draw(frame).unwrap())
            .unwrap();
        assert_eq!(workspace.skott_app().width, 50);
        assert_eq!(workspace.width, 48);

        let mut terminal = Terminal::new(TestBackend::new(72, 32)).unwrap();
        terminal
            .draw(|frame| workspace.draw(frame).unwrap())
            .unwrap();
        assert_eq!(workspace.skott_area, Rect::new(0, 16, 72, 16));
        assert_eq!(workspace.width, 70);
    }

    #[test]
    fn settings_expose_choices_and_failed_theme_changes_leave_preference_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let mut workspace = Workspace::new(dir.path()).unwrap();
        workspace
            .open_menu(super::super::menus::Page::Root)
            .unwrap();
        let Some(super::super::Overlay::Menu(menu)) = &workspace.overlay else {
            panic!("expected settings menu");
        };
        // 8 base entries (including "Output format") + the
        // "Run one task only" entry (idle) + Quit.
        assert_eq!(menu.choices.len(), 10);
        assert!(
            menu.choices
                .iter()
                .any(|entry| entry.label.starts_with("Output format"))
        );
        assert!(menu.choices.iter().any(|entry| entry.label == "Quit"));
        assert!(
            menu.choices
                .iter()
                .any(|entry| entry.label.starts_with("Run one task only"))
        );
        workspace.set_theme("light").unwrap();
        assert_eq!(workspace.theme.name(), "light");
        let saved = std::fs::read_to_string(dir.path().join(".kvist/theme")).unwrap();
        assert!(
            workspace
                .set_theme("/does-not-exist/kvist-theme.toml")
                .is_err()
        );
        assert_eq!(workspace.theme.name(), "light");
        assert_eq!(
            std::fs::read_to_string(dir.path().join(".kvist/theme")).unwrap(),
            saved
        );
    }
}
