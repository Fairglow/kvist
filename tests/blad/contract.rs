//! External Blad contract suite. Named cases are delivered by the independent contract-test phases.

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;
use std::process::{self, Command};

use blad::{DocumentViewer, EventOutcome, ViewerOptions, Viewport};
use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

mod pty;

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

const TOTAL_LINES: u32 = 100;
const HEIGHT: u16 = 10;
const PLAIN_TEXT: &str = "Plain Text";

fn numbered_document() -> String {
    (1..=TOTAL_LINES)
        .map(|line| format!("line {line:03}\n"))
        .collect()
}

fn assert_body(rows: &[String], lines: std::ops::RangeInclusive<u32>, status: &str) {
    assert_eq!(rows.len(), lines.clone().count(), "{status} body height");
    for (row, line) in rows.iter().zip(lines) {
        assert_eq!(
            row.chars().last(),
            Some(' '),
            "{status} line {line} must end in natural whitespace: {row:?}"
        );
        assert_eq!(
            row.trim_end_matches(' '),
            format!("line {line:03}"),
            "{status} body text must match the visible bounds without scrollbar glyphs"
        );
    }
}

fn assert_location(text: &str, start: u32, end: u32, status: &str) -> f64 {
    let pattern = regex::Regex::new(r"\[ *(\d+\.\d)%\] L(\d+)-(\d+)/(\d+) (TOP|BOTTOM|SCROLL)\b")
        .expect("valid location pattern");
    let mut matches = pattern.captures_iter(text);
    let caps = matches
        .next()
        .unwrap_or_else(|| panic!("{status} frame lacks a canonical location indicator: {text:?}"));
    assert!(
        matches.next().is_none(),
        "{status} frame must carry only one location indicator: {text:?}"
    );
    assert_eq!(
        (
            caps[2].parse::<u32>().expect("numeric start"),
            caps[3].parse::<u32>().expect("numeric end"),
            caps[4].parse::<u32>().expect("numeric total"),
            &caps[5],
        ),
        (start, end, TOTAL_LINES, status),
        "{status} location indicator must match visible contents: {text:?}"
    );
    let progression: f64 = caps[1].parse().expect("numeric percentage");
    assert!(
        (0.0..=100.0).contains(&progression),
        "{text:?} progression must stay within 0.0%..=100.0%"
    );
    match status {
        "TOP" => assert_eq!(progression, 0.0, "{text:?}"),
        "BOTTOM" => assert_eq!(progression, 100.0, "{text:?}"),
        _ => {}
    }
    progression
}

/// R-007 and R-008 through the standalone CLI, including its own footer.
#[test]
fn test_standalone_location_footer() {
    let fixture = tempfile::tempdir().expect("create standalone viewport fixture");
    let document = fixture.path().join("lines.txt");
    fs::write(&document, numbered_document()).expect("write standalone viewport fixture");
    let mut viewer = pty::Viewer::start(&document, PLAIN_TEXT, 72, HEIGHT);
    let body_rows = u32::from(HEIGHT - 2);
    let mut last_progression = f64::NEG_INFINITY;
    for (keys, start, status) in [
        (&b""[..], 1, "TOP"),
        (b"\x1b[6~", body_rows + 1, "SCROLL"), // PageDown
        (b"G", TOTAL_LINES - body_rows + 1, "BOTTOM"),
    ] {
        let rows = viewer.frame_after(keys);
        let (footer, above_footer) = rows.split_last().expect("standalone footer row");
        let end = start + body_rows - 1;
        assert_body(&above_footer[1..], start..=end, status);
        assert_eq!(
            footer.chars().last(),
            Some(' '),
            "{status} footer must end in natural whitespace: {footer:?}"
        );
        let progression = assert_location(footer, start, end, status);
        assert!(
            progression > last_progression,
            "{status} footer progression {progression} must advance past the previous frame"
        );
        last_progression = progression;
    }
}

/// R-007, R-008 and R-019 through the embedding API, without standalone chrome.
#[test]
fn test_embedded_location_api() {
    let viewport = Viewport {
        top: 0,
        left: 0,
        width: 40,
        height: HEIGHT,
    };
    let mut viewer = DocumentViewer::from_text(
        &numbered_document(),
        ViewerOptions {
            syntax: Some(PLAIN_TEXT.to_owned()),
            show_line_numbers: false,
            theme: "default".to_string(),
            wrap: false,
        },
    );
    let body_rows = u32::from(viewport.height);
    let mut last_progression = f64::NEG_INFINITY;
    for (key, start, status) in [
        (None, 1, "TOP"),
        (Some(KeyCode::PageDown), body_rows + 1, "SCROLL"),
        (
            Some(KeyCode::Char('G')),
            TOTAL_LINES - body_rows + 1,
            "BOTTOM",
        ),
    ] {
        if let Some(key) = key {
            assert_eq!(
                viewer.handle_event(&Event::Key(KeyEvent::new(key, KeyModifiers::NONE))),
                EventOutcome::Handled,
                "{key:?} must be consumed by the embedded viewer"
            );
        }
        let mut buffer = Buffer::empty(Rect::new(0, 0, viewport.width, viewport.height + 1));
        buffer[(0, HEIGHT)].set_symbol("H");
        viewer.render(viewport, &mut buffer);
        assert_eq!(
            buffer[(0, HEIGHT)].symbol(),
            "H",
            "embedded rendering must not overwrite the host footer"
        );
        let rows: Vec<String> = (0..viewport.height)
            .map(|y| {
                (0..viewport.width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect()
            })
            .collect();
        let end = start + body_rows - 1;
        assert_body(&rows, start..=end, status);
        let progression = assert_location(&viewer.location_summary(), start, end, status);
        assert!(
            progression > last_progression,
            "{status} location_summary progression {progression} must advance past the previous frame"
        );
        last_progression = progression;
    }
}
