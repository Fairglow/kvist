use super::{MarkdownRenderer, render_markdown};

/// Strip ANSI escape codes from a string.
fn strip_ansi(s: &str) -> String {
    let mut result = String::new();
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            // Skip ESC sequence until 'm'
            for nc in chars.by_ref() {
                if nc == 'm' {
                    break;
                }
            }
        } else {
            result.push(c);
        }
    }
    result
}

fn render(md: &str) -> String {
    let mut buf = Vec::new();
    render_markdown(md, &mut buf).unwrap();
    String::from_utf8(buf).unwrap()
}

fn render_width(md: &str, width: usize) -> String {
    let mut buf = Vec::new();
    let mut renderer = MarkdownRenderer::new();
    renderer.set_width(Some(width));
    renderer.render_markdown(md, &mut buf).unwrap();
    String::from_utf8(buf).unwrap()
}

#[test]
fn test_render_basic() {
    let md = "# Hello\n\nThis is **bold** text.";
    let output = render(md);
    // The heading is bold (SGR 1) and blue (34).
    assert!(
        output.contains("\x1b[1m"),
        "heading must be bold: {output:?}"
    );
    assert!(
        output.contains("\x1b[34m"),
        "heading must be blue: {output:?}"
    );
    // The bold span is bold (SGR 1) and the word "bold" is present.
    assert!(output.contains("bold"));
    let plain = strip_ansi(&output);
    assert!(plain.contains("# Hello"));
    assert!(plain.contains("This is"));
}

#[test]
fn test_render_list() {
    let md = "- Item 1\n- Item 2";
    let output = render(md);
    // Each item is a yellow (33) bullet.
    let bullet_count = output.matches("\x1b[33m•").count();
    assert_eq!(
        bullet_count, 2,
        "both items must be yellow bullets: {output:?}"
    );
    assert!(output.contains("Item 1"));
    assert!(output.contains("Item 2"));
}

#[test]
fn test_render_table() {
    let md = "| Col1 | Col2 |\n|------|------|\n| A | B |\n| C | D |";
    let output = render(md);
    assert!(output.contains("Col1"));
    assert!(output.contains("Col2"));
    assert!(output.contains("A"));
    assert!(output.contains("B"));
    assert!(output.contains("C"));
    assert!(output.contains("D"));
    let lines: Vec<&str> = output.lines().collect();
    // Header + 2 data rows + trailing blank = 4 lines.
    assert!(lines.len() >= 4);
}

#[test]
fn test_table_header_is_reverse_video() {
    // The header row is a full reverse video (SGR 7); data rows are not.
    let md = "| Col1 | Col2 |\n|------|------|\n| A | B |";
    let output = render(md);
    let lines: Vec<&str> = output.lines().collect();
    assert!(
        lines[0].contains("\x1b[7m"),
        "header must be reverse video, got: {:?}",
        lines[0]
    );
    assert!(
        !lines[1].contains("\x1b[7m"),
        "data row must not be reverse video, got: {:?}",
        lines[1]
    );
}

#[test]
fn test_table_zebra_striping_alternates() {
    // Even data rows (0, 2, …) carry the subtle tint; odd data rows (1, 3, …)
    // stay on the plain panel background. The tint differs by mode.
    let md = "| C1 | C2 |\n|----|----|\n| A | B |\n| C | D |\n| E | F |";
    let mut buf = Vec::new();
    let mut renderer = MarkdownRenderer::new();
    renderer.set_background(super::TerminalBg::Dark);
    renderer.render_markdown(md, &mut buf).unwrap();
    let output = String::from_utf8(buf).unwrap();
    let lines: Vec<&str> = output.lines().collect();
    // Header at 0, data rows at 1 (tint), 2 (plain), 3 (tint), then blank.
    assert!(
        lines[1].contains("\x1b[48;5;235m"),
        "first data row must carry the dark tint, got: {:?}",
        lines[1]
    );
    assert!(
        !lines[2].contains("\x1b[48;5;235m"),
        "second data row must be on the plain panel, got: {:?}",
        lines[2]
    );
    assert!(
        lines[3].contains("\x1b[48;5;235m"),
        "third data row must carry the dark tint, got: {:?}",
        lines[3]
    );
}

