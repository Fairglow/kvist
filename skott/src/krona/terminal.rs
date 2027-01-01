use blad::Viewport;
use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::{
    layout::{Constraint, Layout},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Paragraph},
};
use serde_json::json;
use tui_textarea::{CursorRenderMode, TextArea};

use super::navigator::WorkspaceRequest;
use super::{Exit, Picker, Read, Thinking, Workspace, inline, presentation, tabs::viewer};
use crate::tui::{panel_top_edge, theme::Theme};

const HELP: &str = "\
# Krona · Kvist workspace

Type a request and press Enter. Ask Krona to inspect the project or to
perform a Kvist operation, for example, accept changes for stale components.
Kvist's native policy still applies. Asking for a preview never applies it.

| Key | What it does |
| --- | --- |
| F1–F11 / F12 | Switch tabs / open the tab picker |
| Ctrl+W / Ctrl+P / Ctrl+G | Close, pin, or promote the current tab |
| Ctrl+R / Ctrl+N | Refresh the current detail or show the next page |
| Ctrl+S / Ctrl+O | Save / reopen this checkout's document or observer bookmark |
| Ctrl+T | Cycle thinking visibility |
| Ctrl+V | Toggle verbose Kvist commands (arguments and YAML results) |
| PageUp / PageDown | Scroll the current view |
| Esc | Cancel the current turn or defer a preview |
| Ctrl+B | Open Bark for direct commands |
| Ctrl+Q / Ctrl+C / Ctrl+D | Quit (Ctrl+D only when the prompt is empty) |
";

