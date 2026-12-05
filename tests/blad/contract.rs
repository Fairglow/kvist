//! External Blad contract suite. Named cases are delivered by the independent contract-test phases.

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;
use std::process::{self, Command};

use blad::{DocumentViewer, EventOutcome, ViewerOptions, Viewport};
use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

struct Fixtures(PathBuf);

impl Fixtures {
    fn new(case: &str) -> Self {
        let path = PathBuf::from(format!(".blad-contract-{case}-{}", process::id()));
        fs::create_dir(&path).expect("create contract fixtures");
        Self(path)
    }

    fn render(&self, name: &str, input: &str, syntax: Option<&str>) -> StyledOutput {
        let path = self.0.join(name);
        fs::write(&path, input).expect("write contract fixture");

        let mut command = Command::new(env!("CARGO_BIN_EXE_blad"));
        // Force styling on redirected stdout instead of requesting the plain --dump mode.
        command
            .args(["--color", "always"])
            .env("TERM", "xterm-256color")
            .env("COLORTERM", "truecolor")
            .env_remove("NO_COLOR")
            .env(
                "XDG_CONFIG_HOME",
                std::env::current_dir()
                    .expect("locate contract fixtures")
                    .join(&self.0),
            );
        if let Some(syntax) = syntax {
            command.args(["--syntax", syntax]);
        }
        let output = command.arg(path).output().expect("run Blad");
        assert!(
            output.status.success(),
            "Blad failed for {name} with syntax {syntax:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );

        let stdout = String::from_utf8(output.stdout).expect("Blad stdout is UTF-8");
        let rendered = StyledOutput::parse(&stdout);
        assert_eq!(
            rendered.text, input,
            "visible text for {name}, syntax {syntax:?}"
        );
        rendered
    }
}

impl Drop for Fixtures {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Color {
    Indexed(u16),
    Rgb(u16, u16, u16),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
struct Style {
    attributes: u16,
    foreground: Option<Color>,
    background: Option<Color>,
}

impl Style {
    fn apply_sgr(&mut self, sgr: &str) {
        let mut values = sgr.split(';').map(|value| {
            if value.is_empty() {
                0
            } else {
                value.parse::<u16>().expect("numeric SGR parameter")
            }
        });
        while let Some(code) = values.next() {
            match code {
                0 => *self = Self::default(),
                1..=9 => self.attributes |= 1 << code,
                22 => self.attributes &= !((1 << 1) | (1 << 2)),
                25 => self.attributes &= !((1 << 5) | (1 << 6)),
                23..=24 | 27..=29 => self.attributes &= !(1 << (code - 20)),
                30..=37 => self.foreground = Some(Color::Indexed(code - 30)),
                40..=47 => self.background = Some(Color::Indexed(code - 40)),
                90..=97 => self.foreground = Some(Color::Indexed(code - 90 + 8)),
                100..=107 => self.background = Some(Color::Indexed(code - 100 + 8)),
                38 | 48 => {
                    let mut next = || values.next().expect("extended SGR color parameter");
                    let color = match next() {
                        2 => Color::Rgb(next(), next(), next()),
                        5 => Color::Indexed(next()),
                        mode => panic!("unknown SGR color mode {mode}"),
                    };
                    if code == 38 {
                        self.foreground = Some(color);
                    } else {
                        self.background = Some(color);
                    }
                }
                39 => self.foreground = None,
                49 => self.background = None,
                _ => panic!("unexpected SGR parameter {code}"),
            }
        }
    }
}

#[derive(Default)]
struct StyledOutput {
    text: String,
    styles: Vec<Style>,
}

impl StyledOutput {
    fn parse(mut stdout: &str) -> Self {
        let mut output = Self::default();
        let mut style = Style::default();
        while let Some((text, escape)) = stdout.split_once('\x1b') {
            output.push(text, style);
            let (sgr, rest) = escape
                .strip_prefix('[')
                .and_then(|sequence| sequence.split_once('m'))
                .expect("styled stdout uses SGR escapes, not terminal UI controls");
            style.apply_sgr(sgr);
            stdout = rest;
        }
        output.push(stdout, style);
        output
    }

    fn push(&mut self, text: &str, style: Style) {
        self.text.push_str(text);
        self.styles.resize(self.text.len(), style);
    }

    fn styles_for(&self, marker: &str) -> BTreeSet<Style> {
        let start = self.text.find(marker).expect("marker in visible text");
        self.styles[start..start + marker.len()]
            .iter()
            .copied()
            .collect()
    }