#[test]
fn test_from_panel_rgb_classifies_luminance() {
    // The luminance midpoint is 0x7f (127): at or above is light, below is dark.
    assert_eq!(
        super::TerminalBg::from_panel_rgb(255, 255, 255),
        super::TerminalBg::Light
    );
    assert_eq!(
        super::TerminalBg::from_panel_rgb(0, 0, 0),
        super::TerminalBg::Dark
    );
    assert_eq!(
        super::TerminalBg::from_panel_rgb(127, 127, 127),
        super::TerminalBg::Light
    );
    assert_eq!(
        super::TerminalBg::from_panel_rgb(126, 126, 126),
        super::TerminalBg::Dark
    );
    assert_eq!(
        super::TerminalBg::from_panel_rgb(200, 200, 200),
        super::TerminalBg::Light
    );
    assert_eq!(
        super::TerminalBg::from_panel_rgb(50, 50, 50),
        super::TerminalBg::Dark
    );
}

#[test]
fn test_link_renders_text_not_url() {
    // A markdown link renders the link text, not the URL. The URL is not
    // emitted as visible text (it is the destination, not the content).
    let output = strip_ansi(&render("[Kvist](https://kvist.example)"));
    assert!(
        output.contains("Kvist"),
        "link text must be rendered: {output:?}"
    );
    assert!(
        !output.contains("https://kvist.example"),
        "link URL must not be emitted as visible text: {output:?}"
    );
}

#[test]
fn test_strikethrough_is_styled() {
    // Strikethrough content is wrapped in SGR 9 (strikethrough).
    let output = render("a ~~gone~~ b");
    assert!(
        output.contains("\x1b[9m"),
        "strikethrough must be styled: {output:?}"
    );
    assert!(output.contains("gone"));
}

#[test]
fn test_tasklist_items_are_bulleted() {
    let output = render("- [x] done\n- [ ] todo");
    assert_eq!(
        output.matches('•').count(),
        2,
        "both items must be bulleted"
    );
    assert!(output.contains("done"));
    assert!(output.contains("todo"));
    let text = strip_ansi(&output);
    assert!(text.contains("[x] done"), "{text}");
    assert!(text.contains("[ ] todo"), "{text}");
    let mut plain = Vec::new();
    MarkdownRenderer::with_options(crate::RenderOptions::plain())
        .render_markdown("- [X] done\n- [ ] todo", &mut plain)
        .unwrap();
    assert_eq!(
        String::from_utf8(plain).unwrap(),
        "• [x] done\n• [ ] todo\n"
    );
}

#[test]
fn test_render_table_with_code() {
    let md = "| File | Count |\n|------|-------|\n| `A` | 1 |\n| `B` | 2 |";
    let output = render(md);
    assert!(output.contains("File"));
    assert!(output.contains("Count"));
    // Inline code cells are reverse-video (SGR 7).
    assert!(
        output.contains("\x1b[7m"),
        "inline code must be reverse video: {output:?}"
    );
    assert!(output.contains("A"));
    assert!(output.contains("B"));
    let lines: Vec<&str> = output.lines().collect();
    assert!(lines.len() >= 4);
}

#[test]
fn test_heading_levels() {
    let md = "# H1\n## H2\n### H3\n#### H4";
    let rendered = render(md);
    // Every heading is blue (34) and bold (1).
    assert!(rendered.contains("\x1b[34m"));
    assert!(rendered.contains("\x1b[1m"));
    let output = strip_ansi(&rendered);
    assert!(output.contains("# H1"));
    assert!(output.contains("## H2"));
    assert!(output.contains("### H3"));
    assert!(output.contains("#### H4"));
}

#[test]
fn test_horizontal_rule() {
    let md = "Before\n\n---\n\nAfter";
    let output = render(md);
    // The rule is a run of ─ characters, dimmed (90), spanning the terminal width.
    assert!(
        output.contains("\x1b[90m"),
        "rule must be dimmed: {output:?}"
    );
    assert!(output.contains("─"), "rule must be drawn: {output:?}");
    let rule_line = output
        .lines()
        .find(|l| l.contains("─"))
        .expect("a rule line must exist");
    let rule_width = unicode_width::UnicodeWidthStr::width(strip_ansi(rule_line).as_str());
    assert_eq!(
        rule_width, 80,
        "rule must span the terminal width: {rule_line:?}"
    );
}

