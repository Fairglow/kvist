//! The `blad.library/v1` embedding API: [`DocumentViewer`].
//!
//! Host applications (Krona, Skott) own the terminal event loop and allocate
//! sub-rectangles to a viewer. [`DocumentViewer::render`] writes directly into
//! the caller's Ratatui [`Buffer`](ratatui::buffer::Buffer) at the supplied
//! [`Viewport`]; cells outside that rectangle keep their prior contents.
//! [`DocumentViewer::handle_event`] consumes only forwarded keyboard and mouse
//! events; global host shortcuts such as `F1`–`F12` are always ignored.

use std::io;
use std::path::Path;

use crossterm::event::{
    Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseEvent, MouseEventKind,
};
use ratatui::buffer::Buffer;
use ratatui::style::{Color as RatatuiColor, Modifier, Style};
use unicode_width::UnicodeWidthStr;

use crate::RenderOptions;
use crate::syntax::{DocumentSyntax, InputFormat, syntax_set};
use crate::terminal_text::TerminalLine;
use crate::theme::{ColorDepth, Theme};
use crate::viewport::Document;

/// Terminal rectangular boundaries allocated by the host, in cells.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Viewport {
    /// First buffer row of the rectangle.
    pub top: u16,
    /// First buffer column of the rectangle.
    pub left: u16,
    /// Width of the rectangle in cells.
    pub width: u16,
    /// Height of the rectangle in cells.
    pub height: u16,
}

/// Viewer appearance and wrapping configuration for [`DocumentViewer`].
#[derive(Debug, Clone, Default)]
pub struct ViewerOptions {
    /// Explicit syntax tag overriding automatic detection.
    pub syntax: Option<String>,
    /// Show 1-based line numbers in the left margin.
    pub show_line_numbers: bool,
    /// Built-in appearance name: `dark`, `light`, or `terminal`
    /// (case-insensitive). Unknown names fall back to dark.
    pub theme: String,
    /// Wrap long lines instead of allowing horizontal scrolling.
    pub wrap: bool,
}

/// Tri-state event response for keyboard and mouse routing (R-020).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventOutcome {
    /// The viewer consumed the event.
    Handled,
    /// The event belongs to the host and must keep its normal routing.
    Ignored,
    /// The viewer asks the host to close it.
    ExitRequested,
}

/// An embedded document viewer rendering into a host Ratatui buffer.
///
/// # Examples
///
/// ```rust
/// use blad::{DocumentViewer, EventOutcome, ViewerOptions, Viewport};
/// use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
/// use ratatui::{buffer::Buffer, layout::Rect};
///
/// let options = ViewerOptions {
///     theme: "terminal".into(),
///     ..ViewerOptions::default()
/// };
/// let mut viewer = DocumentViewer::from_text("line one\n\nline two\n", options);
///
/// // A host function key is never consumed (R-020).
/// let f1 = KeyEvent::new(KeyCode::F(1), KeyModifiers::NONE);
/// assert_eq!(viewer.handle_event(&Event::Key(f1)), EventOutcome::Ignored);
///
/// // Render into the host buffer before forwarding navigation.
/// let mut buffer = Buffer::empty(Rect::new(0, 0, 20, 3));
/// viewer.render(Viewport { width: 20, height: 3, ..Viewport::default() }, &mut buffer);
/// let page_down = KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE);
/// assert_eq!(viewer.handle_event(&Event::Key(page_down)), EventOutcome::Handled);
/// ```
pub struct DocumentViewer {
    content: String,
    path: Option<std::path::PathBuf>,
    format: Option<DocumentSyntax<'static>>,
    options: ViewerOptions,
    render_options: RenderOptions,
    document: Option<Document>,
    scroll_offset: usize,
    scroll_x: usize,
    last_viewport: Option<(u16, u16)>,
    search: crate::search::Search,
}

impl DocumentViewer {
    /// Create a viewer from in-memory document content.
    pub fn from_text(content: &str, options: ViewerOptions) -> Self {
        let settings = render_options(&options);
        Self::from_source(content, None, None, options, settings)
    }