    /// Asserts that every rendered style of `marker` carries the given attribute
    /// bit (bit `n` corresponds to SGR code `n`, e.g. bit 2 is dim/`2`).
    fn assert_attribute(&self, marker: &str, bit: u16, label: &str) {
        let styles = self.styles_for(marker);
        for style in &styles {
            assert!(
                style.attributes & (1 << bit) != 0,
                "{marker:?} should be {label}; got {styles:?}"
            );
        }
    }

    fn assert_distinct_roles(&self, body: &str, markers: &[&str]) {
        let body = self.styles_for(body);
        let mut seen = Vec::new();
        for &marker in markers {
            let styles = self.styles_for(marker);
            let role = styles.difference(&body).copied().collect::<BTreeSet<_>>();
            assert!(
                !role.is_empty(),
                "{marker:?} should differ from body text; got {styles:?}, body: {body:?}"
            );
            for (other, other_role) in &seen {
                assert_ne!(&role, other_role, "styles for {marker:?} and {other:?}");
            }
            seen.push((marker, role));
        }
    }
}

/// Contract coverage:
/// - R-002: language detection by file extension (`source.rs`) and by shebang
///   line (extensionless `script`), each highlighted with distinct token styles.
/// - R-005: plain-text fallback for unknown files and unrecognized syntax tags,
///   with byte-exact visible text (no escape-sequence corruption).
/// - R-006 / CONTRACT.md "Document highlighting" precedence
///   (explicit flag > file extension > shebang > plain fallback), verified via
///   `--syntax python` applied to the Rust path.
#[test]
fn test_polyglot_source_detection_and_highlighting() {
    let fixtures = Fixtures::new("polyglot");
    // Identical content isolates the choice of grammar from the choice of tokens.
    let source = "#!/usr/bin/env python3\nordinary_name\nfn rust_example() {}\ndef python_example():\n    pass\n";
    let rust = fixtures.render("source.rs", source, None);
    let python = fixtures.render("script", source, None);
    let overridden = fixtures.render("source.rs", source, Some("python"));

    rust.assert_distinct_roles("ordinary_name", &["fn"]);
    python.assert_distinct_roles("ordinary_name", &["def"]);
    for token in ["fn", "def"] {
        let shebang_style = python.styles_for(token);
        assert_ne!(
            rust.styles_for(token),
            shebang_style,
            "the Rust extension takes precedence over the Python shebang for {token:?}"
        );
        assert_eq!(
            overridden.styles_for(token),
            shebang_style,
            "explicit Python takes precedence over the Rust extension for {token:?}"
        );
    }

    let literal = "fn is just literal text here: [left] & café";
    let input = format!("  {literal}  \n\n");
    for (name, syntax) in [
        ("notes.unknown-blad-test", None),
        ("notes.rs", Some("not-a-blad-syntax")),
    ] {
        let plain = fixtures.render(name, &input, syntax);
        let styles = plain.styles_for(literal);
        assert_eq!(
            styles.len(),
            1,
            "expected no syntax emphasis in {name}, syntax {syntax:?}; got {styles:?}"
        );
    }
}

/// Contract coverage:
/// - R-003: unified diff tokenization gives added lines (`+`), deleted lines
///   (`-`), hunk coordinates (`@@`), and patch headers each their own role,
///   distinct from unchanged context lines.
/// - R-004: log severity levels (error, warn, info, debug) are color-coded into
///   distinct roles, and ISO timestamps are additionally dimmed.
///
/// Both paths assert byte-exact visible text via `Fixtures::render`, so
/// tokenization never corrupts the rendered document.
#[test]
fn test_diff_and_log_highlighting() {
    let fixtures = Fixtures::new("diff-log");
    let patch = fixtures.render(
        "change.patch",
        "diff --git a/demo.txt b/demo.txt\n\
         index 1234abc..5678def 100644\n\
         --- a/demo.txt\n\
         +++ b/demo.txt\n\
         @@ -1,2 +1,2 @@\n\
         -old value\n\
         +new value\n\
         \x20context\n",
        None,
    );
    // R-003: added, deleted, hunk coordinates, and patch headers must each be
    // distinguishable from the unchanged context body. Running the check under
    // both the `---` and `+++` baselines pins the roles as distinct from each
    // other as well as from context.
    for header in ["--- a/demo.txt", "+++ b/demo.txt"] {
        patch.assert_distinct_roles(
            " context",
            &[
                "diff --git a/demo.txt b/demo.txt",
                "index 1234abc..5678def 100644",
                header,
                "@@ -1,2 +1,2 @@",
                "+new value",
                "-old value",
            ],
        );
    }

    let log = fixtures.render(
        "service.log",
        "2026-02-13T10:20:30Z ERROR service failed\n\
         2026-02-13T10:20:31Z WARN service is slow\n\
         2026-02-13T10:20:32Z INFO service is ready\n\
         2026-02-13T10:20:33Z DEBUG service state changed\n",
        None,
    );
    // R-004: severity levels are color-coded into mutually distinct roles.
    log.assert_distinct_roles(
        "service failed",
        &["2026-02-13T10:20:30Z", "ERROR", "WARN", "INFO", "DEBUG"],
    );
    // R-004 additionally requires ISO timestamps to be *dimmed*, not merely
    // colored. Attribute bit 2 is SGR `2` (dim/faint). Every timestamped line
    // in the fixture must be dimmed, not just a sample.
    for timestamp in [
        "2026-02-13T10:20:30Z",
        "2026-02-13T10:20:31Z",
        "2026-02-13T10:20:32Z",
        "2026-02-13T10:20:33Z",
    ] {
        log.assert_attribute(timestamp, 2, "dimmed");
    }
}

/// Renders `viewer` into a fresh full-screen `Buffer` and returns the visible
/// characters of every non-empty row, so assertions can inspect exactly what a
/// terminal emulator would receive for copy-paste.
fn render_rows(viewer: &mut DocumentViewer) -> Vec<String> {
    let area = Rect::new(0, 0, VIEWPORT.width, VIEWPORT.height);
    let mut buf = Buffer::empty(area);
    viewer.render(
        Viewport {
            top: area.y,
            left: area.x,
            width: area.width,
            height: area.height,
        },
        &mut buf,
    );
    (0..area.height)
        .map(|y| {
            (0..area.width)
                .map(|x| buf[(x, y)].symbol().to_string())
                .collect::<String>()
        })
        .collect()
}

/// Asserts R-007 for one rendered frame: no row may terminate in a
/// scrollbar/border glyph. The rightmost non-whitespace cell of every rendered
/// line must lie strictly left of the viewport's right edge, and every body
/// row's trailing columns must be natural whitespace. This is what makes
/// multi-line mouse selection copy clean text.
fn assert_clean_right_edge(rows: &[String], label: &str) {
    for (index, row) in rows.iter().enumerate() {
        for glyph in row.chars() {
            assert!(
                !matches!(glyph, '█' | '│' | '▌' | '▐' | '▎' | '▏' | '░' | '▒' | '▓'),
                "row {index} of {label} frame contains scrollbar/border glyph {glyph:?}: {row:?}"
            );
        }
        let last = row.trim_end();
        assert_eq!(
            row.chars().last(),
            Some(' '),
            "row {index} of {label} frame must terminate in natural whitespace: {row:?}"
        );
        let content_width = last.chars().count();
        assert!(
            content_width < VIEWPORT.width as usize,
            "row {index} of {label} frame reaches the right edge; a scrollbar or border may occupy the last column: {row:?}"
        );
    }
}

/// Asserts R-008 / CONTRACT.md "Window location indicator": the footer must
/// match `[ <percentage>%] L<start>-<end>/<total> <STATUS>` with a
/// one-decimal percentage, 1-based visible bounds over the total line count,
/// and STATUS derived strictly from those bounds (TOP at line 1, BOTTOM when
/// the last line is visible, SCROLL otherwise). Returns the captured
/// percentage text so callers can pin exact viewport-progression values
/// (`0.0` at the top of the document, `100.0` at the bottom).
fn assert_location(rows: &[String], expected: (u32, u32, &str), label: &str) -> String {
    let (total, (start, end, status)) = (TOTAL_LINES, expected);
    let footer = rows.last().expect("viewport has rows");
    let matches: Vec<&str> = footer
        .split_ascii_whitespace()
        .filter(|token| token.starts_with('L') && token.contains("/"))
        .collect();
    assert_eq!(
        matches.len(),
        1,
        "{label} footer must carry exactly one location indicator: {footer:?}"
    );
    let pattern = regex::Regex::new(r"^\[(\d+\.\d)%\] L(\d+)-(\d+)/(\d+) (TOP|BOTTOM|SCROLL)$")
        .expect("valid location pattern");
    let caps = pattern.captures(footer).unwrap_or_else(|| {
        panic!("{label} footer does not match the canonical location format: {footer:?}")
    });
    let percentage: f64 = caps[1].parse().expect("numeric percentage");
    assert!(
        (0.0..=100.0).contains(&percentage),
        "{label} percentage out of range: {footer:?}"
    );
    let (got_start, got_end, got_total, got_status) = (
        caps[2].parse::<u32>().expect("numeric start"),
        caps[3].parse::<u32>().expect("numeric end"),
        caps[4].parse::<u32>().expect("numeric total"),
        &caps[5],
    );
    assert_eq!(
        (got_start, got_end, got_total, got_status),
        (start, end, total, status),
        "{label} location indicator: footer {footer:?}"
    );
    caps[1].to_string()
}

/// Asserts R-008 in lockstep with what the body actually shows: the reported
/// 1-based visible bounds must correspond to the document lines rendered in
/// the body rows. The fixture uses fixed-width `line NNN` labels, so the
/// expected content of each frame is fully deterministic from the reported
/// bounds — this catches an accurate status line that drifts from the
/// rendered window.
fn assert_body_matches_bounds(rows: &[String], start: u32, end: u32, label: &str) {
    assert_eq!(
        end - start + 1,
        BODY_ROWS,
        "{label} frame reports inconsistent visible bounds"
    );
    for (index, line) in (start..end).enumerate() {
        let row = &rows[index];
        assert!(
            row.starts_with(&format!("line {line:03}")),
            "{label} frame body row {index} should show document line {line}, got {row:?}"
        );
    }
}

/// Fixed scenario for the clean-viewport contract: 100 document lines and a
/// 40x10 terminal. With a 9-row body the visible bounds are fully predictable:
/// top `L1-9`, middle (one PageDown) `L10-18`, bottom (End) `L92-100`.
const VIEWPORT: Viewport = Viewport {
    top: 0,
    left: 0,
    width: 40,
    height: 10,
};
const TOTAL_LINES: u32 = 100;
const BODY_ROWS: u32 = 9;

/// Contract coverage:
/// - R-007 (CONTRACT.md "Absence of vertical scrollbars"): every body row of
///   the viewport, at top, middle, and bottom scroll positions, terminates in
///   natural whitespace and never carries `█`/`│` or equivalent scrollbar or
///   border glyphs in the rightmost column, so mouse selection copies clean
///   text.
/// - R-008 (CONTRACT.md "Window location indicator"): the bottom status line
///   reads `[ <percentage>%] L<start>-<end>/<total> <STATUS>` with exact
///   1-based bounds and TOP/SCROLL/BOTTOM derived from those bounds at the
///   top, middle, and bottom of the document.
///
/// Navigation itself is exercised through the public `blad.library/v1`
/// interface: `handle_event` must consume the navigation keys (returning
/// `Handled`) rather than ignoring them.
#[test]
fn test_clean_viewport_selection_and_location() {
    let content: String = (1..=TOTAL_LINES)
        .map(|line| format!("line {line:03}\n"))
        .collect();
    let mut viewer = DocumentViewer::from_text(
        &content,
        ViewerOptions {
            syntax: None,
            show_line_numbers: false,
            theme: "default".to_string(),
            wrap: false,
        },
    );

    let page_down = |viewer: &mut DocumentViewer| {
        assert_eq!(
            viewer.handle_event(&Event::Key(KeyEvent::new(
                KeyCode::PageDown,
                KeyModifiers::NONE
            ))),
            EventOutcome::Handled,
            "PageDown must be consumed by the document viewer"
        );
    };

    // Top of document: progression is exactly 0.0% at the first viewport.
    let rows = render_rows(&mut viewer);
    assert_eq!(rows.len(), VIEWPORT.height as usize);
    assert_clean_right_edge(&rows, "top");
    assert_eq!(
        assert_location(&rows, (1, BODY_ROWS, "TOP"), "top"),
        "0.0",
        "viewport progression at the top of the document must be 0.0%"
    );
    assert_body_matches_bounds(&rows, 1, BODY_ROWS, "top");

    // Middle: one PageDown jump. The exact intermediate progression formula is
    // not canonically fixed by the contract, so only the range is asserted,
    // but the reported bounds must match the rendered body rows.
    page_down(&mut viewer);
    let rows = render_rows(&mut viewer);
    assert_clean_right_edge(&rows, "middle");
    assert_location(&rows, (BODY_ROWS + 1, 2 * BODY_ROWS, "SCROLL"), "middle");
    assert_body_matches_bounds(&rows, BODY_ROWS + 1, 2 * BODY_ROWS, "middle");

    // Bottom of document: the final viewport ends at 100.0% progression and
    // its last line is visible.
    assert_eq!(
        viewer.handle_event(&Event::Key(KeyEvent::new(KeyCode::End, KeyModifiers::NONE))),
        EventOutcome::Handled,
        "End must be consumed by the document viewer"
    );
    let rows = render_rows(&mut viewer);
    assert_clean_right_edge(&rows, "bottom");
    assert_eq!(
        assert_location(
            &rows,
            (TOTAL_LINES - BODY_ROWS + 1, TOTAL_LINES, "BOTTOM"),
            "bottom"
        ),
        "100.0",
        "viewport progression at the bottom of the document must be 100.0%"
    );
    assert_body_matches_bounds(&rows, TOTAL_LINES - BODY_ROWS + 1, TOTAL_LINES, "bottom");
}