#[test]
fn test_gfm_alerts() {
    // Each alert kind carries its own color: NOTE=96, TIP=92, IMPORTANT=95,
    // WARNING=93, CAUTION=91. The label is emitted with that color.
    let note = render("> [!NOTE]\n> This is a note");
    assert!(note.contains("[NOTE]"), "note label must render: {note:?}");
    assert!(
        note.contains("\x1b[96m"),
        "note must use the NOTE color, got: {note:?}"
    );
    let warning = render("> [!WARNING]\n> Careful");
    assert!(warning.contains("[WARNING]"));
    assert!(
        warning.contains("\x1b[93m"),
        "warning must use the WARNING color, got: {warning:?}"
    );
    // A plain blockquote (no alert label) is dimmed (90), not an alert color.
    let quote = render("> just a quote");
    assert!(
        quote.contains("\x1b[90m"),
        "plain quote must be dimmed: {quote:?}"
    );
    assert!(!quote.contains("[NOTE]"));
}

#[test]
fn test_footnotes() {
    let md = "Text with footnote[^1].\n\n[^1]: Footnote definition";
    let output = render(md);
    // The footnote reference is a superscript marker (¹) in the footnote
    // color, sharing the exact tag of its definition.
    assert!(
        output.contains("\x1b[96m¹"),
        "footnote reference must be a superscript in the footnote color: {output:?}"
    );
    // The definition line is prefixed with the same tag and rendered dimmed.
    assert!(
        strip_ansi(&output).contains("¹ Footnote definition"),
        "footnote definition must be prefixed with the reference tag: {output:?}"
    );
    assert!(
        output.contains("\x1b[90m"),
        "footnote definition must be dimmed: {output:?}"
    );
}

#[test]
fn test_superscript_and_subscript_use_whole_span_projection() {
    assert_eq!(strip_ansi(&render("^b^")).trim(), "^(b)");
    assert_eq!(strip_ansi(&render("~c~")).trim(), "_(c)");
    let inline = strip_ansi(&render("H~2~O and E=mc^2^"));
    assert_eq!(
        inline.trim(),
        "H₂O and E=mc²",
        "adjacent scripts must preserve adjacency: {inline:?}"
    );
}

#[test]
fn test_inline_math_projects_the_admitted_grammar() {
    let output = strip_ansi(&render("The formula is $E=mc^2$ here"));
    assert_eq!(output.trim(), "The formula is E=mc² here");
}

#[test]
fn test_display_math_preserves_fraction_grouping() {
    let output = strip_ansi(&render("$$\\frac{1}{2}$$"));
    assert_eq!(output.trim(), "(1)/(2)");
}

#[test]
fn test_autolinks() {
    // Angle-bracket autolinks are parsed into Link(Autolink) events and render
    // the URL as the link text. A bare URL is NOT an autolink; it is plain text.
    let output = strip_ansi(&render("Visit <https://example.com> for more"));
    assert!(
        output.contains("https://example.com"),
        "autolink URL must be rendered: {output:?}"
    );
    // The surrounding prose is preserved around the link.
    assert!(output.contains("Visit"));
    assert!(output.contains("for more"));
}

#[test]
fn test_mermaid_block_is_processed() {
    let output = render("```mermaid\ngraph TD\n    A --> B\n```");
    assert!(output.contains('┌') && output.contains('└'), "{output:?}");
    assert!(output.contains('A') && output.contains('B'), "{output:?}");
    assert!(
        !output.contains("A --> B") && !output.contains("placeholder"),
        "{output:?}"
    );
}

#[test]
fn syntax_assets_are_shared_across_repeated_and_cloned_renderers() {
    let (syntaxes, themes) = super::syntax_assets();
    let mut renderer = MarkdownRenderer::new();
    for background in [super::TerminalBg::Dark, super::TerminalBg::Light] {
        renderer.set_background(background);
        renderer
            .clone()
            .render_markdown("```rust\nlet x = 1;\n```", &mut Vec::new())
            .unwrap();
        let (next_syntaxes, next_themes) = super::syntax_assets();
        assert!(std::ptr::eq(syntaxes, next_syntaxes));
        assert!(std::ptr::eq(themes, next_themes));
    }
}

#[test]
fn test_heading_blank_line() {
    // Heading followed by paragraph with blank line in source should have
    // blank line in output
    let md = "# Heading\n\nParagraph";
    let output = strip_ansi(&render(md));
    let lines: Vec<&str> = output.lines().collect();
    // Find heading line
    let heading_idx = lines.iter().position(|l| l.contains("# Heading"));
    assert!(heading_idx.is_some());
    let heading_idx = heading_idx.unwrap();
    // Next line should be blank
    assert!(heading_idx + 1 < lines.len());
    assert!(lines[heading_idx + 1].is_empty());
}