    /// View host-owned text with the normal file detector and a resolved
    /// renderer configuration. `source_name` is a label for detection only;
    /// no path is opened or reloaded. A resolved `format` takes precedence
    /// over the syntax tag and automatic detection.
    pub fn from_source(
        content: &str,
        source_name: Option<&Path>,
        format: Option<&InputFormat>,
        options: ViewerOptions,
        settings: RenderOptions,
    ) -> Self {
        Self::new_source(content.to_owned(), source_name, format, options, settings)
    }

    fn new_source(
        content: String,
        source_name: Option<&Path>,
        format: Option<&InputFormat>,
        options: ViewerOptions,
        settings: RenderOptions,
    ) -> Self {
        Self {
            content,
            path: source_name.map(Path::to_owned),
            format: format.map(|format| format.resolved),
            render_options: settings,
            options,
            document: None,
            scroll_offset: 0,
            scroll_x: 0,
            last_viewport: None,
            search: crate::search::Search::default(),
        }
    }

    /// Create a viewer from a file, reporting I/O failures as structured
    /// `std::io::Error` values (CONTRACT.md "Errors and failure semantics").
    pub fn from_file(path: &Path, options: ViewerOptions) -> io::Result<Self> {
        let content = crate::viewer_reload::read_document_source(path)?;
        let settings = render_options(&options);
        Ok(Self::new_source(
            content,
            Some(path),
            None,
            options,
            settings,
        ))
    }

    /// Render the document directly into `buf` at `viewport`.
    ///
    /// Only cells inside the supplied rectangle are written; every other cell
    /// of the buffer keeps its prior contents. The rightmost cell of each
    /// rendered line terminates in whitespace, never a scrollbar glyph.
    pub fn render(&mut self, viewport: Viewport, buf: &mut Buffer) {
        let (columns, rows) = (viewport.width, viewport.height);
        if columns == 0 || rows == 0 {
            return;
        }
        let geometry = (columns, rows);
        if self.document.is_none() || self.last_viewport != Some(geometry) {
            match self.render_document(columns) {
                Ok(document) => self.document = Some(document),
                Err(_) => self.fallback_document(columns),
            }
            self.last_viewport = Some(geometry);
            if self.search.active()
                && !self.search.editing
                && let Some(document) = &self.document
            {
                self.search.update(&document.lines, self.scroll_offset);
            }
        }
        let Some(document) = &self.document else {
            return;
        };
        let total = document.lines.len();
        let visible = visible_rows(rows);
        self.scroll_offset = self.scroll_offset.min(total.saturating_sub(visible));
        self.scroll_x = self.scroll_x.min(document.max_x());
        paint(
            document,
            self.scroll_offset,
            self.scroll_x,
            viewport,
            buf,
            &self.search,
        );
    }

    /// Route one forwarded keyboard or mouse event from the host loop.
    ///
    /// Global host shortcuts (such as `F1`–`F12`) are never consumed and are
    /// reported as [`EventOutcome::Ignored`] (R-020).
    pub fn handle_event(&mut self, event: &Event) -> EventOutcome {
        match event {
            Event::Key(key) => self.handle_key(key),
            Event::Mouse(mouse) => self.handle_mouse(mouse),
            _ => EventOutcome::Ignored,
        }
    }

    /// Change the host-resolved settings without resetting position or search.
    pub fn set_render_options(&mut self, options: RenderOptions) {
        if self.render_options != options {
            self.render_options = options;
            self.document = None;
        }
    }

    /// Refresh the bytes of the same source, preserving its viewport position.
    pub fn replace_text(&mut self, content: String) {
        self.content = content;
        self.document = None;
    }

    /// Local search prompt or match position for the host to display alongside this view.
    pub fn search_status(&self) -> Option<String> {
        self.search.active().then(|| self.search.footer())
    }

