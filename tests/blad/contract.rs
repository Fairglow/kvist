//! External Blad contract suite. Named cases are delivered by the independent contract-test phases.

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;
use std::process::{self, Command};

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
fn test_diff_and_log_highlighting() {
    let fixtures = Fixtures::new("diff-log");
    let patch = fixtures.render(
        "change.patch",
        "diff --git a/demo.txt b/demo.txt\n--- a/demo.txt\n+++ b/demo.txt\n\
         @@ -1,2 +1,2 @@\n-old value\n+new value\n context\n",
        None,
    );
    for header in ["--- a/demo.txt", "+++ b/demo.txt"] {
        patch.assert_distinct_roles(
            " context",
            &[header, "@@ -1,2 +1,2 @@", "+new value", "-old value"],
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
    log.assert_distinct_roles(
        "service failed",
        &["2026-02-13T10:20:30Z", "ERROR", "WARN", "INFO", "DEBUG"],
    );
}