#[test]
fn test_paragraph_blank_line() {
    // Two paragraphs should have blank line between them
    let md = "Para 1\n\nPara 2";
    let output = render(md);
    let lines: Vec<&str> = output.lines().collect();
    // Find "Para 1" line
    let para1_idx = lines.iter().position(|l| l.contains("Para 1"));
    assert!(para1_idx.is_some());
    let para1_idx = para1_idx.unwrap();
    // Next line should be blank
    assert!(para1_idx + 1 < lines.len());
    assert!(lines[para1_idx + 1].is_empty());
}

#[test]
fn test_table_width_adaptive() {
    // Table should adapt to terminal width
    let md = "| Col1 | Col2 |\n|------|------|\n| A | B |";
    let output = render_width(md, 40);
    // Check that table renders without error
    assert!(output.contains("Col1"));
    assert!(output.contains("Col2"));
}

#[test]
fn test_table_narrow_terminal() {
    // Table should wrap cells when terminal is narrow
    let md = "| Short | Very Long Column Header That Should Wrap |\n|-------|------------------------------------------|\n| A     | B                                        |";
    let output = render_width(md, 30);
    let plain = strip_ansi(&output);
    let lines: Vec<&str> = plain.lines().collect();

    // Only the long header's own wrapped text sets its aspect floor.
    let header_height = output
        .lines()
        .take_while(|line| line.starts_with("\x1b[7m"))
        .count();
    let widths: Vec<_> = lines[0]
        .split(" | ")
        .map(unicode_width::UnicodeWidthStr::width)
        .collect();
    assert_eq!(widths[0], "Short".len());
    assert!(widths[1] >= 4 * header_height);
    assert!(lines[0].len() <= 30);

    // The long header must be present in the output, wrapped across lines.
    assert!(plain.contains("Very Long"));
    assert!(plain.contains("Header"));

    // The short column remains intact, including beside a taller cell.
    let joined: String = lines
        .iter()
        .map(|l| {
            // Take the first column of each line.
            match l.find(" | ") {
                Some(pos) => &l[..pos],
                None => l,
            }
        })
        .collect::<Vec<_>>()
        .join("");
    assert!(
        joined.contains("Short"),
        "Short column must be recoverable from wrapped chunks, got {:?}",
        joined
    );
}

#[test]
fn test_no_extra_blank_at_start() {
    // No blank line before first heading
    let md = "# First Heading\n\nContent";
    let output = strip_ansi(&render(md));
    // First line should be the heading, not blank
    let lines: Vec<&str> = output.lines().collect();
    assert!(!lines.is_empty());
    assert!(lines[0].contains("# First Heading"));
}

#[test]
fn test_rendered_starts_at_line_one() {
    // Verify rendered output starts at line 1 with content, not blank lines
    let md = "# Title\n\nBody paragraph.\n\n- Item 1\n- Item 2\n\n| Col | Val |\n|-----|-----|\n| A | 1 |";
    let output = strip_ansi(&render(md));
    let lines: Vec<&str> = output.lines().collect();

    // First line should be the heading
    assert!(!lines.is_empty());
    assert!(
        lines[0].contains("# Title"),
        "First line should be heading, got: {}",
        lines[0]
    );

    // Find where body content starts
    let body_idx = lines.iter().position(|l| l.contains("Body paragraph"));
    assert!(body_idx.is_some(), "Body paragraph not found");
    // Should be at line index 2 (heading, blank, body)
    assert_eq!(
        body_idx.unwrap(),
        2,
        "Body should be at index 2, got {:?}",
        body_idx
    );
}

#[test]
fn test_soft_wrap_paragraphs() {
    // Verify long paragraphs are wrapped at terminal width
    let md = "This is a very long paragraph that should be wrapped at the terminal width when the text exceeds the available space. It should wrap at word boundaries to maintain readability. The wrapping should happen automatically based on the terminal width setting.";
    let output = render_width(md, 40);
    let lines: Vec<&str> = output.lines().collect();
    // Should be wrapped into multiple lines
    assert!(
        lines.len() > 1,
        "Long paragraph should be wrapped into multiple lines"
    );
    // Each line should be at most 40 chars (approximately, ignoring ANSI codes)
    for line in &lines {
        let clean = strip_ansi(line);
        assert!(clean.len() <= 40, "Line too long: {} chars", clean.len());
    }
}

#[test]
fn test_no_wrap_code_blocks() {
    // Verify code blocks are not wrapped
    let md = "```hemlock\nlet x = 1;\nlet y = 2;\nlet z = x + y;\n```";
    let output = render_width(md, 40);
    let lines: Vec<&str> = output.lines().collect();
    // Should have 3 code lines
    let code_lines: Vec<&str> = lines
        .iter()
        .filter(|l| l.contains("let"))
        .copied()
        .collect();
    assert_eq!(code_lines.len(), 3, "Should have 3 code lines");
}