    /// The window location indicator: `[ <percentage>%] L<start>-<end>/<total> <STATUS>`.
    pub fn location_summary(&self) -> String {
        let document = match &self.document {
            Some(document) => document,
            None => return format!("[100.0%] L0-0/0 {}", crate::viewport::status_for(0, 0, 0)),
        };
        let visible = visible_rows(self.last_viewport.map_or(0, |(_, rows)| rows));
        let total = document.lines.len();
        let start = self.scroll_offset.min(total.saturating_sub(visible));
        let end = start.saturating_add(visible).min(total);
        let percentage = if total > visible {
            (start as f64 / (total - visible) as f64) * 100.0
        } else {
            100.0
        };
        format!(
            "[{:5.1}%] L{}-{end}/{total} {}",
            percentage,
            if total == 0 { 0 } else { start + 1 },
            crate::viewport::status_for(start, end, total)
        )
    }

    fn render_document(&self, columns: u16) -> io::Result<Document> {
        let syntax = self.format.unwrap_or_else(|| {
            DocumentSyntax::detect(
                syntax_set(),
                self.options.syntax.as_deref(),
                self.path.as_deref(),
                &self.content,
            )
        });
        let document = Document::render_typed(
            &self.content,
            columns,
            self.options.show_line_numbers,
            None,
            &self.render_options,
            syntax,
            self.options.wrap,
        )?;
        if self.options.wrap {
            Ok(wrapped(
                &document,
                self.wrap_content_width(&document, columns),
            ))
        } else {
            Ok(document)
        }
    }

    fn wrap_content_width(&self, document: &Document, columns: u16) -> usize {
        usize::from(columns)
            .saturating_sub(document.gutter)
            .saturating_sub(1)
    }

    fn fallback_document(&mut self, columns: u16) {
        let mut options = self.render_options.clone();
        options.plain = true;
        options.color_depth = ColorDepth::None;
        self.document = Document::render_typed(
            &self.content,
            columns,
            self.options.show_line_numbers,
            None,
            &options,
            DocumentSyntax::Plain,
            self.options.wrap,
        )
        .ok();
    }

    fn max_scroll(&self) -> usize {
        self.document.as_ref().map_or(0, |document| {
            document
                .lines
                .len()
                .saturating_sub(visible_rows(self.last_viewport.map_or(0, |(_, rows)| rows)))
        })
    }

    fn handle_key(&mut self, key: &KeyEvent) -> EventOutcome {
        if key.kind == KeyEventKind::Release {
            return EventOutcome::Ignored;
        }
        // Alt+digit selects a host tab, not a digit in the search query.
        if matches!(key.code, KeyCode::F(_))
            || (key.modifiers.contains(KeyModifiers::ALT)
                && matches!(key.code, KeyCode::Char('0'..='9')))
        {
            return EventOutcome::Ignored;
        }
        let Some(document) = self.document.as_ref() else {
            return EventOutcome::Ignored;
        };
        let control = key.modifiers.contains(KeyModifiers::CONTROL);
        if self.search.editing {
            match key.code {
                KeyCode::Esc => self.search = crate::search::Search::default(),
                KeyCode::Backspace => {
                    self.search.query.pop();
                }
                KeyCode::Char('r') if control => self.search.regex = !self.search.regex,
                KeyCode::Enter => {
                    self.search.editing = false;
                    self.search.update(&document.lines, self.scroll_offset);
                    self.go_to_match();
                }
                KeyCode::Char(ch) if !control && !ch.is_control() => {
                    self.search.push(ch);
                }
                _ => return EventOutcome::Ignored,
            }
            return EventOutcome::Handled;
        }
        let page = visible_rows(self.last_viewport.map_or(0, |(_, rows)| rows));
        let total = document.lines.len();
        match key.code {
            KeyCode::Char(ch @ ('/' | '?')) => {
                self.search.begin(ch == '?');
                EventOutcome::Handled
            }
            KeyCode::Char('n' | 'N') | KeyCode::Enter if self.search.active() => {
                self.search.advance(key.code == KeyCode::Char('N'));
                self.go_to_match();
                EventOutcome::Handled
            }
            KeyCode::Esc | KeyCode::Char('q' | 'Q') if self.search.active() => {
                self.search = crate::search::Search::default();
                EventOutcome::Handled
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.scroll_offset = self.scroll_offset.saturating_sub(1);
                EventOutcome::Handled
            }

            KeyCode::Down | KeyCode::Char('j') => {
                if self.scroll_offset < total.saturating_sub(page) {
                    self.scroll_offset += 1;
                }
                EventOutcome::Handled
            }
            KeyCode::PageDown | KeyCode::Char(' ') => {
                self.scroll_offset = self
                    .scroll_offset
                    .saturating_add(page)
                    .min(self.max_scroll());
                EventOutcome::Handled
            }
            KeyCode::PageUp => {
                self.scroll_offset = self.scroll_offset.saturating_sub(page);
                EventOutcome::Handled
            }
            KeyCode::Home if !control => {
                self.scroll_x = 0;
                EventOutcome::Handled
            }
            KeyCode::End if !control => {
                self.scroll_x = document.max_x();
                EventOutcome::Handled
            }
            KeyCode::Char('g') | KeyCode::Char('H') => {
                self.scroll_offset = 0;
                self.scroll_x = 0;
                EventOutcome::Handled
            }
            KeyCode::Char('G') | KeyCode::Char('L') => {
                self.scroll_offset = self.max_scroll();
                EventOutcome::Handled
            }
            KeyCode::Char('q') | KeyCode::Char('Q') | KeyCode::Esc => EventOutcome::ExitRequested,
            _ => EventOutcome::Ignored,
        }
    }

