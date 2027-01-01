use blad::Viewport;
use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::{
    layout::{Constraint, Layout},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Paragraph, Widget},
};
use serde_json::{Value, json};
use tui_textarea::TextArea;

use super::{Exit, Picker, Read, Thinking, Workspace, inline, presentation, tabs::viewer};

const HELP: &str = "\
# Krona · Kvist workspace

The navigator is read-only. Inspect the project without a model, or use
`:setup [PROFILE]` to inspect your local model binding, then `:enable`
to allow the listed model to answer a question.

| Command | What it does |
| --- | --- |
| `:init` | Preview the scaffold in an empty directory before initializing |
| `:status [COMPONENT]` | Component status and blockers |
| `:task COMPONENT TASK` | Task details and dependencies |
| `:decisions [COMPONENT]` / `:decision COMPONENT TASK` | Paused work and decision context |
| `:review COMPONENT PLAN-ID` | Inspect an existing exact paused-task plan in a trusted panel |
| `:proposals [COMPONENT]` / `:proposal RFC-ID` | Proposal inbox or revision |
| `:open LOCATOR` | Open a workflow document, ADR, or RFC in Blad |
| `:watch COMPONENT` | Observe retained run state (does not run or cancel work) |
| `:bookmark` / `:reopen` | Save or reopen the last document or observer view for this checkout |
| `:refresh` / `:next` | Refresh the current detail or show the next page |
| `:tools` / `:tool [READ-ID]` | List completed reads or inspect parameters and results |
| `:tabs [FILTER]` / `:tab SLOT` | Search or switch tabs |
| `:pin` / `:promote` / `:close` | Manage the current tab |
| `:thinking MODE` | auto-compact, collapsed, expanded, hidden |
| `:check` | Send a synthetic, tool-free test to the profile disclosed by `:setup` |
| `:cancel` / `:disable` | Cancel the turn or disable inference for this window |
| `:bark` / `:quit` | Enter the full command shell, or leave the workspace |

F1–F11 switch slots, F12 opens the picker. Ctrl+Tab cycles tabs. Use
PageUp/PageDown to scroll, Ctrl+C to cancel or quit. Command and tool
results are rendered through Blad. For the full Kvist command set, including
execution and recovery, use `:bark`. Exit Bark to return to Krona.
";