impl Workspace {
    pub(super) fn new_editor() -> TextArea<'static> {
        let mut editor = TextArea::default();
        editor.set_cursor_line_style(Style::default());
        editor.set_cursor_render_mode(CursorRenderMode::Hidden);
        editor
    }

    pub(super) fn workspace_request(&mut self, request: WorkspaceRequest) {
        match request {
            WorkspaceRequest::OpenDocument { locator } => {
                self.open_read(Read::Document(locator), false)
            }
            WorkspaceRequest::Watch { component } => self.open_read(
                Read::tool("kvist.run_get", json!({"component":component})),
                true,
            ),
            WorkspaceRequest::PreviewDecision { component, plan } => self.review(component, plan),
            WorkspaceRequest::PreviewInitialization {} => self.initialize(),
            WorkspaceRequest::ToolHistory {} => self.list_tool_reads(),
            WorkspaceRequest::ToolDetail { id } => self.open_tool_read(id),
            WorkspaceRequest::TerminalCommand { arguments, command } => {
                if let Some(exit) = self.leave(Exit::TerminalCommand) {
                    self.terminal_command = Some((arguments, command));
                    self.exit = Some(exit);
                }
            }
            WorkspaceRequest::Quit {} => self.exit = self.leave(Exit::Quit),
        }
    }

    fn list_tool_reads(&mut self) {
        if self.tool_reads.is_empty() {
            self.message("The navigator has not completed a tool read");
            return;
        }
        let reads: Vec<_> = self
            .tool_reads
            .iter()
            .rev()
            .map(|read| {
                json!({
                    "read": read.id,
                    "tool": read.name,
                    "outcome": if read.available { "available" } else { "unavailable" },
                })
            })
            .collect();
        match presentation::markdown(&json!({"reads":reads})) {
            Ok(table) => {
                let body = format!(
                    "# Recent navigator reads\n\nAsk to inspect a read by its ID.\n\n{table}"
                );
                if let Some(id) = self.open("tools".into(), "Recent reads".into(), &body)
                    && let Some(tab) = self.tabs.get_mut(id)
                {
                    tab.view = viewer(&body);
                }
            }
            Err(error) => self.message(&format!("Cannot render the tool history: {error}")),
        }
    }

    fn open_tool_read(&mut self, id: Option<u64>) {
        let read = match id {
            None => self.tool_reads.back(),
            Some(id) => self.tool_reads.iter().find(|read| read.id == id),
        };
        let Some(read) = read else {
            self.message("No retained tool read matches; ask for recent reads");
            return;
        };
        let title = format!("Read {} · {}", read.id, read.name);
        let body = read.markdown.clone();
        if let Some(id) = self.open("tool".into(), title.clone(), &body)
            && let Some(tab) = self.tabs.get_mut(id)
        {
            tab.title = title;
            tab.view = viewer(&body);
        }
    }

    pub(super) fn leave(&mut self, exit: Exit) -> Option<Exit> {
        if self.applying.is_some() {
            self.message(
                "Wait for Maerg to record the action outcome; there is no automatic retry",
            );
            None
        } else {
            Some(exit)
        }
    }

    fn show_picker(&mut self) {
        self.picker = Some(Picker {
            filter: String::new(),
            selected: 0,
        });
        let selected = self
            .pick_ids()
            .iter()
            .position(|id| *id == self.tabs.focus)
            .unwrap_or_default();
        if let Some(picker) = &mut self.picker {
            picker.selected = selected;
        }
    }

    fn pick_ids(&self) -> Vec<u64> {
        let Some(picker) = &self.picker else {
            return Vec::new();
        };
        let filter = picker.filter.to_lowercase();
        self.tabs
            .contents
            .iter()
            .filter(|tab| tab.title.to_lowercase().contains(&filter))
            .map(|tab| tab.id)
            .collect()
    }

    pub(super) fn event(&mut self, event: Event) -> Option<Exit> {
        let previous = self.tabs.focus;
        let working = self.generation.is_some();
        let exit = self.handle_event(event);
        let started_turn = !working && self.generation.is_some();
        if (self.tabs.focus != previous && !started_turn) || self.picker.is_some() {
            self.disarm();
        }
        exit
    }

    fn handle_event(&mut self, event: Event) -> Option<Exit> {
        if let Event::Paste(text) = event {
            if self.picker.is_none() {
                self.disarm();
                let free = 4096usize.saturating_sub(
                    self.editor.lines().iter().map(String::len).sum::<usize>()
                        + self.editor.lines().len().saturating_sub(1),
                );
                let text: String = text
                    .chars()
                    .filter(|c| *c == '\n' || !c.is_control())
                    .collect();
                if text.len() > free {
                    self.message("Pasted input was truncated at the workspace composer limit");
                }
                self.editor
                    .insert_str(&text[..text.floor_char_boundary(free.min(text.len()))]);
            }
            return None;
        }
        let Event::Key(key) = event else {
            return None;
        };
        if key.kind == KeyEventKind::Release {
            return None;
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl {
            match key.code {
                KeyCode::Char('q' | 'c') => return self.leave(Exit::Quit),
                KeyCode::Char('d') => {
                    return if self.editor.is_empty() {
                        self.leave(Exit::Quit)
                    } else {
                        None
                    };
                }
                KeyCode::Char('b') => return self.leave(Exit::Bark),
                _ => {}
            }
        }
        if ctrl && key.code == KeyCode::Char('y') && key.kind == KeyEventKind::Press {
            self.apply();
            return None;
        }
        if self.picker.is_some() {
            self.pick_key(key);
            return None;
        }
        match key.code {
            KeyCode::F(12) => self.show_picker(),
            KeyCode::F(slot @ 1..=11) => self.tabs.by_slot(slot),
            KeyCode::Tab | KeyCode::BackTab if ctrl => self
                .tabs
                .cycle(key.code == KeyCode::BackTab || key.modifiers.contains(KeyModifiers::SHIFT)),
            KeyCode::Char(digit @ '0'..='9') if key.modifiers.contains(KeyModifiers::ALT) => {
                self.tabs
                    .by_slot(if digit == '0' { 10 } else { digit as u8 - b'0' });
            }
            KeyCode::Char('h') if ctrl => {
                self.open("help".into(), "Help".into(), HELP);
            }
            KeyCode::Char('r') if ctrl => self.refresh(false),
            KeyCode::Char('n') if ctrl => self.refresh(true),
            KeyCode::Char('s') if ctrl => self.bookmark(false),
            KeyCode::Char('o') if ctrl => self.bookmark(true),
            KeyCode::Char('w') if ctrl => {
                let id = self.tabs.focus;
                if id == 1 {
                    self.message("F1 is the fixed navigator tab");
                } else {
                    if let Some(active) = &self.reading
                        && active.tab == id
                    {
                        active.job.cancel.cancel();
                    }
                    self.views.remove(&id);
                    self.tabs.close(id);
                }
            }
            KeyCode::Char('p') if ctrl => {
                if let Some(tab) = self.tabs.get_mut(self.tabs.focus)
                    && tab.id != 1
                {
                    tab.pinned = !tab.pinned;
                }
            }
            KeyCode::Char('g') if ctrl => self.tabs.promote(),
            KeyCode::Char('t') if ctrl => {
                self.thinking = match self.thinking {
                    Thinking::Auto => Thinking::Collapsed,
                    Thinking::Collapsed => Thinking::Expanded,
                    Thinking::Expanded => Thinking::Hidden,
                    Thinking::Hidden => Thinking::Auto,
                };
                self.change = true;
            }
            KeyCode::Char('v') if ctrl && key.kind == KeyEventKind::Press => {
                self.verbose_commands = !self.verbose_commands;
                self.message(if self.verbose_commands {
                    "Verbose Kvist commands on (YAML)"
                } else {
                    "Verbose Kvist commands off"
                });
            }
            KeyCode::Esc if self.approval.is_some() || self.reviewing.is_some() => self.disarm(),
            KeyCode::Esc => {
                self.cancel();
            }
            KeyCode::Enter => {
                let input = self.editor.lines().join("\n").trim().to_owned();
                self.editor = Self::new_editor();
                if !input.is_empty() {
                    self.ask(input);
                }
            }
            KeyCode::PageUp
            | KeyCode::PageDown
            | KeyCode::Up
            | KeyCode::Down
            | KeyCode::Home
            | KeyCode::End
                if self.editor.lines().iter().all(String::is_empty) =>
            {
                if self.tabs.focus == 1 {
                    self.follow = key.code == KeyCode::End;
                }
                if let Some(tab) = self.tabs.get_mut(self.tabs.focus) {
                    let key = match key.code {
                        KeyCode::Home => KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE),
                        KeyCode::End => KeyEvent::new(KeyCode::Char('G'), KeyModifiers::NONE),
                        _ => key,
                    };
                    tab.view.handle_event(&Event::Key(key));
                }
            }
            _ if key.code != KeyCode::Esc
                && (self.editor.lines().iter().map(String::len).sum::<usize>() < 4096
                    || !matches!(key.code, KeyCode::Char(_))) =>
            {
                if self.editor.input(key) {
                    self.disarm();
                }
            }
            _ => {}
        }
        None
    }

    fn pick_key(&mut self, key: KeyEvent) {
        let ids = self.pick_ids();
        let Some(picker) = &mut self.picker else {
            return;
        };
        match key.code {
            KeyCode::Esc | KeyCode::F(12) => self.picker = None,
            KeyCode::Up => picker.selected = picker.selected.saturating_sub(1),
            KeyCode::Down => {
                picker.selected = (picker.selected + 1).min(ids.len().saturating_sub(1))
            }
            KeyCode::Enter => {
                if let Some(id) = ids.get(picker.selected) {
                    self.tabs.select(*id);
                }
                self.picker = None;
            }
            KeyCode::Backspace => {
                picker.filter.pop();
                picker.selected = 0;
            }
            KeyCode::Char(c) if !c.is_control() && picker.filter.len() < 160 => {
                picker.filter.push(c);
                picker.selected = 0;
            }
            _ => {}
        }
    }

    pub(super) fn draw(&mut self, frame: &mut ratatui::Frame<'_>) {
        let theme = Theme::default();
        let [header, main, status, prompt_edge, composer] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(self.editor.lines().len().clamp(1, 3) as u16),
        ])
        .areas(frame.area());
        frame.render_widget(Block::default().style(theme.menu_plain), frame.area());
        let width = usize::from(header.width);
        let mut row = vec![Span::styled(" Krona ", theme.title)];
        let mut used = 7;
        let mut tabs: Vec<_> = self
            .tabs
            .contents
            .iter()
            .filter_map(|tab| tab.slot.map(|slot| (slot, tab)))
            .collect();
        tabs.sort_by_key(|(slot, _)| *slot);
        let mut hidden = self.tabs.contents.len() - tabs.len();
        for (slot, tab) in tabs {
            let label = format!(
                " F{slot} {}{} ",
                short(&tab.title, 18),
                if tab.id == 1 && self.generation.is_some() {
                    "*"
                } else {
                    ""
                }
            );
            let cells = unicode_width::UnicodeWidthStr::width(label.as_str());
            if used + cells + 12 > width {
                hidden += 1;
                continue;
            }
            used += cells;
            row.push(Span::styled(
                label,
                if tab.id == self.tabs.focus {
                    theme.menu_selected
                } else {
                    Style::default()
                },
            ));
        }
        row.push(Span::raw(if hidden > 0 {
            format!(" +{hidden} F12")
        } else {
            " F12 Tabs".into()
        }));
        frame.render_widget(Line::from(row), header);
        if self.follow && self.change {
            self.update_transcript();
        }
        let viewport = Viewport {
            top: main.y,
            left: main.x,
            width: main.width,
            height: main.height,
        };
        let mut location = String::new();
        if let Some(picker) = &self.picker {
            let ids = self.pick_ids();
            let page_start = picker
                .selected
                .saturating_sub(usize::from(main.height).saturating_sub(5));
            let entries = ids
                .iter()
                .enumerate()
                .skip(page_start)
                .filter_map(|(index, id)| {
                    let tab = self.tabs.contents.iter().find(|tab| tab.id == *id)?;
                    let slot = tab
                        .slot
                        .map_or_else(|| "overflow".into(), |number| format!("F{number}"));
                    Some(format!(
                        "- {} {}: {}{}\n",
                        if picker.selected == index {
                            "**→**"
                        } else {
                            " "
                        },
                        slot,
                        inline(&tab.title),
                        if tab.pinned { " (pinned)" } else { "" }
                    ))
                })
                .collect::<String>();
            let report = format!(
                "# Tabs\n\nFilter: {} · Up/Down, Enter, Esc\n\n{entries}",
                inline(&picker.filter)
            );
            viewer(&report).render(viewport, frame.buffer_mut());
        } else if let Some(tab) = self.tabs.get_mut(self.tabs.focus) {
            tab.view.render(viewport, frame.buffer_mut());
            if tab.id == 1 && self.jump_bottom {
                tab.view.handle_event(&Event::Key(KeyEvent::new(
                    KeyCode::Char('G'),
                    KeyModifiers::NONE,
                )));
                tab.view.render(viewport, frame.buffer_mut());
                self.jump_bottom = false;
            }
            location = tab.view.location_summary();
        }
        self.approval_visible = false;
        if let Some((_, approval)) = self
            .approval
            .as_ref()
            .filter(|(tab, _)| *tab == self.tabs.focus && self.picker.is_none())
        {
            self.approval_visible =
                main.height >= 3 && usize::from(status.width) >= approval.footer().len();
            let footer = if self.approval_visible {
                approval.footer()
            } else {
                " Enlarge terminal to confirm "
            };
            frame.render_widget(
                Line::styled(
                    footer,
                    Style::default().add_modifier(Modifier::REVERSED | Modifier::BOLD),
                ),
                status,
            );
        } else {
            frame.render_widget(
                Paragraph::new(short(
                    &format!(" {} · {}  {location}", self.profile.0.name, self.status),
                    usize::from(status.width),
                ))
                .style(Style::default().fg(theme.stats)),
                status,
            );
        }
        let input = if composer.width > 2 {
            let [prompt, input] =
                Layout::horizontal([Constraint::Length(2), Constraint::Min(1)]).areas(composer);
            frame.render_widget(Line::styled("> ", theme.prompt), prompt);
            input
        } else {
            composer
        };
        frame.render_widget(&self.editor, input);
        if self.picker.is_none()
            && let Some(position) = self.editor.rendered_cursor_position()
        {
            frame.set_cursor_position(position);
        }
        let path = self
            .root
            .as_ref()
            .map_or(self.directory.as_path(), |project| project.path.as_path())
            .to_string_lossy();
        let title = short(
            &format!(" prompt · Enter send · Ctrl+H help · Ctrl+B Bark · Ctrl+Q quit · {path} "),
            usize::from(prompt_edge.width.saturating_sub(2)),
        );
        frame.render_widget(
            panel_top_edge(
                title,
                Style::default().fg(theme.dim),
                Style::default().fg(theme.panel_border),
                usize::from(prompt_edge.width),
            ),
            prompt_edge,
        );
    }

    fn update_transcript(&mut self) {
        let mut body = self
            .transcript
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join("\n\n");
        if self.thinking != Thinking::Hidden && !self.reasoning.is_empty() {
            body.push_str("\n\n**Provider reasoning**\n\n");
            if self.thinking == Thinking::Expanded
                || (self.thinking == Thinking::Auto && self.draft_answer.is_empty())
            {
                body.push_str(&blad::presentation::fenced(&self.reasoning, "text"));
            } else {
                body.push_str("Collapsed.\n");
            }
        }
        if !self.draft_answer.is_empty() {
            body.push_str("\n\n### Navigator · streaming\n\n");
            body.push_str(&self.draft_answer);
        }
        if let Some(tab) = self.tabs.get_mut(1) {
            tab.view = viewer(&body);
            self.jump_bottom = true;
        }
        self.change = false;
    }
}

fn short(text: &str, limit: usize) -> String {
    crate::error::terminal_text(text)
        .chars()
        .filter(|c| !c.is_control())
        .take(limit)
        .collect()
}
