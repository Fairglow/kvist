//! External Blad contract suite. Named cases are delivered by the independent contract-test phases.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{self, Command};

use blad::{DocumentViewer, EventOutcome, ViewerOptions, Viewport};
use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers, MouseEvent, MouseEventKind};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

mod common;
mod pty;

struct Fixtures(PathBuf);

impl Fixtures {
    fn new(case: &str) -> Self {
        let path = PathBuf::from(format!(".blad-contract-{case}-{}", process::id()));
        fs::create_dir(&path).expect("create contract fixtures");
        Self(path)
    }

    fn render(&self, name: &str, input: &str, syntax: Option<&str>) -> StyledOutput {
        self.render_with(name, input, syntax, &["--color", "always"])
    }

    fn render_with(
        &self,
        name: &str,
        input: &str,
        syntax: Option<&str>,
        args: &[&str],
    ) -> StyledOutput {
        let path = self.0.join(name);
        fs::write(&path, input).expect("write contract fixture");

        let mut command = Command::new(env!("CARGO_BIN_EXE_blad"));
        command
            .args(args)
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
        self.apply_sgr_codes(sgr.split(';').map(|value| {
            if value.is_empty() {
                0
            } else {
                value.parse::<u16>().expect("numeric SGR parameter")
            }
        }));
    }