#[test]
fn test_wrap_preserves_indentation() {
    // Verify wrapped list items are indented
    let md = "- This is a long list item that should wrap to the next line with proper indentation";
    let output = render_width(md, 40);
    let lines: Vec<&str> = output.lines().collect();
    // Find the bullet point
    let bullet_idx = lines.iter().position(|l| l.contains("•"));
    assert!(bullet_idx.is_some());
    let bullet_idx = bullet_idx.unwrap();
    // Next line (wrapped part) should be indented
    assert!(bullet_idx + 1 < lines.len());
    let wrapped = lines[bullet_idx + 1];
    assert!(
        wrapped.starts_with("  ") || wrapped.starts_with("    "),
        "Long item should wrap"
    );
}

/// Render at a fixed width and explicit background mode, returning the raw
/// ANSI output (unstripped) so tests can inspect the emitted SGR codes.
fn render_width_bg(md: &str, width: usize, bg: super::TerminalBg) -> String {
    let mut buf = Vec::new();
    let mut renderer = MarkdownRenderer::new();
    renderer.set_width(Some(width));
    renderer.set_background(bg);
    renderer.render_markdown(md, &mut buf).unwrap();
    String::from_utf8(buf).unwrap()
}

#[test]
fn test_code_panel_background_is_mode_appropriate() {
    // Dark mode uses the dark code panel (256-color index 236 = #262626);
    // light mode uses the light code panel (index 254 = #e4e4e4). The
    // background is applied per line, not taken from the syntect theme.
    let dark = render_width_bg("```rust\nlet x = 1;\n```", 40, super::TerminalBg::Dark);
    assert!(
        dark.contains("\x1b[48;5;236m"),
        "dark code block must carry the dark panel background"
    );
    let light = render_width_bg("```rust\nlet x = 1;\n```", 40, super::TerminalBg::Light);
    assert!(
        light.contains("\x1b[48;5;254m"),
        "light code block must carry the light panel background"
    );
    // The syntect theme's own per-token truecolor background (48;2;...) must
    // not leak through: the panel is a single 256-color background per line.
    assert!(
        !dark.contains("48;2;") && !light.contains("48;2;"),
        "the syntect theme background must not be emitted"
    );
}

#[test]
fn test_code_panel_background_reaches_right_edge() {
    // Every code line — including blank lines inside the block — must be
    // padded to the terminal width so the background spans the whole line.
    let output = render_width_bg(
        "```text\nshort\n\nlonger line of text\n```",
        20,
        super::TerminalBg::Dark,
    );
    for line in output.lines() {
        if line.contains("\x1b[48;5;236m") {
            let clean = strip_ansi(line);
            let w = unicode_width::UnicodeWidthStr::width(clean.as_str());
            assert_eq!(
                w, 20,
                "backgrounded code line must span the full width, got {} ({} chars)",
                w, clean
            );
        }
    }
}

#[test]
fn test_code_block_preserves_syntect_foreground() {
    // The syntect theme must still color the tokens: the output keeps
    // per-token truecolor foreground codes (38;2;...) alongside the panel
    // background. A highlighted line has at least one 38;2;... code.
    let output = render_width_bg("```rust\nlet x = 1;\n```", 40, super::TerminalBg::Dark);
    assert!(
        output.contains("38;2;"),
        "syntect foreground colors must be preserved in code blocks"
    );
}

#[test]
fn test_code_block_blank_line_keeps_background() {
    // A blank line inside a fenced block is still part of the panel and must
    // carry the background (via padding) rather than being a bare empty line.
    let output = render_width_bg("```text\nalpha\n\nbeta\n```", 12, super::TerminalBg::Dark);
    let lines: Vec<&str> = output.lines().collect();
    // The blank line sits between "alpha" and "beta"; it must carry the panel
    // background, not be a truly empty line.
    let blank = lines
        .iter()
        .position(|l| strip_ansi(l).trim().is_empty() && !l.is_empty())
        .unwrap_or_else(|| {
            panic!(
                "expected a padded blank line inside the code block, got: {:?}",
                lines.iter().map(|l| strip_ansi(l)).collect::<Vec<_>>()
            )
        });
    assert!(
        lines[blank].contains("\x1b[48;5;236m"),
        "the blank line must carry the panel background"
    );
}