impl Workspace {
    fn command(&mut self, input: &str) -> Option<Exit> {
        let (verb, tail) = input
            .split_once(char::is_whitespace)
            .map_or((input, ""), |(verb, tail)| (verb, tail.trim()));
        let pair = || {
            tail.rsplit_once(char::is_whitespace)
                .map(|(a, b)| (a.trim(), b))
        };
        match verb {
            ":quit" | ":exit" if tail.is_empty() => return self.leave(Exit::Quit),
            ":bark" if tail.is_empty() => return self.leave(Exit::Bark),
            ":help" if tail.is_empty() => {
                self.open("help".into(), "Help".into(), HELP);
            }
            ":init" if tail.is_empty() => self.initialize(),
            ":status" => {
                self.open_read(Read::tool("kvist.status", optional_component(tail)), false)
            }
            ":task" | ":decision" => {
                if let Some((component, task)) = pair().filter(|(_, task)| !task.is_empty()) {
                    let name = if verb == ":task" {
                        "kvist.task_get"
                    } else {
                        "sovra.get"
                    };
                    self.open_read(
                        Read::tool(name, json!({"component":component,"task_id":task})),
                        false,
                    );
                } else {
                    self.message("Use :task COMPONENT TASK or :decision COMPONENT TASK");
                }
            }
            ":decisions" => {
                self.open_read(Read::tool("sovra.list", optional_component(tail)), false)
            }
            ":review" => match tail.rsplit_once(char::is_whitespace) {
                Some((component, plan)) if !component.trim().is_empty() && !plan.is_empty() => {
                    self.review(component.trim().into(), plan.into())
                }
                _ => self.message(
                    "Use :review COMPONENT PLAN-ID after preparing a decision in Bark or the CLI",
                ),
            },
            ":proposals" => {
                self.open_read(Read::tool("forma.list", optional_component(tail)), false)
            }
            ":proposal" if !tail.is_empty() => {
                self.open_read(Read::tool("forma.get", json!({"id":tail})), false)
            }
            ":open" if !tail.is_empty() => self.open_read(Read::Document(tail.into()), false),
            ":watch" if !tail.is_empty() => {
                self.open_read(Read::tool("kvist.run_get", json!({"component":tail})), true)
            }
            ":next" if tail.is_empty() => self.refresh(true),
            ":refresh" if tail.is_empty() => self.refresh(false),
            ":setup" => self.setup((!tail.is_empty()).then(|| tail.to_owned())),
            ":check" if tail.is_empty() => self.check_profile(),
            ":bookmark" | ":reopen" if tail.is_empty() => self.bookmark(verb == ":reopen"),
            ":enable" if tail.is_empty() => {
                if self.profile.is_some() && self.generation.is_none() {
                    self.active = true;
                    self.message("Navigator enabled for this window. Type a question.");
                } else {
                    self.message("Inspect the local profile with :setup before enabling inference");
                }
            }

            ":disable" if tail.is_empty() => {
                self.active = false;
                self.navigator = None;
                self.pending = None;
                if let Some(job) = &self.generation {
                    job.cancel.cancel();
                }
                if let Some(job) = &self.checking {
                    job.cancel.cancel();
                }
                self.message("Navigator disabled; local inspection remains available");
            }
            ":cancel" if tail.is_empty() => {
                if self.approval.is_some() || self.reviewing.is_some() {
                    self.disarm();
                } else if !self.cancel() {
                    self.message("No work to cancel");
                }
            }
            ":tabs" | ":pick" => self.show_picker(tail),
            ":tab" => match tail.parse::<u8>() {
                Ok(slot @ 1..=11) => self.tabs.by_slot(slot),
                _ => self.message("Use :tab 1 through :tab 11, or :tabs for overflow"),
            },
            ":close" if tail.is_empty() => {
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
            ":pin" if tail.is_empty() => {
                if let Some(tab) = self.tabs.get_mut(self.tabs.focus)
                    && tab.id != 1
                {
                    tab.pinned = !tab.pinned;
                }
            }
            ":promote" if tail.is_empty() => self.tabs.promote(),
            ":thinking" => {
                let mode = match tail {
                    "auto-compact" => Thinking::Auto,
                    "collapsed" => Thinking::Collapsed,
                    "expanded" => Thinking::Expanded,
                    "hidden" => Thinking::Hidden,
                    _ => {
                        self.message("Use :thinking auto-compact, collapsed, expanded, or hidden");
                        return None;
                    }
                };
                self.thinking = mode;
                self.change = true;
            }
            ":tools" if tail.is_empty() => self.list_tool_reads(),
            ":tool" => self.open_tool_read(tail),
            _ => self.message("Unknown or incomplete workspace command; use :help"),
        }
        None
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
                    "# Recent navigator reads\n\nOpen a result with `:tool READ-ID`.\n\n{table}"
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

    fn open_tool_read(&mut self, selector: &str) {
        let read = if selector.is_empty() {
            self.tool_reads.back()
        } else if let Ok(id) = selector.parse::<u64>() {
            self.tool_reads.iter().find(|read| read.id == id)
        } else {
            self.message("Use :tool READ-ID with an ID from :tools");
            return;
        };
        let Some(read) = read else {
            self.message("No retained tool read matches; use :tools for recent reads");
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

    fn show_picker(&mut self, filter: &str) {
        self.picker = Some(Picker {
            filter: filter.into(),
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
        let exit = self.handle_event(event);
        if self.tabs.focus != previous || self.picker.is_some() {
            // Opening a review selects its new tab; that selection is the
            // originating request and does not disarm the new review.
            if !self
                .reviewing
                .as_ref()
                .is_some_and(|review| review.tab == self.tabs.focus && review.arm)
                || self.picker.is_some()
            {
                self.disarm();
            }
        }
        exit
    }

    fn handle_event(&mut self, event: Event) -> Option<Exit> {
        if let Event::Paste(text) = event {
            if self.picker.is_none() {
                self.disarm();
                let free =
                    4096usize.saturating_sub(self.editor.lines().iter().map(String::len).sum());
                let text: String = text.chars().filter(|c| !c.is_control()).collect();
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
        if ctrl && key.code == KeyCode::Char('c') {
            if self.approval.is_some() || self.reviewing.as_ref().is_some_and(|review| review.arm) {
                self.disarm();
                return None;
            }
            return if self.cancel() {
                None
            } else {
                self.leave(Exit::Quit)
            };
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
            KeyCode::F(12) => self.show_picker(""),
            KeyCode::F(slot @ 1..=11) => self.tabs.by_slot(slot),
            KeyCode::Tab | KeyCode::BackTab if ctrl => self
                .tabs
                .cycle(key.code == KeyCode::BackTab || key.modifiers.contains(KeyModifiers::SHIFT)),
            KeyCode::Char(digit @ '0'..='9') if key.modifiers.contains(KeyModifiers::ALT) => {
                self.tabs
                    .by_slot(if digit == '0' { 10 } else { digit as u8 - b'0' });
            }
            KeyCode::Esc if self.approval.is_some() || self.reviewing.is_some() => self.disarm(),
            KeyCode::Esc if self.generation.is_some() || self.checking.is_some() => {
                self.cancel();
            }
            KeyCode::Enter => {
                let input = self.editor.lines().join("\n").trim().to_owned();
                self.editor = TextArea::default();
                if input.starts_with(':') {
                    return self.command(&input);
                }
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
        let [header, main, status, composer, scope] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .areas(frame.area());
        let width = usize::from(header.width);
        let mut row = vec![Span::styled(
            " Krona ",
            Style::default().add_modifier(Modifier::BOLD),
        )];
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
                    Style::default().add_modifier(Modifier::REVERSED)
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
                    &format!("{location}  {}", self.status),
                    usize::from(status.width),
                )),
                status,
            );
        }
        self.editor.render(composer, frame.buffer_mut());
        let path = self
            .root
            .as_ref()
            .map_or(self.directory.as_path(), |project| project.path.as_path())
            .to_string_lossy();
        frame.render_widget(
            Line::raw(short(
                &format!(" {}  •  Enter submit   :help", path),
                usize::from(scope.width),
            )),
            scope,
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

fn optional_component(component: &str) -> Value {
    if component.is_empty() {
        json!({})
    } else {
        json!({"component":component})
    }
}

fn short(text: &str, limit: usize) -> String {
    crate::error::terminal_text(text)
        .chars()
        .filter(|c| !c.is_control())
        .take(limit)
        .collect()
}