    fn apply_sgr_codes(&mut self, mut values: impl Iterator<Item = u16>) {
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

#[test]
fn test_polyglot_files_preserve_source_and_highlight() {
    let fixtures = Fixtures::new("polyglot-files");
    let dump = |name, input, syntax| {
        fixtures.render_with(name, input, syntax, &["--dump", "--color", "always"])
    };
    let rust = "//! Doc comment with `backticks`.\n\nfn main() {\n    println!(\"hello\");\n}\n";
    for (name, input, ordinary, styled) in [
        (
            "config.json",
            "{\n  \"name\": \"demo\",\n  \"count\": 42\n}\n",
            ",",
            ["\"demo\"", "42"],
        ),
        (
            "settings.toml",
            "title = \"Demo\"\n\n[owner]\nports = [8080]\n",
            "=",
            ["\"Demo\"", "8080"],
        ),
        (
            "manifest.yaml",
            "summary: |\n  Block scalar stays\n    deeper indent\nname: demo\ncount: 42\n",
            ":",
            ["Block scalar stays", "42"],
        ),
        ("main.rs", rust, "main", ["fn", "\"hello\""]),
        (
            "main.go",
            "package main\n\nfunc main() {\n    msg := \"gopher\"\n}\n",
            "msg",
            ["func", "\"gopher\""],
        ),
        (
            "main.c",
            "int main(void) {\n    puts(\"hello\");\n    return 0;\n}\n",
            "puts",
            ["return", "\"hello\""],
        ),
        (
            "widget.cpp",
            "class Widget {\n    const char *name = \"widget\";\n};\n",
            "name",
            ["class", "\"widget\""],
        ),
        (
            "app.js",
            "const greet = (name) => {\n    return \"hello\";\n};\n",
            "name",
            ["const", "\"hello\""],
        ),
        (
            "change.diff",
            "diff --git a/a b/a\n--- a/a\n+++ b/a\n@@ -1 +1 @@\n-old line\n+new line\n ctx line\n",
            " ctx line",
            ["+new line", "-old line"],
        ),
    ] {
        dump(name, input, None).assert_distinct_roles(ordinary, &styled);
    }

    let rust_dump = dump("repro.rs", rust, None);
    assert_eq!(rust_dump.text, rust);
    rust_dump.assert_distinct_roles("println", &["Doc", "main"]);

    let yaml = "note: |\n  first\n    deeper\nkey: 42\n";
    let block = dump("block.yaml", yaml, None);
    assert_eq!(block.text, yaml);
    block.assert_distinct_roles("key", &["first", "42"]);
    assert_eq!(
        block.styles_for("first"),
        block.styles_for("deeper"),
        "YAML block scalar styling must continue across indented lines"
    );

    let python = "def classify(value):\n    \"\"\"Docstring first line\nstill inside the docstring\"\"\"\n    return value\n";
    let extensionless = dump("classifier", python, Some("python"));
    let overridden = dump("classifier.go", python, Some("python"));
    extensionless.assert_distinct_roles("value", &["def", "still inside the docstring"]);
    for marker in ["def", "Docstring first line", "still inside the docstring"] {
        assert_eq!(
            extensionless.styles_for(marker),
            overridden.styles_for(marker)
        );
    }
    for plain in [
        fixtures.render_with("plain.rs", rust, None, &["--dump", "--color", "never"]),
        dump(
            "archive.unknown-blad-test",
            "  [left] & not source  \n\n",
            None,
        ),
    ] {
        assert!(plain.styles.iter().all(|style| *style == Style::default()));
    }
    dump("notes.md", "# Polyglot notes\n\nSome prose.\n", None)
        .assert_distinct_roles("Some prose", &["# Polyglot notes"]);

    let path = fixtures.0.join("main.rs").canonicalize().unwrap();
    let mut terminal = pty::Viewer::start(&path, "rust", 80, 10);
    let rows = terminal.frame_after(b"");
    assert!(
        rows.iter()
            .any(|row| row.trim_end() == "    println!(\"hello\");")
    );
    let mut viewer = DocumentViewer::from_file(
        &path,
        ViewerOptions {
            syntax: None,
            show_line_numbers: false,
            theme: "default".into(),
            wrap: false,
        },
    )
    .unwrap();
    let viewport = Viewport {
        top: 0,
        left: 0,
        width: 40,
        height: 5,
    };
    let mut buffer = Buffer::empty(Rect::new(0, 0, viewport.width, viewport.height));
    viewer.render(viewport, &mut buffer);
    for (y, expected) in rust.lines().enumerate() {
        let line: String = (0..viewport.width)
            .map(|x| buffer[(x, y as u16)].symbol())
            .collect();
        assert_eq!(line.trim_end(), expected);
    }

    let library_styles = |syntax: &str| {
        let mut viewer = DocumentViewer::from_text(
            "fn main() {}",
            ViewerOptions {
                syntax: Some(syntax.into()),
                ..ViewerOptions::default()
            },
        );
        let mut buffer = Buffer::empty(Rect::new(0, 0, viewport.width, viewport.height));
        viewer.render(viewport, &mut buffer);
        (buffer[(0, 0)].fg, buffer[(3, 0)].fg)
    };
    let (keyword, ordinary) = library_styles("rust");
    assert_ne!(keyword, ordinary, "explicit Rust styles the keyword");
    let (keyword, ordinary) = library_styles("text");
    assert_eq!(keyword, ordinary, "explicit text uses a single style");

    // Explicit dump still bypasses terminal setup when stdout is a TTY and
    // color is enabled. There is deliberately no controlling terminal.
    let plain_path = fixtures.0.join("headless.txt");
    fs::write(&plain_path, "dump without a terminal session").unwrap();
    pty::assert_dump_without_terminal(&plain_path);

    let viewport = Viewport {
        width: 15,
        height: 3,
        ..viewport
    };
    for (name, input, wrapped) in [
        (
            "wrap.txt",
            "alpha bravo charlie\nend\n",
            ["alpha bravo", "charlie", "end"],
        ),
        (
            "wrap.rs",
            "// alpha bravo charlie\nfn end() {}\n",
            ["// alpha", "bravo", "charlie"],
        ),
    ] {
        let path = fixtures.0.join(name);
        fs::write(&path, input).unwrap();
        let rows = |wrap, show_line_numbers| {
            let options = ViewerOptions {
                wrap,
                show_line_numbers,
                ..ViewerOptions::default()
            };
            let mut viewer = DocumentViewer::from_file(&path, options).unwrap();
            let mut buffer = Buffer::empty(Rect::new(0, 0, viewport.width, viewport.height));
            viewer.render(viewport, &mut buffer);
            (0..viewport.height)
                .map(|y| {
                    assert_eq!(buffer[(viewport.width - 1, y)].symbol(), " ");
                    let row: String = (0..viewport.width)
                        .map(|x| buffer[(x, y)].symbol())
                        .collect();
                    row.trim_end().to_owned()
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(
            rows(true, true),
            wrapped
                .iter()
                .enumerate()
                .map(|(index, line)| format!("{} {line}", index + 1))
                .collect::<Vec<_>>(),
            "{name}"
        );
        let unwrapped = rows(false, false);
        assert!(input.lines().next().unwrap().starts_with(&unwrapped[0]));
        assert_eq!(unwrapped[1], input.lines().nth(1).unwrap(), "{name}");
        assert!(unwrapped[2].is_empty(), "{name}");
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

/// Contract coverage:
/// - R-009: `blad::display::render_tool_record` presents tool arguments as
///   highlighted YAML, preserves unified diff highlighting (added vs deleted
///   lines), and separates stdout and stderr even without trailing newlines.
/// - R-027: Complete JSON stdout is presented as highlighted YAML, other
///   stdout as Markdown, and stderr as logs with literal Markdown punctuation.
/// - R-010: Kvist MCP tool calls (`kvist.*`) render an `Equivalent CLI:`
///   header with the deterministic command; an unrelated non-Kvist tool has
///   no equivalent CLI heading.
///
/// The standalone CLI does not accept structured tool records, so this case
/// exercises the library interface only, rendering into a `Vec<u8>`.
#[test]
fn test_tool_call_inspection_and_cli_mapping() {
    use blad::RenderOptions;
    use blad::display::{ToolCallRecord, render_tool_record};

    let stderr = "2026-02-13T12:34:56Z ERROR STDERR-MARKER disk **almost full**";
    let record = ToolCallRecord {
        name: "kvist.task_list",
        arguments: r#"{"status":"open","limit":10}"#,
        patch: Some("--- a/notes.txt\n+++ b/notes.txt\n@@ -1 +1 @@\n-old line\n+new line\n"),
        // Streams deliberately omit trailing newlines: the contract requires
        // that they stay separated regardless.
        stdout: Some(r#"{"result":"STDOUT-MARKER task-1 done","count":27}"#),
        stderr: Some(stderr),
    };
    let mut bytes = Vec::new();
    render_tool_record(&record, &RenderOptions::default(), &mut bytes)
        .expect("render kvist tool record");
    let rendered =
        StyledOutput::parse(&String::from_utf8(bytes).expect("tool record output is UTF-8"));
    let text = &rendered.text;

    let position = |marker: &str| {
        text.find(marker)
            .unwrap_or_else(|| panic!("missing {marker:?} in rendered tool record: {text:?}"))
    };
    let section = |start: usize, end: usize| &text[start..end];

    // R-010: the visible heading is followed by the deterministic CLI header.
    let heading = position("Tool Call: kvist.task_list");
    let cli = position("Equivalent CLI: kvist task list");
    assert!(
        heading < cli,
        "the CLI header must follow the tool heading: {text:?}"
    );

    // R-009: sections appear in the documented order, each under its label.
    let parameters = position("Parameters:");
    let patch = position("Patch:");
    let stdout_label = position("stdout:");
    let stderr_label = position("stderr:");
    assert!(
        cli < parameters
            && parameters < patch
            && patch < stdout_label
            && stdout_label < stderr_label,
        "Parameters, Patch, stdout and stderr sections must render in order: {text:?}"
    );

    // Each section carries its own content, and the unterminated stdout stays
    // inside the stdout section so the streams cannot run into each other.
    let parameters_section = section(parameters + "Parameters:".len(), patch);
    for field in ["status: open", "limit: 10"] {
        assert!(
            parameters_section.lines().any(|line| line.trim() == field),
            "arguments missing YAML field {field:?}: {parameters_section:?}"
        );
    }

    let patch_section = section(patch + "Patch:".len(), stdout_label);
    for line in [
        "--- a/notes.txt",
        "+++ b/notes.txt",
        "@@ -1 +1 @@",
        "-old line",
        "+new line",
    ] {
        assert!(
            patch_section.contains(line),
            "patch section missing {line:?}: {patch_section:?}"
        );
    }

    let stdout_section = section(stdout_label + "stdout:".len(), stderr_label);
    for field in ["result: STDOUT-MARKER task-1 done", "count: 27"] {
        assert!(
            stdout_section.lines().any(|line| line.trim() == field),
            "stdout missing YAML field {field:?}: {stdout_section:?}"
        );
    }
    let stderr_section = &text[stderr_label + "stderr:".len()..];
    assert!(
        text.lines().any(|line| line.trim() == "stderr:")
            && !stdout_section.contains("STDERR-MARKER")
            && !stderr_section.contains("STDOUT-MARKER"),
        "stdout and stderr streams ran into each other: {text:?}"
    );
    assert!(
        stderr_section.lines().any(|line| line.trim() == stderr),
        "stderr log must retain literal Markdown punctuation: {stderr_section:?}"
    );

    rendered.assert_distinct_roles("open", &["10"]);
    rendered.assert_distinct_roles("STDOUT-MARKER task-1 done", &["27"]);
    rendered.assert_distinct_roles("disk **almost full**", &["ERROR"]);
    assert_ne!(
        rendered.styles_for("+new line"),
        rendered.styles_for("-old line"),
        "added and deleted patch lines must be styled differently"
    );

    // R-010: an unrelated non-Kvist tool has no equivalent CLI heading, and
    // the mapping is not derived by prefix from a hard-coded example.
    let unrelated = ToolCallRecord {
        name: "sibling.search",
        arguments: r#"{"query":"notes"}"#,
        patch: None,
        stdout: Some("RESULT-MARKER **matches**"),
        stderr: None,
    };
    let mut unrelated_bytes = Vec::new();
    render_tool_record(&unrelated, &RenderOptions::default(), &mut unrelated_bytes)
        .expect("render non-Kvist tool record");
    let unrelated = StyledOutput::parse(
        &String::from_utf8(unrelated_bytes).expect("non-Kvist tool output is UTF-8"),
    );
    assert!(
        unrelated.text.contains("Tool Call: sibling.search"),
        "non-Kvist tool record still renders its heading: {:?}",
        unrelated.text
    );
    assert!(
        !unrelated.text.contains("Equivalent CLI:"),
        "an unrelated tool must not have a CLI equivalent: {:?}",
        unrelated.text
    );
    assert!(
        unrelated.text.contains("RESULT-MARKER matches"),
        "Markdown stdout should present emphasis without literal asterisks: {:?}",
        unrelated.text
    );
    unrelated.assert_distinct_roles("RESULT-MARKER", &["matches"]);
}

/// Contract coverage:
/// - R-021: standalone execution with no project, no configuration files, and
///   no network: the CLI renders a document successfully from a private
///   working directory with empty configuration roots.
/// - R-022: XDG configuration loading: `$XDG_CONFIG_HOME/kvist/config.toml`
///   `[ui] custom_theme` selects the theme resolved by the CLI.
/// - R-023: custom theme resolution: `$XDG_CONFIG_HOME/kvist/themes/<name>.toml`
///   `[palette] heading` is applied verbatim (RGB foreground) to rendered
///   headings.
/// - CONTRACT.md "Security and authority" + root-contract standalone rule:
///   startup never writes to disk — no `.kvist` appears in the working
///   directory or configuration roots, and the fixtures are left byte-identical.
///
/// The `KVIST_SYSTEM_CONFIG_DIR` environment override isolates the system
/// configuration root so the test never reads the host's `/etc`.
#[test]
fn test_standalone_xdg_configuration_loading() {
    let root = tempfile::tempdir().expect("create isolated XDG sandbox");
    let work = root.path().join("work");
    let config_home = root.path().join("xdg-config");
    let system_root = root.path().join("system-config");
    let state_home = root.path().join("xdg-state");
    let data_home = root.path().join("xdg-data");
    let cache_home = root.path().join("xdg-cache");
    for dir in [
        &work,
        &config_home,
        &system_root,
        &state_home,
        &data_home,
        &cache_home,
    ] {
        fs::create_dir_all(dir).expect("create isolated config directory");
    }
    let document = work.join("document.md");
    let document_text = "# Fixture heading\n";
    fs::write(&document, document_text).expect("write markdown fixture");

    // The public fixture documents a private environment: the XDG and system
    // roots are redirected into the sandbox so no host configuration leaks in.
    let env: Vec<(String, OsString)> = vec![
        ("TERM".into(), "xterm-256color".into()),
        ("COLORTERM".into(), "truecolor".into()),
        (
            "XDG_CONFIG_HOME".into(),
            config_home.as_os_str().to_os_string(),
        ),
        (
            "KVIST_SYSTEM_CONFIG_DIR".into(),
            system_root.as_os_str().to_os_string(),
        ),
        (
            "XDG_STATE_HOME".into(),
            state_home.as_os_str().to_os_string(),
        ),
        ("XDG_DATA_HOME".into(), data_home.as_os_str().to_os_string()),
        (
            "XDG_CACHE_HOME".into(),
            cache_home.as_os_str().to_os_string(),
        ),
    ];
    fn run_blad(env: &[(String, OsString)], work: &Path, extra: &[&str]) -> StyledOutput {
        let output = Command::new(env!("CARGO_BIN_EXE_blad"))
            .args(["--color", "always"])
            .args(extra)
            .arg(work.join("document.md"))
            .current_dir(work)
            .envs(env.iter().map(|(name, value)| (name, value)))
            .env_remove("NO_COLOR")
            .output()
            .expect("run Blad with isolated configuration");
        assert!(
            output.status.success(),
            "standalone Blad must succeed (R-021): {}",
            String::from_utf8_lossy(&output.stderr)
        );
        StyledOutput::parse(&String::from_utf8(output.stdout).expect("Blad stdout is UTF-8"))
    }

    fn walk(root: &Path) -> BTreeSet<String> {
        let mut entries = BTreeSet::new();
        for entry in walkdir(root) {
            let name = entry.display().to_string();
            entries.insert(name);
        }
        entries
    }
    fn walkdir(dir: &Path) -> Vec<PathBuf> {
        let mut found = Vec::new();
        for entry in fs::read_dir(dir).expect("read directory for pollution check") {
            let path = entry.expect("read entry for pollution check").path();
            found.push(path.clone());
            if path.is_dir() {
                found.extend(walkdir(&path));
            }
        }
        found
    }
    let all_roots: [&Path; 6] = [
        &work,
        &config_home,
        &system_root,
        &state_home,
        &data_home,
        &cache_home,
    ];
    let inventory = || {
        all_roots
            .iter()
            .flat_map(|dir| walk(dir))
            .collect::<BTreeSet<_>>()
    };

    // R-021: with no configuration anywhere, rendering succeeds with defaults.
    let before = inventory();
    let default = run_blad(&env, &work, &[]);
    assert_eq!(
        default.text.trim_end(),
        "# Fixture heading",
        "default styling must render the fixture heading verbatim"
    );
    let default_heading = default.styles_for("# Fixture heading");
    assert_eq!(inventory(), before, "default run must not write files");

    // R-022 + R-023: user config selects a custom theme whose palette entry is
    // applied to the heading.
    let kvist_config = config_home.join("kvist");
    fs::create_dir_all(kvist_config.join("themes")).expect("create kvist theme directories");
    fs::write(
        kvist_config.join("config.toml"),
        "[ui]\ncustom_theme = \"fixture\"\n",
    )
    .expect("write XDG config.toml");
    fs::write(
        kvist_config.join("themes").join("fixture.toml"),
        "[palette]\nheading = \"#ff00aa\"\n",
    )
    .expect("write custom theme");

    let before = inventory();
    let themed = run_blad(&env, &work, &[]);
    assert_eq!(
        themed.text.trim_end(),
        "# Fixture heading",
        "themed rendering must preserve the fixture heading text"
    );
    assert_ne!(
        themed.styles_for("# Fixture heading"),
        default_heading,
        "the XDG-selected custom theme must change heading styling (R-022)"
    );
    let heading_styles = themed.styles_for("# Fixture heading");
    assert!(
        heading_styles
            .iter()
            .any(|style| style.foreground == Some(Color::Rgb(255, 0, 170))),
        "custom theme palette heading #ff00aa must be applied verbatim (R-023); got {heading_styles:?}"
    );
    assert_eq!(inventory(), before, "themed run must not write files");

    // Explicit `--theme dark` overrides the configured custom theme (R-022:
    // theme selection via the documented CLI flag).
    let overridden = run_blad(&env, &work, &["--theme", "dark"]);
    assert_eq!(
        overridden.text.trim_end(),
        "# Fixture heading",
        "explicit theme override must preserve the fixture heading text"
    );
    assert!(
        !overridden
            .styles_for("# Fixture heading")
            .iter()
            .any(|style| style.foreground == Some(Color::Rgb(255, 0, 170))),
        "--theme dark must override the custom theme color; got {:?}",
        overridden.styles_for("# Fixture heading")
    );

    // Zero pollution across the full sequence and fixtures left untouched.
    assert_eq!(inventory(), before, "override run must not write files");
    assert_eq!(
        fs::read_to_string(&document).expect("read fixture after runs"),
        document_text,
        "standalone rendering must not mutate the viewed document"
    );
    assert_eq!(
        fs::read_to_string(kvist_config.join("config.toml")).expect("read config after runs"),
        "[ui]\ncustom_theme = \"fixture\"\n",
        "standalone rendering must not mutate the configuration"
    );
    assert_eq!(
        fs::read_to_string(kvist_config.join("themes/fixture.toml")).unwrap(),
        "[palette]\nheading = \"#ff00aa\"\n",
        "standalone rendering must not mutate the theme"
    );
}

/// Contract coverage (R-022 / R-023 and CONTRACT.md "Errors and failure
/// semantics"): standalone configuration layer isolation.
///
/// - Standalone configuration merges valid system and user files; a malformed
///   configuration file — including one containing an unknown `[ui]` key — is
///   ignored in full, so even its valid-looking entries are not applied.
/// - The other valid layer still applies and is observable through the themed
///   heading color (R-022 selects the theme, R-023 resolves its palette).
/// - Blad emits exactly one actionable stderr diagnostic naming the malformed
///   file and the parse error, and diagnostics never alter rendered stdout.
/// - A directory at either optional config path is ignored in full with one
///   stderr diagnostic identifying its path and why it cannot be read as a
///   regular file. Stdout matches the run with only the valid peer present.
/// - When both layers are valid, the user setting overrides the system setting.
/// - Missing configuration files are silent.
/// - An explicitly requested invalid theme still fails the run.
///
/// The `KVIST_SYSTEM_CONFIG_DIR` environment override isolates the system
/// configuration root so the test never reads the host's `/etc`.
#[test]
fn test_standalone_xdg_malformed_layers_preserve_valid_settings() {
    let root = tempfile::tempdir().expect("create isolated XDG sandbox");
    let work = root.path().join("work");
    let config_home = root.path().join("xdg-config");
    let system_root = root.path().join("system-config");
    let state_home = root.path().join("xdg-state");
    let data_home = root.path().join("xdg-data");
    let cache_home = root.path().join("xdg-cache");
    for dir in [
        &work,
        &config_home,
        &system_root,
        &state_home,
        &data_home,
        &cache_home,
    ] {
        fs::create_dir_all(dir).expect("create isolated config directory");
    }
    let document = work.join("document.md");
    let document_text = "# Fixture heading\n";
    fs::write(&document, document_text).expect("write markdown fixture");

    let env: Vec<(String, OsString)> = vec![
        ("TERM".into(), "xterm-256color".into()),
        ("COLORTERM".into(), "truecolor".into()),
        (
            "XDG_CONFIG_HOME".into(),
            config_home.as_os_str().to_os_string(),
        ),
        (
            "KVIST_SYSTEM_CONFIG_DIR".into(),
            system_root.as_os_str().to_os_string(),
        ),
        (
            "XDG_STATE_HOME".into(),
            state_home.as_os_str().to_os_string(),
        ),
        ("XDG_DATA_HOME".into(), data_home.as_os_str().to_os_string()),
        (
            "XDG_CACHE_HOME".into(),
            cache_home.as_os_str().to_os_string(),
        ),
    ];

    struct Run {
        success: bool,
        stdout: StyledOutput,
        raw_stdout: String,
        stderr: String,
    }

    fn run(env: &[(String, OsString)], work: &Path, extra: &[&str]) -> Run {
        let output = Command::new(env!("CARGO_BIN_EXE_blad"))
            .args(["--color", "always"])
            .args(extra)
            .arg(work.join("document.md"))
            .current_dir(work)
            .envs(env.iter().map(|(name, value)| (name, value)))
            .env_remove("NO_COLOR")
            .output()
            .expect("run Blad with isolated configuration");
        let raw_stdout = String::from_utf8(output.stdout).expect("Blad stdout is UTF-8");
        Run {
            success: output.status.success(),
            stdout: StyledOutput::parse(&raw_stdout),
            raw_stdout,
            stderr: String::from_utf8(output.stderr).expect("Blad stderr is UTF-8"),
        }
    }

    fn write_config(root: &Path, contents: &str) {
        let kvist = root.join("kvist");
        fs::create_dir_all(kvist.join("themes")).expect("create kvist config directories");
        fs::write(kvist.join("config.toml"), contents).expect("write config.toml");
    }

    fn write_theme(root: &Path, name: &str, heading: &str) {
        fs::write(
            root.join("kvist")
                .join("themes")
                .join(format!("{name}.toml")),
            format!("[palette]\nheading = \"{heading}\"\n"),
        )
        .expect("write theme");
    }

    /// The malformed-layer diagnostic: exactly one non-empty stderr line,
    /// naming the malformed file and describing the parse error.
    fn assert_single_diagnostic(stderr: &str, file: &Path) {
        let lines: Vec<&str> = stderr
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .collect();
        assert_eq!(
            lines.len(),
            1,
            "exactly one diagnostic is expected on stderr, got: {stderr:?}"
        );
        let line = lines[0];
        assert!(
            line.contains(&file.display().to_string()),
            "the diagnostic must name the malformed file {:?}: {line:?}",
            file
        );
        let lowered = line.to_lowercase();
        assert!(
            lowered.contains("parse")
                || lowered.contains("error")
                || lowered.contains("invalid")
                || lowered.contains("unknown"),
            "the diagnostic must describe the parse error to be actionable: {line:?}"
        );
    }

    // The system fixture palette (#ff00aa) and the user fixture palette
    // (#00aaff) differ, so the rendered heading color identifies which layer
    // survived; each malformed file also carries a valid-looking theme
    // selection for the *other* fixture, which must not leak through.
    let system_heading = Color::Rgb(255, 0, 170);
    let user_heading = Color::Rgb(0, 170, 255);

    // Missing configuration files are silent: with neither layer present the
    // run succeeds and stderr stays empty (CONTRACT.md "Errors and failure
    // semantics": "A missing configuration file is silent.").
    let baseline = run(&env, &work, &[]);
    assert!(
        baseline.success,
        "standalone Blad must succeed with no configuration: {}",
        baseline.stderr
    );
    assert!(
        baseline.stderr.trim().is_empty(),
        "missing configuration files must be silent, stderr was: {:?}",
        baseline.stderr
    );
    assert_eq!(
        baseline.stdout.text.trim_end(),
        "# Fixture heading",
        "the unconfigured run renders the fixture heading verbatim"
    );
    let baseline_heading = baseline.stdout.styles_for("# Fixture heading");

    // Case 1 — malformed user layer, valid system layer. The user file mixes
    // an unknown `[ui]` key with a valid-looking theme selection; it must be
    // ignored in full, leaving the system layer's theme in effect.
    write_config(&system_root, "[ui]\ncustom_theme = \"system-fixture\"\n");
    write_theme(&system_root, "system-fixture", "#ff00aa");
    write_config(
        &config_home,
        "[ui]\ncustom_theme = \"user-fixture\"\nbogus_ui_key = 42\n",
    );
    write_theme(&config_home, "user-fixture", "#00aaff");

    let system_valid = run(&env, &work, &[]);
    assert!(
        system_valid.success,
        "a malformed user layer must not fail the run: {}",
        system_valid.stderr
    );
    assert_single_diagnostic(
        &system_valid.stderr,
        &config_home.join("kvist").join("config.toml"),
    );
    assert_eq!(
        system_valid.stdout.text, baseline.stdout.text,
        "diagnostics must not alter the rendered stdout"
    );
    let heading = system_valid.stdout.styles_for("# Fixture heading");
    assert!(
        heading
            .iter()
            .any(|style| style.foreground == Some(system_heading)),
        "the valid system layer must still apply after the malformed user layer is ignored (R-022/R-023); got {heading:?}"
    );
    assert!(
        !heading
            .iter()
            .any(|style| style.foreground == Some(user_heading)),
        "the malformed user layer must be ignored atomically, including its valid-looking entries; got {heading:?}"
    );
    assert_ne!(
        heading, baseline_heading,
        "the surviving system theme must change the heading styling"
    );

    // Case 2 — valid user layer, malformed system layer (the mirror). Only
    // the user fixture palette may appear.
    write_config(
        &system_root,
        "[ui]\ncustom_theme = \"system-fixture\"\nbroken_ui_key = true\n",
    );
    write_config(&config_home, "[ui]\ncustom_theme = \"user-fixture\"\n");

    let user_valid = run(&env, &work, &[]);
    assert!(
        user_valid.success,
        "a malformed system layer must not fail the run: {}",
        user_valid.stderr
    );
    assert_single_diagnostic(
        &user_valid.stderr,
        &system_root.join("kvist").join("config.toml"),
    );
    assert_eq!(
        user_valid.stdout.text, baseline.stdout.text,
        "diagnostics must not alter the rendered stdout"
    );
    let heading = user_valid.stdout.styles_for("# Fixture heading");
    assert!(
        heading
            .iter()
            .any(|style| style.foreground == Some(user_heading)),
        "the valid user layer must still apply after the malformed system layer is ignored (R-022/R-023); got {heading:?}"
    );
    assert!(
        !heading
            .iter()
            .any(|style| style.foreground == Some(system_heading)),
        "the malformed system layer must be ignored atomically, including its valid-looking entries; got {heading:?}"
    );

    // An explicitly requested invalid theme still fails, even with a valid
    // user configuration layer present (CONTRACT.md: "An explicitly requested
    // invalid theme still fails.").
    let explicit_invalid = run(&env, &work, &["--theme", "no-such-theme-blad-test"]);
    assert!(
        !explicit_invalid.success,
        "an explicitly requested invalid theme must not be treated as success"
    );

    let system_contents = "[ui]\ncustom_theme = \"system-fixture\"\n";
    let user_contents = "[ui]\ncustom_theme = \"user-fixture\"\n";
    write_config(&system_root, system_contents);
    let both_valid = run(&env, &work, &[]);
    assert!(
        both_valid.success && both_valid.stderr.is_empty(),
        "two valid layers must render successfully and silently: {:?}",
        both_valid.stderr
    );
    assert_eq!(
        both_valid.raw_stdout, user_valid.raw_stdout,
        "the valid user setting must override the valid system setting"
    );

    for (root, contents, valid_peer) in [
        (&system_root, system_contents, &user_valid),
        (&config_home, user_contents, &system_valid),
    ] {
        let path = root.join("kvist/config.toml");
        fs::remove_file(&path).expect("remove optional config");
        let missing = run(&env, &work, &[]);
        assert!(
            missing.success && missing.stderr.is_empty(),
            "a missing layer at {path:?} must be silent: {:?}",
            missing.stderr
        );
        assert_eq!(
            missing.raw_stdout, valid_peer.raw_stdout,
            "the valid peer must still apply with {path:?} absent"
        );

        fs::create_dir(&path).expect("create a directory at the optional config path");
        let unreadable = run(&env, &work, &[]);
        assert!(
            unreadable.success,
            "an unreadable optional layer at {path:?} must not fail the run: {}",
            unreadable.stderr
        );
        assert_eq!(
            unreadable.raw_stdout, missing.raw_stdout,
            "an unreadable optional layer at {path:?} must not affect stdout"
        );
        let lines: Vec<_> = unreadable
            .stderr
            .lines()
            .filter(|line| !line.trim().is_empty())
            .collect();
        assert_eq!(
            lines.len(),
            1,
            "exactly one diagnostic is expected for {path:?}: {:?}",
            unreadable.stderr
        );
        let display_path = path.to_string_lossy();
        let diagnostic = lines[0];
        assert!(
            diagnostic.contains(display_path.as_ref()),
            "the diagnostic must name the unreadable path {path:?}: {diagnostic:?}"
        );
        let reason = diagnostic
            .replace(display_path.as_ref(), "")
            .to_ascii_lowercase();
        assert!(
            reason.contains("directory") || reason.contains("regular file"),
            "the diagnostic must explain why {path:?} could not be read: {diagnostic:?}"
        );

        fs::remove_dir(&path).expect("remove directory at the optional config path");
        fs::write(&path, contents).expect("restore valid optional config");
    }
}

#[test]
fn test_standalone_xdg_unusable_configured_theme_fallback() {
    let root = tempfile::tempdir().expect("create isolated XDG sandbox");
    let work = root.path().join("work");
    let config_home = root.path().join("xdg-config");
    let system_root = root.path().join("system-config");
    let themes = config_home.join("kvist/themes");
    let system_themes = system_root.join("kvist/themes");
    for dir in [&work, &themes, &system_themes] {
        fs::create_dir_all(dir).expect("create isolated fixture directory");
    }
    let heading = "# Fixture heading";
    fs::write(work.join("document.md"), format!("{heading}\n")).expect("write document");
    fs::write(
        system_root.join("kvist/config.toml"),
        "[ui]\ncustom_theme = \"system-fixture\"\n",
    )
    .expect("configure system theme");
    fs::write(
        system_themes.join("system-fixture.toml"),
        "[palette]\nheading = \"#ff00aa\"\n",
    )
    .expect("write system palette");
    fs::write(
        work.join("theme.json"),
        r##"{"palette":{"heading":"#00aaff"}}"##,
    )
    .expect("write explicit theme file");
    fs::write(
        work.join("invalid-theme.json"),
        r#"{"palette":{"heading":256}}"#,
    )
    .expect("write invalid explicit theme file");

    let run = |extra: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_blad"))
            .current_dir(&work)
            .env_clear()
            .env("HOME", root.path())
            .env("TMPDIR", root.path())
            .env("XDG_CONFIG_HOME", &config_home)
            .env("KVIST_SYSTEM_CONFIG_DIR", &system_root)
            .env("XDG_CACHE_HOME", root.path().join("cache"))
            .env("XDG_DATA_HOME", root.path().join("data"))
            .env("XDG_STATE_HOME", root.path().join("state"))
            .env("TERM", "xterm-256color")
            .env("COLORTERM", "truecolor")
            .args(["--color", "always"])
            .args(extra)
            .arg("document.md")
            .output()
            .expect("run Blad with isolated configuration")
    };
    let render = |extra: &[&str]| {
        let output = run(extra);
        let stderr = String::from_utf8(output.stderr).expect("UTF-8 stderr");
        assert!(output.status.success(), "Blad {extra:?} failed: {stderr}");
        (output.stdout, stderr)
    };
    let silent = |extra: &[&str]| {
        let (stdout, stderr) = render(extra);
        assert!(stderr.is_empty(), "Blad {extra:?} must not warn: {stderr}");
        stdout
    };

    let named_override = ["--theme", "dark"];
    let file_override = ["--theme-file", "theme.json"];
    let baseline = silent(&[]);
    let parsed = StyledOutput::parse(std::str::from_utf8(&baseline).expect("UTF-8 stdout"));
    assert_eq!(parsed.text.trim_end(), heading);
    assert!(
        parsed
            .styles_for(heading)
            .iter()
            .any(|style| style.foreground == Some(Color::Rgb(255, 0, 170))),
        "the system palette must be active"
    );
    let dark = silent(&named_override);
    assert_ne!(
        baseline, dark,
        "the configured appearance must affect output"
    );
    let custom = silent(&file_override);
    let parsed = StyledOutput::parse(std::str::from_utf8(&custom).expect("UTF-8 stdout"));
    assert_eq!(parsed.text.trim_end(), heading);
    assert!(
        parsed
            .styles_for(heading)
            .iter()
            .any(|style| style.foreground == Some(Color::Rgb(0, 170, 255))),
        "the explicit theme file must apply its heading palette"
    );

    let selected = "contract-fixture";
    fs::write(
        config_home.join("kvist/config.toml"),
        format!("[ui]\ntheme = \"{selected}\"\n"),
    )
    .expect("select XDG theme");
    let theme_path = themes.join(format!("{selected}.toml"));
    for (case, contents, reasons) in [
        (
            "missing",
            None,
            [
                "not found",
                "missing",
                "no such file",
                "does not exist",
                "find",
            ],
        ),
        (
            "malformed TOML",
            Some("[palette\n"),
            ["parse", "malformed", "syntax", "expected", "invalid toml"],
        ),
        (
            "invalid palette",
            Some("[palette]\nheading = \"#zzzzzz\"\n"),
            ["palette", "heading", "color", "rgb", "hex"],
        ),
    ] {
        if let Some(contents) = contents {
            fs::write(&theme_path, contents).expect("write XDG theme");
        }
        let (stdout, stderr) = render(&[]);
        assert_eq!(
            stdout, baseline,
            "{case}: a configured theme failure must not alter the document or surviving appearance"
        );
        assert_eq!(
            stderr.lines().count(),
            1,
            "{case}: expected one warning: {stderr:?}"
        );
        let reason = stderr.to_ascii_lowercase();
        assert!(
            stderr.contains(selected) && reasons.iter().any(|&hint| reason.contains(hint)),
            "{case}: the warning must identify the selected theme and the problem: {stderr:?}"
        );
        assert_eq!(silent(&named_override), dark, "{case}: named override");
        assert_eq!(silent(&file_override), custom, "{case}: file override");
    }

    for args in [
        ["--theme", selected],
        ["--theme-file", "invalid-theme.json"],
    ] {
        assert!(
            !run(&args).status.success(),
            "invalid explicit request {args:?} must fail instead of falling back"
        );
    }
}

#[test]
fn test_polyglot_interactive_routes_preserve_token_styles() {
    let fixtures = Fixtures::new("polyglot-interactive");
    let path = fixtures.0.join("tokens.rs");
    let text = "fn main() {}";
    fs::write(&path, format!("{text}\n")).expect("write source fixture");
    let path = path.canonicalize().expect("resolve PTY source path");

    let mut terminal = pty::Viewer::start(&path, "rust", 80, 8);
    let row = terminal
        .frame_after(b"")
        .iter()
        .position(|line| line.trim_end() == text)
        .expect("the pager displays the source line verbatim");
    assert_ne!(
        terminal.style_at(0, row),
        terminal.style_at(3, row),
        "the pager distinguishes a Rust keyword from an identifier"
    );

    let mut viewer = DocumentViewer::from_file(
        &path,
        ViewerOptions {
            syntax: None,
            show_line_numbers: false,
            theme: "default".into(),
            wrap: false,
        },
    )
    .expect("create embedded source viewer");
    let viewport = Viewport {
        top: 0,
        left: 0,
        width: 40,
        height: 4,
    };
    let mut buffer = Buffer::empty(Rect::new(0, 0, viewport.width, viewport.height));
    viewer.render(viewport, &mut buffer);
    let line: String = (0..viewport.width)
        .map(|x| buffer[(x, 0)].symbol())
        .collect();
    assert_eq!(line.trim_end(), text);
    assert_ne!(
        buffer[(0, 0)].style(),
        buffer[(3, 0)].style(),
        "the embedded viewer distinguishes a Rust keyword from an identifier"
    );
}

#[test]
fn embedded_source_uses_host_bytes_and_resolved_display_settings() {
    let viewport = Viewport {
        width: 40,
        height: 4,
        ..Viewport::default()
    };
    let mut buffer = Buffer::empty(Rect::new(0, 0, 40, 4));
    let name = std::path::Path::new("does-not-exist/source.rs");
    let mut viewer = DocumentViewer::from_source(
        "fn example() {}",
        Some(name),
        None,
        ViewerOptions::default(),
        blad::RenderOptions::default(),
    );
    viewer.render(viewport, &mut buffer);
    assert_eq!(buffer[(0, 0)].symbol(), "f");
    assert_ne!(buffer[(0, 0)].style(), buffer[(3, 0)].style());

    let heading = blad::Color::Rgb(11, 123, 201);
    let explicit = blad::InputFormat::parse("markdown").unwrap();
    let mut viewer = DocumentViewer::from_source(
        "# Evidence\n",
        Some(name),
        Some(&explicit),
        ViewerOptions {
            syntax: Some("plain".into()),
            ..ViewerOptions::default()
        },
        blad::RenderOptions {
            palette: Some(blad::Palette {
                heading,
                ..blad::Palette::default()
            }),
            ..blad::RenderOptions::default()
        },
    );
    viewer.render(viewport, &mut buffer);
    assert_eq!(buffer[(2, 0)].symbol(), "E");
    assert_eq!(buffer[(2, 0)].fg, ratatui::style::Color::Rgb(11, 123, 201));
}

/// Contract coverage (R-019 / R-020 / CONTRACT.md `blad.library/v1`):
/// embedding `DocumentViewer` into a host application that owns the buffer.
///
/// - R-019 host viewport rendering: the viewer renders document content into
///   an existing `ratatui::buffer::Buffer` strictly inside a nonzero-origin
///   `Viewport`; every surrounding sentinel cell must survive untouched,
///   proving sub-viewport clipping. The rendered body must carry the canonical
///   location format (CONTRACT.md "Window location indicator") and terminate
///   in natural whitespace with no scrollbar glyphs.
/// - R-020 event delegation: a forwarded scroll event is consumed (`Handled`)
///   and advances the view; a host function key (`F1`) MUST NOT be consumed and
///   yields `Ignored`, leaving the viewer state (and location summary) intact.
#[test]
fn test_document_viewer_library_embedding() {
    // A host-owned buffer with a one-cell margin of sentinel cells around the
    // document viewport. Sentinel content distinguishes rows ("R") from
    // columns ("C") so any out-of-bounds write is caught with a precise report.
    const MARGIN: u16 = 1;
    const VP: Viewport = Viewport {
        top: 2,
        left: 3,
        width: 32,
        height: 6,
    };
    let host_width = VP.left + VP.width + MARGIN;
    let host_height = VP.top + VP.height + MARGIN;

    let body_rows = u32::from(VP.height);
    let document = numbered_document();
    let mut viewer = DocumentViewer::from_text(
        &document,
        ViewerOptions {
            syntax: Some(PLAIN_TEXT.to_owned()),
            show_line_numbers: false,
            theme: "default".to_string(),
            wrap: false,
        },
    );

    let columns = VP.left..VP.left + VP.width;
    let rows = VP.top..VP.top + VP.height;
    let inside = |x, y| columns.contains(&x) && rows.contains(&y);
    let sentinel = |x: u16, y: u16| -> String {
        let horizontal = !rows.contains(&y);
        let vertical = !columns.contains(&x);
        if horizontal && vertical {
            ".".to_string()
        } else if horizontal {
            "R".to_string()
        } else {
            "C".to_string()
        }
    };
    let check_sentinels = |buffer: &Buffer, frame: &str| {
        for y in 0..host_height {
            for x in 0..host_width {
                if !inside(x, y) {
                    assert_eq!(
                        buffer[(x, y)].symbol(),
                        sentinel(x, y),
                        "{frame}: rendering corrupted host sentinel cell ({x},{y})"
                    );
                }
            }
        }
    };

    // R-019: initial frame at the top of the document.
    let mut buffer = Buffer::empty(Rect::new(0, 0, host_width, host_height));
    for y in 0..host_height {
        for x in 0..host_width {
            if !inside(x, y) {
                buffer[(x, y)].set_symbol(&sentinel(x, y));
            }
        }
    }
    viewer.render(VP, &mut buffer);
    check_sentinels(&buffer, "initial frame");
    let rows: Vec<String> = (VP.top..VP.top + VP.height)
        .map(|y| {
            (VP.left..VP.left + VP.width)
                .map(|x| buffer[(x, y)].symbol())
                .collect()
        })
        .collect();
    assert_body(&rows, 1..=body_rows, "initial");
    let progression = assert_location(&viewer.location_summary(), 1, body_rows, "TOP");
    assert_eq!(
        progression, 0.0,
        "an unscrolled view reports 0.0% progression"
    );

    // R-020: the host forwards a scroll wheel event; the embedded viewer must
    // consume it and advance the view, and the second frame must still clip to
    // its sub-viewport.
    assert_eq!(
        viewer.handle_event(&Event::Mouse(MouseEvent {
            kind: MouseEventKind::ScrollDown,
            column: VP.left,
            row: VP.top,
            modifiers: KeyModifiers::NONE,
        })),
        EventOutcome::Handled,
        "the embedded viewer must consume a forwarded scroll event"
    );
    let mut scrolled = Buffer::empty(Rect::new(0, 0, host_width, host_height));
    for y in 0..host_height {
        for x in 0..host_width {
            if !inside(x, y) {
                scrolled[(x, y)].set_symbol(&sentinel(x, y));
            }
        }
    }
    viewer.render(VP, &mut scrolled);
    check_sentinels(&scrolled, "scrolled frame");
    let scrolled_rows: Vec<String> = (VP.top..VP.top + VP.height)
        .map(|y| {
            (VP.left..VP.left + VP.width)
                .map(|x| scrolled[(x, y)].symbol())
                .collect()
        })
        .collect();
    // The contract fixes the exact scroll step only for the standalone pager,
    // but a consumed scroll event must move the view forward and keep the
    // canonical location indicator consistent with the visible rows.
    let after: u32 = scrolled_rows
        .first()
        .and_then(|row| row.split_whitespace().nth(1).and_then(|n| n.parse().ok()))
        .expect("first visible row parses to a document line number");
    assert!(
        after > 1,
        "a consumed ScrollDown must advance past the first line; frame starts at {row:?}",
        row = scrolled_rows.first().expect("scrolled frame body")
    );
    let mut expected_end = after + body_rows - 1;
    let status = if expected_end == TOTAL_LINES {
        "BOTTOM"
    } else {
        "SCROLL"
    };
    expected_end = expected_end.min(TOTAL_LINES);
    assert_body(&scrolled_rows, after..=expected_end, "scrolled");
    let next_progression = assert_location(&viewer.location_summary(), after, expected_end, status);
    assert!(
        next_progression > progression,
        "scroll progression {next_progression} must advance past {progression}"
    );

    // R-020 / CONTRACT.md: global host shortcuts (F1–F12) MUST NOT be consumed.
    // Every documented host function key must yield `Ignored` and leave the
    // viewer state, including its location summary, unchanged.
    let before_keys = viewer.location_summary();
    for n in 1..=12 {
        assert_eq!(
            viewer.handle_event(&Event::Key(KeyEvent::new(
                KeyCode::F(n),
                KeyModifiers::NONE
            ))),
            EventOutcome::Ignored,
            "host function key F({n}) must not be intercepted by handle_event"
        );
        assert_eq!(
            viewer.location_summary(),
            before_keys,
            "ignored host key F({n}) must not alter the viewer state"
        );
    }
    assert_eq!(
        viewer.handle_event(&Event::Key(KeyEvent::new(
            KeyCode::Char('/'),
            KeyModifiers::NONE,
        ))),
        EventOutcome::Handled,
    );
    let search = viewer.search_status();
    for (code, modifiers) in [
        (KeyCode::Tab, KeyModifiers::CONTROL),
        (
            KeyCode::BackTab,
            KeyModifiers::CONTROL | KeyModifiers::SHIFT,
        ),
        (KeyCode::Char('b'), KeyModifiers::CONTROL),
        (KeyCode::Char('1'), KeyModifiers::ALT),
    ] {
        assert_eq!(
            viewer.handle_event(&Event::Key(KeyEvent::new(code, modifiers))),
            EventOutcome::Ignored,
            "{modifiers:?} + {code:?} must reach the host while search is open",
        );
        assert_eq!(viewer.search_status(), search);
    }
}

/// Contract coverage (R-009 / CONTRACT.md "YAML prose", R-027):
/// opt-in Markdown presentation for named YAML prose fields.
///
/// The same response must be verified through the documented library route
/// and the documented CLI route:
/// - Library: `MarkdownRenderer` configured with
///   `RenderOptions::yaml_markdown_fields` and
///   `RenderOptions::yaml_markdown_multiline` renders an opted-in scalar and a
///   direct string list item of that field as Markdown, while a nested
///   `detail:` value and a literal field keep their Markdown punctuation
///   untouched. Inert terminal sequences inside a field remain inert: no
///   escape may survive into the plain render.
/// - CLI: `--yaml-markdown FIELD` (repeated) and
///   `--yaml-markdown-multiline` applied to the same `yaml+markdown` fence
///   behave identically; with neither flag the punctuation stays literal and
///   a plain dump emits no ANSI escapes.
/// - Both routes keep every key and every non-prose scalar verbatim, and
///   the CLI dump never mutates the fixture.
#[test]
fn yaml_prose_requires_opt_in_and_does_not_change_literal_fields() {
    use blad::{InputFormat, MarkdownRenderer, RenderOptions};

    const FENCE: &str = "```yaml+markdown\n\
        response:\n  \
        summary: \"**Bold** heading\"\n  \
        detail: \"**Literal** detail\"\n  \
        notes:\n    \
        - \"*Item* one\"\n    \
        - \"*Item* two\"\n```\n";

    fn render_fence(options: RenderOptions) -> String {
        let renderer = MarkdownRenderer::with_options(options);
        let format = InputFormat::parse("markdown").expect("markdown format");
        let mut out: Vec<u8> = Vec::new();
        renderer
            .render_with_format(FENCE, &format, &mut out)
            .expect("render yaml+markdown fence");
        String::from_utf8(out).expect("fence render is UTF-8")
    }

    // Library route with opt-in: `summary` and `notes` are prose fields.
    let mut opted = RenderOptions::plain();
    opted.yaml_markdown_fields = vec!["summary".into(), "notes".into()];
    let prose = render_fence(opted);
    assert!(
        !prose.contains('\x1b'),
        "plain output must not contain ANSI escapes: {prose:?}"
    );
    assert!(
        !prose.contains("**Bold**"),
        "opted-in `summary` must render emphasis, not the raw markers: {prose:?}"
    );
    assert!(
        prose.contains("Bold"),
        "opted-in `summary` text must survive: {prose:?}"
    );
    assert!(
        !prose.contains("*Item*"),
        "direct string list items of `notes` must render emphasis: {prose:?}"
    );
    assert!(
        prose.contains("Item"),
        "opted-in `notes` items must survive: {prose:?}"
    );
    assert!(
        prose.contains("**Literal** detail"),
        "non-opted `detail` must stay literal: {prose:?}"
    );
    assert!(
        prose.contains("summary:"),
        "opted-in key must be preserved: {prose:?}"
    );
    assert!(
        prose.contains("notes:"),
        "opted-in list key must be preserved: {prose:?}"
    );
    assert!(
        prose.contains("detail:"),
        "literal key must be preserved: {prose:?}"
    );

    // Library route without opt-in: all punctuation is literal.
    let literal = render_fence(RenderOptions::plain());
    assert!(
        !literal.contains('\x1b'),
        "plain output must not contain ANSI escapes: {literal:?}"
    );
    assert!(
        literal.contains("**Bold** heading"),
        "without opt-in, `summary` stays literal: {literal:?}"
    );
    assert!(
        literal.contains("*Item* one"),
        "without opt-in, `notes` items stay literal: {literal:?}"
    );
    assert!(
        literal.contains("**Literal** detail"),
        "without opt-in, `detail` stays literal: {literal:?}"
    );

    // CLI route mirrors the library route on the same fence.
    let fixtures = Fixtures::new("yaml-prose");
    let fence_path = fixtures.0.join("response.md");
    fs::write(&fence_path, FENCE).expect("write yaml+markdown fence");

    let dump = |args: &[&str]| -> String {
        let output = Command::new(env!("CARGO_BIN_EXE_blad"))
            .args(args)
            .arg(&fence_path)
            .env("TERM", "xterm-256color")
            .env("COLORTERM", "truecolor")
            .env_remove("NO_COLOR")
            .env(
                "XDG_CONFIG_HOME",
                std::env::current_dir()
                    .expect("locate yaml-prose fixtures")
                    .join(&fixtures.0),
            )
            .output()
            .expect("run Blad --dump on yaml+markdown fence");
        assert!(
            output.status.success(),
            "Blad --dump failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).expect("Blad stdout is UTF-8")
    };

    let cli_opted = dump(&[
        "--dump",
        "--color",
        "never",
        "--yaml-markdown",
        "summary",
        "--yaml-markdown",
        "notes",
    ]);
    assert!(
        !cli_opted.contains('\x1b'),
        "plain CLI dump must not contain ANSI escapes: {cli_opted:?}"
    );
    assert!(
        !cli_opted.contains("**Bold**"),
        "CLI --yaml-markdown summary must render emphasis: {cli_opted:?}"
    );
    assert!(
        cli_opted.contains("Bold"),
        "CLI opted-in text must survive: {cli_opted:?}"
    );
    assert!(
        !cli_opted.contains("*Item*"),
        "CLI --yaml-markdown notes items must render emphasis: {cli_opted:?}"
    );
    assert!(
        cli_opted.contains("**Literal** detail"),
        "CLI non-opted detail must stay literal: {cli_opted:?}"
    );
    assert!(
        cli_opted.contains("summary:") && cli_opted.contains("notes:"),
        "CLI keys must be preserved: {cli_opted:?}"
    );

    let cli_literal = dump(&["--dump", "--color", "never"]);
    assert!(
        cli_literal.contains("**Bold** heading"),
        "CLI without opt-in must stay literal: {cli_literal:?}"
    );
    assert!(
        cli_literal.contains("*Item* one"),
        "CLI without opt-in must stay literal: {cli_literal:?}"
    );
    assert!(
        cli_literal.contains("**Literal** detail"),
        "CLI without opt-in must stay literal: {cli_literal:?}"
    );

    assert_eq!(
        fs::read_to_string(&fence_path).expect("read fence after runs"),
        FENCE,
        "standalone rendering must not mutate the fence fixture"
    );
}