#[test]
fn render_output_keeps_unified_diff_sections_on_separate_lines() {
    // A raw unified diff arriving as tool output must not fall
    // through to Markdown parsing, which joins its lines into one
    // prose paragraph and garbles the removed/added sections —
    // especially when the removed section's last line has no
    // trailing newline in the underlying file.
    let diff = "--- a/x.rs\n+++ b/x.rs\n@@ -1,2 +1,2 @@\n line1\n-old line\n\\ No newline at end of file\n+new line\n\\ No newline at end of file\n";
    let mut buf = Vec::new();
    super::MarkdownRenderer::new()
        .render_output(diff, &mut buf)
        .unwrap();
    let plain = strip_ansi(&String::from_utf8(buf).unwrap());
    assert!(
        plain.lines().any(|line| line == "-old line"),
        "removed line must be on its own line: {plain:?}"
    );
    assert!(
        plain.lines().any(|line| line == "+new line"),
        "added line must be on its own line: {plain:?}"
    );
    assert!(
        plain
            .lines()
            .any(|line| line == "\\ No newline at end of file"),
        "no-newline marker must be on its own line: {plain:?}"
    );
    assert!(
        !plain.contains("-old line\\ No newline") && !plain.contains("+new line\\ No newline"),
        "sections must not merge: {plain:?}"
    );
}

#[test]
fn render_output_keeps_diff_after_header_on_separate_lines_with_correct_colours() {
    // A diff embedded in tool output after a short header line must not
    // fall through to Markdown parsing, which joins every line into one
    // prose paragraph and paints added lines with the removed colour.
    let diff = "Edited src/main.rs:\n--- a/src/main.rs\n+++ b/src/main.rs\n@@ -1,2 +1,2 @@\n-old line\n\\ No newline at end of file\n+new line\n\\ No newline at end of file\n";
    let mut buf = Vec::new();
    super::MarkdownRenderer::new()
        .render_output(diff, &mut buf)
        .unwrap();
    let raw = String::from_utf8(buf).unwrap();
    let plain = strip_ansi(&raw);
    assert!(
        plain.lines().any(|line| line == "-old line"),
        "removed line must be on its own line: {plain:?}"
    );
    assert!(
        plain.lines().any(|line| line == "+new line"),
        "added line must be on its own line: {plain:?}"
    );
    assert!(
        !plain.contains("-old line\\ No newline") && !plain.contains("+new line\\ No newline"),
        "sections must not merge: {plain:?}"
    );
    // The added line must carry the addition (green) style, not the
    // deletion (red) style of the preceding removed line.
    let added = raw
        .lines()
        .find(|line| strip_ansi(line).contains("+new line"))
        .expect("added line present");
    assert!(
        added.contains("\x1b[32m") && !added.contains("\x1b[31m"),
        "added line must be styled green, not red: {added:?}"
    );
    let removed = raw
        .lines()
        .find(|line| strip_ansi(line).contains("-old line"))
        .expect("removed line present");
    assert!(
        removed.contains("\x1b[31m") && !removed.contains("\x1b[32m"),
        "removed line must be styled red, not green: {removed:?}"
    );
    // The addition must not be appended to the last removed line.
    assert!(
        !raw.contains("-old line\x1b[0m+new line") && !raw.contains("-old line+new line"),
        "added line must not join the removed line: {raw:?}"
    );
}

#[test]
fn render_output_diff_with_no_newline_marker_keeps_sections_separated() {
    // The `\\ No newline at end of file` marker belongs to the line it
    // follows; it must not merge the removed and added sections.
    let diff = "diff --git a/x.rs b/x.rs\n--- a/x.rs\n+++ b/x.rs\n@@ -1,2 +1,2 @@\n-old line\n\\ No newline at end of file\n+new line\n\\ No newline at end of file\n";
    let mut buf = Vec::new();
    super::MarkdownRenderer::new()
        .render_output(diff, &mut buf)
        .unwrap();
    let raw = String::from_utf8(buf).unwrap();
    let plain = strip_ansi(&raw);
    assert_eq!(
        plain.lines().collect::<Vec<_>>(),
        vec![
            "diff --git a/x.rs b/x.rs",
            "--- a/x.rs",
            "+++ b/x.rs",
            "@@ -1,2 +1,2 @@",
            "-old line",
            "\\ No newline at end of file",
            "+new line",
            "\\ No newline at end of file",
        ],
        "every diff line, including no-newline markers, must be on its own line: {plain:?}"
    );
}