    fn go_to_match(&mut self) {
        if let Some(found) = self.search.current() {
            self.scroll_offset = found.row.min(self.max_scroll());
            if let Some(document) = &self.document
                && (found.start < self.scroll_x
                    || found.end > self.scroll_x + document.content_width)
            {
                self.scroll_x = found.start.min(document.max_x());
            }
        }
    }

    fn handle_mouse(&mut self, mouse: &MouseEvent) -> EventOutcome {
        if self.document.is_none() {
            return EventOutcome::Ignored;
        }
        match mouse.kind {
            MouseEventKind::ScrollUp => {
                self.scroll_offset = self.scroll_offset.saturating_sub(1);
                EventOutcome::Handled
            }
            MouseEventKind::ScrollDown => {
                if self.scroll_offset < self.max_scroll() {
                    self.scroll_offset += 1;
                }
                EventOutcome::Handled
            }
            _ => EventOutcome::Ignored,
        }
    }
}

/// The document rows visible inside a host viewport rectangle.
///
/// Unlike the standalone frame, the embedded viewer draws no header or
/// footer of its own: the host owns all chrome outside the sub-viewport, so
/// every host row carries a document row and the location bounds must span
/// the full rectangle (R-019 with R-008). Reserving a chrome row here would
/// make `location_summary`, the scroll clamp and paging disagree with the
/// rows actually rendered.
fn visible_rows(rows: u16) -> usize {
    usize::from(rows)
}

fn render_options(options: &ViewerOptions) -> RenderOptions {
    let theme = match options.theme.trim().to_ascii_lowercase().as_str() {
        "light" => Theme::Light,
        "terminal" => Theme::Terminal,
        _ => Theme::Dark,
    };
    RenderOptions {
        theme,
        ..RenderOptions::default()
    }
}

/// Reflow a document to the full content width, preserving styling.
fn wrapped(document: &Document, limit: usize) -> Document {
    if limit < 2 {
        return Document::reflowed(document, document.lines.clone());
    }
    let lines: Vec<_> = document
        .lines
        .iter()
        .flat_map(|line| {
            if line.width() <= limit {
                vec![line.clone()]
            } else {
                line.clone().wrap(limit)
            }
        })
        .collect();
    Document::reflowed(document, lines)
}

