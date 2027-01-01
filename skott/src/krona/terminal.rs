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
use super::{
    Exit, NativeView, Picker, Read, Thinking, Workspace, inline, presentation, tabs::viewer,
};
use crate::tui::{panel_top_edge, theme::Theme};

const HELP: &str = "\
# Krona · Kvist workspace

Type a request and press Enter. Ask Krona to inspect the project or to
perform a Kvist operation, for example, accept changes for stale components.
Kvist's native policy still applies. Asking for a preview never applies it.

| Key | What it does |
| --- | --- |
| F1–F11 / F12 | Switch tabs / find tabs or open a document |
| Ctrl+Tab / Alt+1…0 | Cycle tabs / select a slot |
| Ctrl+W / Ctrl+P / Ctrl+G | Close, pin, or promote the current tab |
| Ctrl+R / Ctrl+N | Refresh the current detail or show the next page |
| Ctrl+S / Ctrl+O | Save / reopen this checkout's document or observer bookmark |
| PageUp / PageDown | Scroll the current view |
| Esc | Cancel the current turn or defer a preview |
| Ctrl+B | Focus Bark for commands, task progress, and exact results |
| Ctrl+K | Open the separate free-form Skott session |
| Ctrl+X | Stop the current Bark handoff and its remaining work |
| / or ? | Find text in the focused document |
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
                self.open_local_document(&locator, false);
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
                if let Some(id) = self.open("tools".into(), "Skott · Navigator reads".into(), &body)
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
        let title = format!("Skott · Read {} · {}", read.id, read.name);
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
            document: false,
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
        let mut ids: Vec<_> = self
            .tabs
            .contents
            .iter()
            .filter(|tab| tab.title.to_lowercase().contains(&filter))
            .map(|tab| tab.id)
            .collect();
        if self.native.is_some() && "open document".contains(&filter) {
            ids.push(0);
        }
        ids
    }

    fn native_view(&self) -> Option<NativeView> {
        self.tabs
            .contents
            .iter()
            .find(|tab| tab.id == self.tabs.focus)
            .and_then(|tab| match tab.key.as_str() {
                "native:bark" => Some(NativeView::Bark),
                "native:skott" => Some(NativeView::Skott),
                key => key
                    .strip_prefix("native:command-agent:")
                    .and_then(|id| id.parse().ok())
                    .map(NativeView::CommandAgent),
            })
    }

    fn navigator_focused(&self) -> bool {
        self.tabs
            .contents
            .iter()
            .any(|tab| tab.id == self.tabs.focus && tab.key == "native:navigator")
    }

    fn send_native(&mut self, view: NativeView, event: Event) -> Option<Exit> {
        let result = self.native.as_mut()?.event(view, event);
        match result {
            Ok(true) => self.leave(Exit::TerminalCommand),
            Ok(false) => None,
            Err(error) => {
                self.message(&format!("Native view input: {error}"));
                None
            }
        }
    }

    pub(super) fn event(&mut self, event: Event) -> Option<Exit> {
        let previous = self.tabs.focus;
        let working = self.generation.is_some();
        let exit = self.handle_event(event);
        let started_turn = !working && self.generation.is_some();
        if (self.tabs.focus != previous && !started_turn) || self.picker.is_some() {
            let pending_request = self.allow_workspace_request;
            self.disarm();
            if self.native.is_some() && self.generation.is_some() {
                self.allow_workspace_request = pending_request;
            }
        }
        exit
    }

    fn handle_event(&mut self, event: Event) -> Option<Exit> {
        if let Event::Paste(text) = event {
            self.disarm();
            if let Some(picker) = &mut self.picker {
                let free = (if picker.document { 1024usize } else { 160 })
                    .saturating_sub(picker.filter.len());
                let text = text.chars().filter(|c| !c.is_control()).collect::<String>();
                picker
                    .filter
                    .push_str(&text[..text.floor_char_boundary(free.min(text.len()))]);
                picker.selected = 0;
                return None;
            }
            if self.picker.is_none()
                && let Some(view) = self.native_view()
            {
                return self.send_native(view, Event::Paste(text));
            }
            if self.picker.is_none() && self.tabs.focus == 1 {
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
        if let Event::Mouse(_) = event
            && self.picker.is_none()
        {
            if self.navigator_focused()
                && let Event::Mouse(mouse) = event
                && matches!(
                    mouse.kind,
                    crossterm::event::MouseEventKind::ScrollUp
                        | crossterm::event::MouseEventKind::ScrollDown
                )
                && let Some(app) = &mut self.navigator_view
            {
                app.observer_scroll(mouse.kind == crossterm::event::MouseEventKind::ScrollUp);
                return None;
            }
            if let Some(view) = self.native_view() {
                return self.send_native(view, event);
            }
            if let Some(tab) = self.tabs.get_mut(self.tabs.focus) {
                tab.view.handle_event(&event);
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
                KeyCode::Char('q') => return self.leave(Exit::Quit),
                KeyCode::Char('c') if self.native_view().is_none() => {
                    return self.leave(Exit::Quit);
                }
                KeyCode::Char('d') if self.tabs.focus == 1 => {
                    return if self.editor.is_empty() {
                        self.leave(Exit::Quit)
                    } else {
                        None
                    };
                }
                KeyCode::Char('b') => {
                    if self.native.is_none() {
                        return self.leave(Exit::Bark);
                    }
                    self.picker = None;
                    self.open("native:bark".into(), "Bark".into(), "");
                    return None;
                }
                KeyCode::Char('k') if self.native.is_some() => {
                    self.picker = None;
                    self.open("native:skott".into(), "Skott".into(), "");
                    return None;
                }
                KeyCode::Char('x') if let Some(host) = &mut self.native => {
                    match host.stop() {
                        Ok(true) => self.message("Bark will stop the remaining handoff work."),
                        Ok(false) => self.message("There is no active Bark handoff to stop."),
                        Err(error) => self.message(&format!("Cannot stop Bark handoff: {error}")),
                    }
                    return None;
                }
                _ => {}
            }
        }
        if ctrl && key.code == KeyCode::Char('y') && key.kind == KeyEventKind::Press {
            self.apply();
            return None;
        }
        let direct_navigation = matches!(key.code, KeyCode::F(1..=11))
            || (ctrl && matches!(key.code, KeyCode::Tab | KeyCode::BackTab))
            || (key.modifiers.contains(KeyModifiers::ALT)
                && matches!(key.code, KeyCode::Char('0'..='9')));
        if self.picker.is_some() && !direct_navigation {
            self.pick_key(key);
            return None;
        }
        if direct_navigation {
            self.picker = None;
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
            KeyCode::Char('n') if ctrl && self.native_view().is_none() => self.refresh(true),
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
                    self.local_documents.remove(&id);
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
            KeyCode::Char('t') if ctrl && self.native.is_none() => {
                self.thinking = match self.thinking {
                    Thinking::Auto => Thinking::Collapsed,
                    Thinking::Collapsed => Thinking::Expanded,
                    Thinking::Expanded => Thinking::Hidden,
                    Thinking::Hidden => Thinking::Auto,
                };
                self.change = true;
            }
            KeyCode::Char('v')
                if ctrl && key.kind == KeyEventKind::Press && self.native.is_none() =>
            {
                self.verbose_commands = !self.verbose_commands;
                self.message(if self.verbose_commands {
                    "Verbose Kvist commands on (YAML)"
                } else {
                    "Verbose Kvist commands off"
                });
            }
            _ if self.native_view().is_some() => {
                if let Some(view) = self.native_view() {
                    return self.send_native(view, Event::Key(key));
                }
            }
            _ if self.navigator_focused() => {
                if let Some(app) = &mut self.navigator_view {
                    app.observer_key(key);
                }
            }
            _ if self.tabs.focus != 1 && self.native.is_some() => {
                if let Some(tab) = self.tabs.get_mut(self.tabs.focus) {
                    tab.view.handle_event(&Event::Key(key));
                }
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
        if picker.document {
            match key.code {
                KeyCode::Enter => {
                    let locator = picker.filter.trim().to_owned();
                    self.picker = None;
                    if !locator.is_empty() {
                        self.open_local_document(&locator, false);
                    }
                }
                KeyCode::Esc | KeyCode::F(12) => self.picker = None,
                KeyCode::Backspace => {
                    picker.filter.pop();
                }
                KeyCode::Char(ch) if !ch.is_control() && picker.filter.len() < 1024 => {
                    picker.filter.push(ch);
                }
                _ => {}
            }
            return;
        }
        match key.code {
            KeyCode::Esc | KeyCode::F(12) => self.picker = None,
            KeyCode::Up => picker.selected = picker.selected.saturating_sub(1),
            KeyCode::Down => {
                picker.selected = (picker.selected + 1).min(ids.len().saturating_sub(1))
            }
            KeyCode::Enter => {
                if let Some(id) = ids.get(picker.selected) {
                    if *id == 0 {
                        picker.document = true;
                        picker.filter.clear();
                        return;
                    }
                    self.tabs.select(*id);
                }
                self.picker = None;
            }
            KeyCode::Backspace => {
                picker.filter.pop();
                picker.selected = 0;
            }
            KeyCode::Char(c)
                if !c.is_control()
                    && picker.filter.len() + c.len_utf8()
                        <= if picker.document { 1024 } else { 160 } =>
            {
                picker.filter.push(c);
                picker.selected = 0;
            }
            _ => {}
        }
    }

    pub(super) fn draw(&mut self, frame: &mut ratatui::Frame<'_>) {
        let display = self.native.as_ref().map(|host| host.display());
        let theme = display
            .as_ref()
            .map_or_else(Theme::default, Theme::embedded);
        let search = self
            .tabs
            .get_mut(self.tabs.focus)
            .and_then(|tab| tab.view.search_status())
            .filter(|_| self.picker.is_none() && self.tabs.focus != 1);
        let composer_focused = self.tabs.focus == 1 && self.picker.is_none();
        let [header, main, local, status, prompt_edge, composer] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(u16::from(search.is_some())),
            Constraint::Length(1),
            Constraint::Length(u16::from(composer_focused)),
            Constraint::Length(if composer_focused {
                self.editor.lines().len().clamp(1, 3) as u16
            } else {
                0
            }),
        ])
        .areas(frame.area());
        frame.render_widget(Block::default().style(theme.menu_plain), frame.area());
        let width = usize::from(header.width);
        let focused = self
            .tabs
            .contents
            .iter()
            .find(|tab| tab.id == self.tabs.focus);
        let hint = if width >= 8 { " F12" } else { "" };
        let label = focused.map_or_else(
            || "> Krona".into(),
            |tab| {
                tab.slot.map_or_else(
                    || format!("> {}", tab.title),
                    |slot| format!("> F{slot} {}", tab.title),
                )
            },
        );
        let label = short(&label, width.saturating_sub(hint.len()).min(24));
        let mut used = unicode_width::UnicodeWidthStr::width(label.as_str()) + hint.len();
        let mut row = vec![
            Span::styled(label, theme.menu_selected),
            Span::styled(hint, theme.title),
        ];
        let mut tabs: Vec<_> = self
            .tabs
            .contents
            .iter()
            .filter_map(|tab| tab.slot.map(|slot| (slot, tab)))
            .collect();
        tabs.sort_by_key(|(slot, _)| *slot);
        let mut hidden = self.tabs.contents.len() - tabs.len();
        for (slot, tab) in tabs {
            if tab.id == self.tabs.focus {
                continue;
            }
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
        if hidden > 0 {
            row.push(Span::raw(format!(" +{hidden}")));
        }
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
                    if *id == 0 {
                        return Some(format!(
                            "- {} Open document\n",
                            if picker.selected == index {
                                "**→**"
                            } else {
                                " "
                            }
                        ));
                    }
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
            let report = if picker.document {
                format!(
                    "# Open document\n\nPath, RFC ID, or `session:ID` · Enter opens · Esc returns\n\n{}",
                    inline(&picker.filter)
                )
            } else {
                format!(
                    "# Tabs\n\nFilter: {} · Up/Down, Enter, Esc\n\n{entries}",
                    inline(&picker.filter)
                )
            };
            let mut picker = viewer(&report);
            if let Some(display) = &display {
                picker.set_render_options(display.clone());
            }
            picker.render(viewport, frame.buffer_mut());
        } else if self.navigator_focused()
            && let Some(app) = &mut self.navigator_view
        {
            app.use_host_theme(theme.clone());
            if app.width != main.width || app.height != main.height {
                app.resize(main.width, main.height);
            }
            crate::tui::render_observed_in(
                frame,
                app,
                main,
                "Read-only navigator trace. F1 directs the conversation.",
            );
        } else if let Some(view) = self.native_view()
            && let Some(host) = &mut self.native
        {
            if let Err(error) = host.draw(view, frame, main) {
                frame.render_widget(
                    Paragraph::new(format!("Native view unavailable: {error}")),
                    main,
                );
            }
        } else if let Some(tab) = self.tabs.get_mut(self.tabs.focus) {
            if let Some(display) = display {
                tab.view.set_render_options(display);
            }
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
        if let Some(search) = search {
            frame.render_widget(
                Paragraph::new(search).style(Style::default().fg(theme.accent)),
                local,
            );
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
            let scope = self
                .root
                .as_ref()
                .map_or(self.directory.as_path(), |project| project.path.as_path());
            let name = scope
                .file_name()
                .unwrap_or(scope.as_os_str())
                .to_string_lossy();
            let activity = self
                .native
                .as_ref()
                .map(|host| host.activity())
                .unwrap_or_default();
            let work = if activity.input_needed {
                activity.task.map_or_else(
                    || "Input needed: Bark (Ctrl+B)".into(),
                    |task| format!("Input needed: Bark (Ctrl+B) · {task}"),
                )
            } else if activity.busy {
                activity
                    .task
                    .unwrap_or_else(|| "Bark command active".into())
            } else {
                self.status.clone()
            };
            let agent = match (self.generation.is_some(), activity.agent_active) {
                (true, true) => " · 2 agents active (F12)",
                (true, false) => " · Navigator active",
                (false, true) => " · Agent active: Skott (F12)",
                (false, false) if activity.command_agent.is_some() => {
                    " · Agent idle (recorded view available)"
                }
                (false, false) => "",
            };
            frame.render_widget(
                Paragraph::new(short(
                    &format!(" {work}{agent} · {name}  {location}"),
                    usize::from(status.width),
                ))
                .style(Style::default().fg(if activity.input_needed {
                    theme.warn
                } else if activity.busy {
                    theme.accent
                } else {
                    theme.stats
                })),
                status,
            );
        }
        if !composer_focused {
            return;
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
        if self.native.is_none() && self.thinking != Thinking::Hidden && !self.reasoning.is_empty()
        {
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