/// Write one frame into the host buffer, touching only cells inside the
/// viewport rectangle. Every cell of each rendered row is written, so the
/// rightmost cell terminates in whitespace and no scrollbar glyph can
/// survive (R-007); cells outside the rectangle are never addressed.
fn paint(
    document: &Document,
    y: usize,
    x: usize,
    viewport: Viewport,
    buf: &mut Buffer,
    search: &crate::search::Search,
) {
    let columns = usize::from(viewport.width);
    let rows = usize::from(viewport.height);
    let mut match_index = search.matches.partition_point(|span| span.row < y);
    for index in 0..rows {
        let ansi = document
            .lines
            .get(y + index)
            .map_or_else(String::new, |line| {
                let ranges =
                    crate::viewport::row_ranges(&search.matches, &mut match_index, y + index);
                let selected = search
                    .current()
                    .filter(|found| found.row == y + index)
                    .map(|span| span.start..span.end)
                    .into_iter()
                    .collect::<Vec<_>>();
                let content = line.clip_with_overlays(
                    x,
                    document.content_width,
                    &ranges,
                    &document.search,
                    &selected,
                    &document.selection,
                );
                if document.gutter > 0 {
                    let number = format!("{:>width$} ", y + index + 1, width = document.gutter - 1);
                    format!("{number}{content}")
                } else {
                    content
                }
            });
        let line = TerminalLine::new(&ansi);
        let mut column = 0;
        for (grapheme, style) in line.styled_cells() {
            let width = UnicodeWidthStr::width(grapheme);
            if width == 0 {
                continue;
            }
            if column + width >= columns {
                break;
            }
            for offset in 0..width {
                if let Some(cell) = buf.cell_mut((
                    viewport.left.saturating_add((column + offset) as u16),
                    viewport.top.saturating_add(index as u16),
                )) {
                    cell.reset();
                    if offset == 0 {
                        cell.set_symbol(grapheme);
                        cell.set_style(terminal_style(&style));
                    }
                }
            }
            column += width;
        }
        // Terminate the remainder of the row in natural whitespace so no
        // stale cell survives at the right edge.
        while column < columns {
            if let Some(cell) = buf.cell_mut((
                viewport.left.saturating_add(column as u16),
                viewport.top.saturating_add(index as u16),
            )) {
                cell.reset();
            }
            column += 1;
        }
    }
}

pub(crate) fn terminal_style(sequence: &str) -> Style {
    sequence
        .split_terminator('m')
        .fold(Style::default(), apply_sgr)
}

fn apply_sgr(mut style: Style, sequence: &str) -> Style {
    let parameters = sequence.trim_start_matches("\x1b[");
    let mut parts = parameters.split(';');
    while let Some(part) = parts.next() {
        let Ok(code) = part
            .parse::<u16>()
            .or_else(|error| if part.is_empty() { Ok(0) } else { Err(error) })
        else {
            continue;
        };
        match code {
            0 => style = Style::default(),
            1 => style = style.add_modifier(Modifier::BOLD),
            2 => style = style.add_modifier(Modifier::DIM),
            3 => style = style.add_modifier(Modifier::ITALIC),
            4 => style = style.add_modifier(Modifier::UNDERLINED),
            5 | 6 => style = style.add_modifier(Modifier::SLOW_BLINK),
            7 => style = style.add_modifier(Modifier::REVERSED),
            8 => style = style.add_modifier(Modifier::HIDDEN),
            9 => style = style.add_modifier(Modifier::CROSSED_OUT),
            22 => {
                style = style.remove_modifier(Modifier::BOLD | Modifier::DIM);
            }
            23 => style = style.remove_modifier(Modifier::ITALIC),
            24 => style = style.remove_modifier(Modifier::UNDERLINED),
            25 => style = style.remove_modifier(Modifier::SLOW_BLINK),
            27 => style = style.remove_modifier(Modifier::REVERSED),
            28 => style = style.remove_modifier(Modifier::HIDDEN),
            29 => style = style.remove_modifier(Modifier::CROSSED_OUT),
            30..=37 => style = style.fg(basic_color(code - 30)),
            39 => style = style.fg(RatatuiColor::Reset),
            40..=47 => style = style.bg(basic_color(code - 40)),
            49 => style = style.bg(RatatuiColor::Reset),
            90..=97 => style = style.fg(bright_color(code - 90)),
            100..=107 => style = style.bg(bright_color(code - 100)),
            38 | 48 => {
                let background = code == 48;
                match parts.next() {
                    Some("5") => {
                        if let Some(index) = parts.next().and_then(|value| value.parse::<u8>().ok())
                        {
                            let color = RatatuiColor::Indexed(index);
                            if background {
                                style = style.bg(color);
                            } else {
                                style = style.fg(color);
                            }
                        }
                    }
                    Some("2") => {
                        let channels = std::array::from_fn(|_| {
                            parts.next().and_then(|value| value.parse::<u8>().ok())
                        });
                        if let [Some(r), Some(g), Some(b)] = channels {
                            let color = RatatuiColor::Rgb(r, g, b);
                            if background {
                                style = style.bg(color);
                            } else {
                                style = style.fg(color);
                            }
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    style
}

fn basic_color(index: u16) -> RatatuiColor {
    RatatuiColor::Indexed(index as u8)
}

fn bright_color(index: u16) -> RatatuiColor {
    RatatuiColor::Indexed(index as u8 + 8)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SENTINEL: &str = "#";

    fn sentinel_buffer(area: ratatui::layout::Rect) -> Buffer {
        let mut buf = Buffer::empty(area);
        for position in area.positions() {
            buf[position].set_symbol(SENTINEL);
        }
        buf
    }

    fn rendered_text(buf: &Buffer, viewport: &Viewport) -> String {
        (viewport.top..viewport.top + viewport.height)
            .map(|row| {
                (viewport.left..viewport.left + viewport.width)
                    .map(|column| buf[(column, row)].symbol().to_owned())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn key(code: KeyCode) -> Event {
        Event::Key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    fn long_document() -> String {
        (0..30)
            .map(|index| format!("row {index:02} body text"))
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn viewer_renders_inside_an_offset_rectangle() {
        // R-019: rendering writes only the supplied rectangle. Every cell
        // outside the host-allocated sub-viewport keeps its sentinel, and
        // each rendered row fills its right edge with whitespace rather
        // than a scrollbar glyph (R-007).
        let mut viewer = DocumentViewer::from_text(
            &long_document(),
            ViewerOptions {
                theme: "terminal".into(),
                ..ViewerOptions::default()
            },
        );
        let mut buf = sentinel_buffer(ratatui::layout::Rect::new(0, 0, 30, 12));
        let viewport = Viewport {
            top: 3,
            left: 5,
            width: 18,
            height: 8,
        };
        viewer.render(viewport, &mut buf);

        // Cells outside the rectangle still hold their sentinel content.
        let inside = ratatui::layout::Rect::new(
            viewport.left,
            viewport.top,
            viewport.width,
            viewport.height,
        );
        for position in buf
            .area()
            .positions()
            .filter(|position| !inside.contains(*position))
        {
            assert_eq!(
                buf[position].symbol(),
                SENTINEL,
                "outside cell {position:?} was touched"
            );
        }

        // Inside the rectangle the rightmost cell is whitespace, never a
        // scrollbar glyph, and the document text reaches the viewport.
        let text = rendered_text(&buf, &viewport);
        for row in text.lines() {
            assert!(
                row.ends_with(' '),
                "rightmost cell must terminate in whitespace: {row:?}"
            );
            assert!(
                !row.contains('█') && !row.contains('│') && !row.contains('░'),
                "no scrollbar glyphs may render: {row:?}"
            );
        }
        assert!(
            text.contains("row 00"),
            "the first document row must render at the top: {text:?}"
        );
    }

    #[test]
    fn embedded_location_summary_matches_the_rendered_rows() {
        // R-019 with R-008: the host owns the whole viewport rectangle, so the
        // embedded viewer consumes no footer row and every host row carries a
        // document line. `location_summary` must report exactly the bounds of
        // the rows actually rendered, including after paging to the bottom.
        let content = "alpha\nbeta\ngamma\ndelta\nepsilon\nzeta\neta\ntheta\n";
        let mut viewer = DocumentViewer::from_text(
            content,
            ViewerOptions {
                syntax: Some("text".into()),
                ..ViewerOptions::default()
            },
        );
        let viewport = Viewport {
            top: 0,
            left: 0,
            width: 20,
            height: 4,
        };

        // The plain-text override pins the line layout: the eight source
        // lines render one per row with no Markdown blank separators.
        let mut buf = sentinel_buffer(ratatui::layout::Rect::new(0, 0, 20, 4));
        viewer.render(viewport, &mut buf);
        let text = rendered_text(&buf, &viewport);
        assert_eq!(
            text.lines().map(str::trim).collect::<Vec<_>>(),
            ["alpha", "beta", "gamma", "delta"],
            "the embedded viewport renders the host rows directly: {text:?}"
        );
        assert_eq!(viewer.location_summary(), "[  0.0%] L1-4/8 TOP");

        // Progression: one documented vertical scroll moves the window by
        // exactly one row and the summary stays in step (R-011 semantics).
        assert_eq!(
            viewer.handle_event(&key(KeyCode::Down)),
            EventOutcome::Handled
        );
        let mut buf = sentinel_buffer(ratatui::layout::Rect::new(0, 0, 20, 4));
        viewer.render(viewport, &mut buf);
        let text = rendered_text(&buf, &viewport);
        assert_eq!(
            text.lines().map(str::trim).collect::<Vec<_>>(),
            ["beta", "gamma", "delta", "epsilon"],
            "the rendered window moved with the scroll: {text:?}"
        );
        // The canonical progression is `offset / (total - visible)`: one row of
        // 1 against 8 - 4 scrollable rows is 25.0%, the same formula the
        // standalone footer uses (R-008), so the two reports stay in step.
        assert_eq!(viewer.location_summary(), "[ 25.0%] L2-5/8 SCROLL");

        // Bottom: the documented vertical navigation to the end agrees with
        // the last rendered rows and reports the terminal window.
        assert_eq!(
            viewer.handle_event(&key(KeyCode::Char('G'))),
            EventOutcome::Handled
        );
        let mut buf = sentinel_buffer(ratatui::layout::Rect::new(0, 0, 20, 4));
        viewer.render(viewport, &mut buf);
        let text = rendered_text(&buf, &viewport);
        assert_eq!(
            text.lines().map(str::trim).collect::<Vec<_>>(),
            ["epsilon", "zeta", "eta", "theta"],
            "the bottom window renders the final rows: {text:?}"
        );
        assert_eq!(viewer.location_summary(), "[100.0%] L5-8/8 BOTTOM");
        for row in text.lines() {
            assert!(
                row.ends_with(' '),
                "rightmost cell must terminate in whitespace: {row:?}"
            );
            assert!(
                !row.contains('█') && !row.contains('│') && !row.contains('░'),
                "no scrollbar glyphs may render: {row:?}"
            );
        }
    }

    #[test]
    fn embedded_viewport_height_is_not_reduced_for_chrome() {
        // The standalone frame reserves header and footer rows, but the
        // embedded viewer must not take a host-owned footer row (R-019):
        // a height of 3 still reports and renders three body rows.
        let content = "one\ntwo\nthree\nfour\nfive\nsix\nseven\neight\n";
        let mut viewer = DocumentViewer::from_text(
            content,
            ViewerOptions {
                syntax: Some("text".into()),
                ..ViewerOptions::default()
            },
        );
        let viewport = Viewport {
            top: 2,
            left: 1,
            width: 12,
            height: 3,
        };
        let mut buf = sentinel_buffer(ratatui::layout::Rect::new(0, 0, 14, 6));
        viewer.render(viewport, &mut buf);
        let text = rendered_text(&buf, &viewport);
        assert_eq!(
            text.lines().map(str::trim).collect::<Vec<_>>(),
            ["one", "two", "three"],
            "the full rectangle stays document rows: {text:?}"
        );
        assert_eq!(viewer.location_summary(), "[  0.0%] L1-3/8 TOP");
        // Rows outside the host rectangle keep their sentinel.
        assert_eq!(buf[(0, 0)].symbol(), SENTINEL);
        assert_eq!(buf[(0, 1)].symbol(), SENTINEL);
        assert_eq!(buf[(0, 5)].symbol(), SENTINEL);
    }

    #[test]
    fn embedded_file_highlighting_preserves_source_and_styles_tokens() {
        let source = "fn main() {\n    // a comment\n\n    let x = [1, 2, 3];\n}\n";
        let temp = tempfile::tempdir().unwrap();
        let rust_path = temp.path().join("sample.rs");
        let unknown_path = temp.path().join("sample.kvist-unknown-extension");
        std::fs::write(&rust_path, source).unwrap();
        std::fs::write(&unknown_path, source).unwrap();
        let viewport = Viewport {
            width: 40,
            height: 5,
            ..Viewport::default()
        };
        let render = |path, syntax| {
            let options = ViewerOptions {
                syntax,
                wrap: true,
                ..ViewerOptions::default()
            };
            let mut viewer = DocumentViewer::from_file(path, options).unwrap();
            let mut buf = Buffer::empty(ratatui::layout::Rect::new(
                0,
                0,
                viewport.width,
                viewport.height,
            ));
            viewer.render(viewport, &mut buf);
            assert!(
                rendered_text(&buf, &viewport)
                    .lines()
                    .map(str::trim_end)
                    .eq(source.lines()),
                "source layout changed for {path:?}"
            );
            buf
        };

        let plain = render(&rust_path, Some("text".into()));
        let highlighted = render(&rust_path, None);
        let unknown = render(&unknown_path, None);
        assert_eq!(unknown, plain, "unknown syntax must render as plain text");
        assert!(
            plain.area().positions().any(|position| {
                let cell = &plain[position];
                !cell.symbol().trim().is_empty()
                    && highlighted[position].style().fg != cell.style().fg
            }),
            "a source token must differ from the plain foreground"
        );
    }

    #[test]
    fn viewer_scrolls_but_ignores_host_function_keys() {
        // R-020: forwarded keyboard and mouse scroll events are consumed and
        // change the rendered location, while global host shortcuts (F-keys,
        // Ctrl+Tab) stay untouched by handle_event.
        let mut viewer = DocumentViewer::from_text(
            &long_document(),
            ViewerOptions {
                theme: "terminal".into(),
                ..ViewerOptions::default()
            },
        );
        let viewport = Viewport {
            top: 0,
            left: 0,
            width: 20,
            height: 6,
        };
        let mut before = sentinel_buffer(ratatui::layout::Rect::new(0, 0, 20, 6));
        viewer.render(viewport, &mut before);
        let first = rendered_text(&before, &viewport);
        assert!(first.contains("row 00"), "unscrolled frame: {first:?}");
        assert!(viewer.location_summary().ends_with("TOP"));

        // A forwarded keyboard scroll is consumed.
        assert_eq!(
            viewer.handle_event(&key(KeyCode::PageDown)),
            EventOutcome::Handled
        );
        // A mouse wheel scroll is consumed too.
        let wheel = MouseEvent {
            kind: MouseEventKind::ScrollDown,
            column: 0,
            row: 0,
            modifiers: KeyModifiers::NONE,
        };
        assert_eq!(
            viewer.handle_event(&Event::Mouse(wheel)),
            EventOutcome::Handled
        );

        // Host function keys are never consumed, before or after rendering.
        for code in [KeyCode::F(1), KeyCode::F(5), KeyCode::F(12)] {
            assert_eq!(viewer.handle_event(&key(code)), EventOutcome::Ignored);
        }
        // Ctrl+Tab is a named global host shortcut (CONTRACT.md
        // "Library Embedding API") and must also be left to the host.
        let ctrl_tab = KeyEvent::new(KeyCode::Tab, KeyModifiers::CONTROL);
        assert_eq!(
            viewer.handle_event(&Event::Key(ctrl_tab)),
            EventOutcome::Ignored
        );

        // The rendered location changed and the summary left TOP.
        let mut after = sentinel_buffer(ratatui::layout::Rect::new(0, 0, 20, 6));
        viewer.render(viewport, &mut after);
        let scrolled = rendered_text(&after, &viewport);
        assert_ne!(scrolled, first, "scrolling must change the location");
        assert!(
            !scrolled.contains("row 00"),
            "the scrolled frame moved past the top: {scrolled:?}"
        );
        assert!(!viewer.location_summary().ends_with("TOP"));
    }
}
