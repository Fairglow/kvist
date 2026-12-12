mod common;

use common::{Deadline, scaled_secs, timeout};
use std::process::Command;

fn blad() -> Command {
    Command::new(env!("CARGO_BIN_EXE_blad"))
}

#[test]
fn yaml_prose_requires_opt_in_and_does_not_change_literal_fields() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("response.yaml");
    let source = concat!(
        "result:\n",
        "- path: 'a/**literal**.md'\n",
        "  message: '**Rendered** and `literal code`'\n",
        "  report: |-\n",
        "    First paragraph.\n\n",
        "    - **Second**\n",
        "  log: |-\n",
        "    **raw**\n",
        "    # not a heading\n",
        "  warnings: ['**Read** this']\n",
        "  intact: BLAD_YAML_PROSE_0_0\n",
        "  count: 2\n",
        "  ready: false\n",
        "  terminal: \"\\e]52;c;payload\\a\"\n",
    );
    std::fs::write(&path, source).unwrap();
    let render = |args: &[&str]| {
        let output = blad().arg("--dump").args(args).arg(&path).output().unwrap();
        assert!(output.status.success(), "{:?}", output.stderr);
        String::from_utf8(output.stdout).unwrap()
    };
    assert_eq!(render(&[]), source);
    let displayed = render(&[
        "--yaml-markdown",
        "message",
        "--yaml-markdown",
        "report",
        "--yaml-markdown",
        "warnings",
        "--yaml-markdown",
        "terminal",
    ]);
    assert!(
        displayed.contains("    Rendered and literal code"),
        "{displayed}"
    );
    assert!(
        displayed.contains("    First paragraph.") && displayed.contains("Second"),
        "{displayed}"
    );
    assert!(displayed.contains("Read this"), "{displayed}");
    assert!(
        displayed.contains("a/**literal**.md") && displayed.contains("**raw**"),
        "{displayed}"
    );
    assert!(
        displayed.contains("BLAD_YAML_PROSE_0_0") && displayed.contains("ready: false"),
        "{displayed}"
    );
    assert!(
        !displayed.contains('\x1b') && !displayed.contains("**Rendered**"),
        "{displayed}"
    );

    let markdown = temp.path().join("response.md");
    std::fs::write(
        &markdown,
        concat!(
            "---\nmessage: '**frontmatter**'\n---\n\n",
            "```yaml\nresult:\n  message: '**ordinary**'\n```\n\n",
            "````yaml+markdown\nresult:\n  message: '**fenced**'\n",
            "  path: a/**literal**.md\n````\n",
        ),
    )
    .unwrap();
    let display = blad()
        .args(["--dump", "--yaml-markdown", "message"])
        .arg(markdown)
        .output()
        .unwrap();
    assert!(display.status.success(), "{:?}", display.stderr);
    let display = String::from_utf8(display.stdout).unwrap();
    assert!(
        display.lines().any(|line| line == "    fenced"),
        "{display}"
    );
    assert!(!display.contains("**fenced**"), "{display}");
    assert!(display.contains("  path: a/**literal**.md"), "{display}");
    assert!(display.contains("  message: '**ordinary**'"), "{display}");
    assert!(display.contains("message: '**frontmatter**'"), "{display}");
}

#[test]
fn yaml_multiline_heuristic_renders_long_strings_on_opt_in() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("report.yaml");
    let source = concat!(
        "note: 'single **line** stays literal'\n",
        "message: |\n",
        "    **Multi** line\n",
        "    prose.\n",
    );
    std::fs::write(&path, source).unwrap();
    let run = |args: &[&str]| {
        let output = blad().arg("--dump").args(args).arg(&path).output().unwrap();
        assert!(output.status.success(), "{:?}", output.stderr);
        String::from_utf8(output.stdout).unwrap()
    };
    // Default: every value stays literal, including the multi-line one.
    assert_eq!(run(&[]), source);
    // Heuristic on: the multi-line string renders as Markdown, the
    // single-line string stays literal, and no styling escapes leak
    // into the escape-free dump.
    let rendered = run(&["--yaml-markdown-multiline"]);
    assert!(rendered.contains("Multi line"), "{rendered}");
    assert!(!rendered.contains("**Multi**"), "{rendered}");
    assert!(
        rendered.contains("single **line** stays literal"),
        "{rendered}"
    );
    assert!(!rendered.contains('\x1b'), "{rendered}");
}

#[test]
fn xdg_theme_resolution_preserves_defaults_and_explicit_override() {
    let user = tempfile::tempdir().unwrap();
    let system = tempfile::tempdir().unwrap();
    let document = user.path().join("document.md");
    std::fs::write(&document, "# Heading\n\n**bold** text\n").unwrap();
    let render = |args: &[&str]| {
        let output = blad()
            .current_dir(user.path())
            .env("XDG_CONFIG_HOME", user.path())
            .env("KVIST_SYSTEM_CONFIG_DIR", system.path())
            .env("COLORTERM", "truecolor")
            .env_remove("NO_COLOR")
            .args(["--color", "always"])
            .args(args)
            .arg(&document)
            .output()
            .unwrap();
        assert!(output.status.success(), "{:?}", output.stderr);
        String::from_utf8(output.stdout).unwrap()
    };

    let defaults = render(&[]);
    assert!(defaults.contains("Heading"), "{defaults:?}");
    let themes = user.path().join("kvist/themes");
    std::fs::create_dir_all(&themes).unwrap();
    std::fs::write(
        themes.join("solarized.toml"),
        "theme = \"light\"\n[palette]\nheading = \"#ffaa00\"\n",
    )
    .unwrap();
    let config = user.path().join("kvist/config.toml");
    let contents = "[agent]\nexample = true\n[ui]\ncustom_theme = \"solarized\"\n";
    std::fs::write(&config, contents).unwrap();
    let styled = render(&[]);
    assert!(styled.contains("38;2;255;170;0"), "{styled:?}");
    assert_ne!(styled, defaults);

    let overridden = render(&["--theme", "terminal"]);
    assert!(!overridden.contains("38;2;255;170;0"), "{overridden:?}");
    std::fs::write(
        user.path().join("explicit.json"),
        r##"{"palette": {"heading": "#00aaff"}}"##,
    )
    .unwrap();
    let explicit = render(&["--theme-file", "explicit.json"]);
    assert!(explicit.contains("38;2;0;170;255"), "{explicit:?}");
    assert_eq!(std::fs::read_to_string(config).unwrap(), contents);
    assert!(!user.path().join(".kvist").exists());
    assert_eq!(system.path().read_dir().unwrap().count(), 0);
    assert_eq!(user.path().read_dir().unwrap().count(), 3);
}

// Protected Cargo verification leaves system tools off PATH.
const BASH: &str = "/usr/bin/bash";

#[test]
fn bash_process_substitution_is_a_bounded_ordered_descriptor_snapshot() {
    let output = output_before_deadline(
        Command::new(BASH)
            .args([
                "-c",
                "exec \"$1\" --dump <(printf '# First\\n') <(printf '# Second\\n')",
                "blad-test",
            ])
            .arg(env!("CARGO_BIN_EXE_blad")),
    );
    assert!(output.status.success(), "{:?}", output.stderr);
    assert_eq!(output.stdout, b"# First\n# Second\n");
}

#[test]
fn descriptor_aliases_reuse_one_snapshot_and_do_not_canonicalize_regular_files() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("input");
    std::fs::write(&path, "# Descriptor\n").unwrap();
    let output = blad()
        .args(["--dump", "/dev/fd/0", "/proc/self/fd/0"])
        .stdin(std::fs::File::open(&path).unwrap())
        .output()
        .unwrap();
    assert!(output.status.success(), "{:?}", output.stderr);
    assert_eq!(output.stdout, b"# Descriptor\n");
}

#[test]
fn descriptor_errors_are_explicit_and_never_output_a_valid_prefix() {
    for script in [
        "exec \"$1\" --dump <(printf '# Valid\\n') <(printf '\\377')",
        "exec \"$1\" --dump <(/usr/bin/head -c 16777217 /dev/zero)",
        "exec \"$1\" --dump /dev/fd/999999",
        "exec \"$1\" --dump /dev/fd/1",
    ] {
        let output = output_before_deadline(
            Command::new(BASH)
                .args(["-c", script, "blad-test"])
                .arg(env!("CARGO_BIN_EXE_blad")),
        );
        assert_eq!(output.status.code(), Some(1), "{script}: {output:?}");
        assert!(output.stdout.is_empty(), "{output:?}");
        assert!(!output.stderr.is_empty() && !output.stderr.contains(&0x1b));
    }
}

#[test]
fn strip_html_keeps_text_but_removes_only_unsupported_markup() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("html.md");
    std::fs::write(
        &path,
        "<details><summary>Summary</summary><custom title=\"a > b\">content</custom><br>tail</details>\n\n<!-- multi\nline -->\n\n<script>literal '<br>'</script>\n",
    )
    .unwrap();
    let output = blad()
        .args(["--dump", "--strip-html"])
        .arg(&path)
        .output()
        .unwrap();
    assert!(output.status.success(), "{:?}", output.stderr);
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(
        text.contains("Summary") && text.contains("content\ntail"),
        "{text:?}"
    );
    assert!(text.contains("literal '<br>'"), "{text:?}");
    assert!(
        !text.contains("custom") && !text.contains("<!--") && !text.contains("<script>"),
        "{text:?}"
    );
}

fn output_before_deadline(command: &mut Command) -> std::process::Output {
    use std::process::Stdio;
    use std::time::Duration;

    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Deadline::new(scaled_secs(3));
    loop {
        if child.try_wait().unwrap().is_some() {
            return child.wait_with_output().unwrap();
        }
        if !deadline.remaining() {
            child.kill().unwrap();
            let output = child.wait_with_output().unwrap();
            timeout(&format!(
                "file input did not finish before the deadline: {output:?}"
            ));
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn invalid_diagnostic_log_destinations_are_visible_and_never_block_startup() {
    let temp = tempfile::tempdir().unwrap();
    let fifo = temp.path().join("log-\x1b[2J");
    let link = temp.path().join("log-link");
    let target = temp.path().join("unchanged");
    std::fs::write(&target, "unchanged").unwrap();
    std::os::unix::fs::symlink(&target, &link).unwrap();
    nix::unistd::mkfifo(&fifo, nix::sys::stat::Mode::S_IRUSR).unwrap();
    for path in [
        &temp.path().join("missing/log"),
        &fifo,
        &link,
        &temp.path().to_path_buf(),
    ] {
        let output = output_before_deadline(blad().arg("--version").env("BLAD_LOG_FILE", path));
        assert!(output.status.success(), "{:?}", output.stderr);
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(
            error.contains("cannot open diagnostic log") && error.contains("using stderr"),
            "{error}"
        );
        assert!(!output.stderr.contains(&0x1b));
        assert!(String::from_utf8_lossy(&output.stdout).starts_with("blad "));
    }
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "unchanged");
}

#[test]
fn oversized_initial_files_fail_before_output_and_before_utf8_decoding() {
    let temp = tempfile::tempdir().unwrap();
    let first = temp.path().join("first.md");
    let oversized = temp.path().join("oversized.md");
    std::fs::write(&first, "# First").unwrap();
    std::fs::write(&oversized, [0xff]).unwrap();
    std::fs::OpenOptions::new()
        .write(true)
        .open(&oversized)
        .unwrap()
        .set_len(16 * 1024 * 1024 + 1)
        .unwrap();
    let output = output_before_deadline(blad().arg("--dump").arg(&first).arg(&oversized));
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(
        error.contains("16777216") && error.contains("oversized.md"),
        "{error}"
    );
}

#[test]
fn special_initial_files_fail_without_waiting_for_a_fifo_writer() {
    let temp = tempfile::tempdir().unwrap();
    let first = temp.path().join("first.md");
    let fifo = temp.path().join("fifo-\x1b[2J");
    std::fs::write(&first, "# First").unwrap();
    nix::unistd::mkfifo(&fifo, nix::sys::stat::Mode::S_IRUSR).unwrap();
    for input in [&fifo, &temp.path().to_path_buf()] {
        let output = output_before_deadline(blad().arg("--dump").arg(&first).arg(input));
        assert_eq!(output.status.code(), Some(1));
        assert!(output.stdout.is_empty());
        assert!(String::from_utf8_lossy(&output.stderr).contains("requires a regular file"));
        assert!(!output.stderr.contains(&0x1b));
    }
}

#[test]
fn special_theme_files_fail_without_waiting_for_a_fifo_writer() {
    let temp = tempfile::tempdir().unwrap();
    let doc = temp.path().join("doc.md");
    let fifo = temp.path().join("theme-\x1b[2J");
    std::fs::write(&doc, "# Document").unwrap();
    nix::unistd::mkfifo(&fifo, nix::sys::stat::Mode::S_IRUSR).unwrap();
    for theme in [&fifo, &temp.path().to_path_buf()] {
        let output = output_before_deadline(
            blad()
                .arg("--theme-file")
                .arg(theme)
                .arg("--dump")
                .arg(&doc),
        );
        assert_eq!(output.status.code(), Some(1));
        assert!(output.stdout.is_empty());
        assert!(String::from_utf8_lossy(&output.stderr).contains("requires a regular file"));
        assert!(!output.stderr.contains(&0x1b));
    }
}

#[test]
fn authored_symlinks_remain_supported_for_documents_and_themes() {
    let temp = tempfile::tempdir().unwrap();
    let doc = temp.path().join("doc.md");
    let theme = temp.path().join("theme.json");
    let doc_link = temp.path().join("doc-link.md");
    let theme_link = temp.path().join("theme-link.json");
    std::fs::write(&doc, "# Authored symlinks").unwrap();
    std::fs::write(&theme, "{}").unwrap();
    std::os::unix::fs::symlink(&doc, &doc_link).unwrap();
    std::os::unix::fs::symlink(&theme, &theme_link).unwrap();
    let output = output_before_deadline(
        blad()
            .arg("--theme-file")
            .arg(&theme_link)
            .arg("--dump")
            .arg(&doc_link)
            .arg(&doc),
    );
    assert!(output.status.success(), "{:?}", output.stderr);
    assert_eq!(output.stdout, b"# Authored symlinks\n");
}

#[test]
fn invalid_utf8_input_fails_without_partial_dump_output() {
    let temp = tempfile::tempdir().unwrap();
    let first = temp.path().join("first.md");
    let invalid = temp.path().join("invalid.md");
    std::fs::write(&first, "# First").unwrap();
    std::fs::write(&invalid, [b'x', 0xff]).unwrap();
    let output = output_before_deadline(blad().arg("--dump").arg(&first).arg(&invalid));
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .to_ascii_lowercase()
            .contains("utf-8")
    );
}

#[test]
fn help_and_version_work_without_opening_files_or_themes() {
    for flag in ["--version", "-V"] {
        let output = blad()
            .args([flag, "--theme-file", "/missing/theme.json"])
            .output()
            .unwrap();
        assert!(output.status.success(), "{:?}", output.stderr);
        assert_eq!(
            String::from_utf8(output.stdout).unwrap().trim(),
            concat!("blad ", env!("CARGO_PKG_VERSION"))
        );
    }
    let output = blad().arg("--help").output().unwrap();
    assert!(output.status.success());
    let help = String::from_utf8(output.stdout).unwrap();
    for option in [
        "--dump",
        "--theme",
        "--theme-file",
        "--color",
        "--math",
        "--mermaid",
        "--diagram-charset",
        "--strip-html",
        "--line-numbers",
        "--version",
    ] {
        assert!(help.contains(option), "{help}");
    }
    assert_eq!(
        help.contains("--log-dir"),
        cfg!(feature = "sessions"),
        "{help}"
    );
    assert_eq!(
        help.contains("Commands:"),
        cfg!(feature = "sessions"),
        "{help}"
    );
    if cfg!(feature = "sessions") {
        assert!(
            help.contains("session") && help.contains("export") && help.contains("list"),
            "{help}"
        );
    }
    assert!(
        !help.lines().any(|line| ["show", "view", "stream"]
            .iter()
            .any(|name| line.trim_start().starts_with(&format!("{name} ")))),
        "{help}"
    );
    let pty = nix::pty::openpty(None, None).unwrap();
    let empty = blad().stdin(pty.slave).output().unwrap();
    assert!(!empty.status.success());
    assert!(String::from_utf8_lossy(&empty.stderr).contains("Usage:"));
}

#[test]
fn stdin_documents_are_bounded_ordered_and_rendered_once_without_terminal_controls() {
    let temp = tempfile::tempdir().unwrap();
    let input = temp.path().join("stdin.md");
    let named = temp.path().join("named.md");
    std::fs::write(&input, "# Piped\n\n**bold** and $x^2$\n").unwrap();
    std::fs::write(&named, "# Named").unwrap();
    for args in [vec![], vec!["-"], vec!["--dump", "-"]] {
        let output = blad()
            .args(args)
            .stdin(std::fs::File::open(&input).unwrap())
            .output()
            .unwrap();
        assert!(output.status.success(), "{:?}", output.stderr);
        let text = String::from_utf8(output.stdout).unwrap();
        assert!(
            text.contains("# Piped") && text.contains("bold and x²"),
            "{text}"
        );
        assert!(!text.contains('\x1b'), "{text:?}");
    }
    let output = blad()
        .arg(&named)
        .args(["-", "-"])
        .arg(&named)
        .stdin(std::fs::File::open(&input).unwrap())
        .output()
        .unwrap();
    assert!(output.status.success(), "{:?}", output.stderr);
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.starts_with("# Named\n# Piped"), "{text}");
    assert_eq!(text.matches("# Named").count(), 1);
    assert_eq!(text.matches("# Piped").count(), 1);
    for bytes in [vec![0xff], vec![b'x'; 16 * 1024 * 1024 + 1]] {
        std::fs::write(&input, bytes).unwrap();
        let output = blad()
            .arg(&named)
            .arg("-")
            .stdin(std::fs::File::open(&input).unwrap())
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1));
        assert!(output.stdout.is_empty());
        assert!(!output.stderr.is_empty());
    }
    let output = blad().stdin(std::process::Stdio::null()).output().unwrap();
    assert!(output.status.success(), "{:?}", output.stderr);
    assert!(output.stdout.is_empty());
}

#[test]
fn named_files_leave_redirected_stdin_unconsumed() {
    use std::io::Read;
    let temp = tempfile::tempdir().unwrap();
    let named = temp.path().join("named.md");
    let input = temp.path().join("unused");
    std::fs::write(&named, "# Named").unwrap();
    std::fs::write(&input, b"\xffstill unread").unwrap();
    let mut stdin = std::fs::File::open(&input).unwrap();
    let output = blad()
        .arg(&named)
        .stdin(stdin.try_clone().unwrap())
        .output()
        .unwrap();
    assert!(output.status.success(), "{:?}", output.stderr);
    assert_eq!(output.stdout, b"# Named\n");
    let mut remaining = Vec::new();
    stdin.read_to_end(&mut remaining).unwrap();
    assert_eq!(remaining, b"\xffstill unread");
}

#[test]
fn redirected_file_output_is_plain_by_default_and_head_closes_quietly() {
    use std::process::Stdio;
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("many.md");
    std::fs::write(&path, "**rendered output**\n\n".repeat(10_000)).unwrap();
    let mut producer = blad()
        .arg(&path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut head = Command::new("/usr/bin/head")
        .args(["-n", "30"])
        .stdin(Stdio::from(producer.stdout.take().unwrap()))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Deadline::new(scaled_secs(5));
    loop {
        if producer.try_wait().unwrap().is_some() && head.try_wait().unwrap().is_some() {
            break;
        }
        if !deadline.remaining() {
            let _ = producer.kill();
            let _ = head.kill();
            let _ = producer.wait();
            let _ = head.wait();
            timeout("pipeline did not exit before deadline");
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let producer = producer.wait_with_output().unwrap();
    let head = head.wait_with_output().unwrap();
    assert!(producer.status.success(), "{:?}", producer.stderr);
    assert!(producer.stderr.is_empty(), "{:?}", producer.stderr);
    assert!(head.status.success());
    assert_eq!(
        head.stdout.iter().filter(|byte| **byte == b'\n').count(),
        30
    );
    assert!(!head.stdout.contains(&0x1b));
}

#[test]
fn real_stdin_pipe_and_inclusive_limit_finish_as_finite_snapshots() {
    use std::process::Stdio;
    let temp = tempfile::tempdir().unwrap();
    let input = temp.path().join("input");
    std::fs::write(&input, "# From a pipe\n\n**bold**").unwrap();
    let mut cat = Command::new("/usr/bin/cat")
        .arg(&input)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let output = blad()
        .stdin(Stdio::from(cat.stdout.take().unwrap()))
        .output()
        .unwrap();
    assert!(cat.wait().unwrap().success());
    assert!(output.status.success(), "{:?}", output.stderr);
    assert_eq!(output.stdout, b"# From a pipe\n\nbold\n");
    std::fs::write(&input, vec![b' '; 16 * 1024 * 1024]).unwrap();
    let output = blad()
        .stdin(std::fs::File::open(&input).unwrap())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stdout.is_empty());
}

#[test]
fn redirected_stdout_with_terminal_stdin_does_not_start_a_viewer() {
    let temp = tempfile::tempdir().unwrap();
    let input = temp.path().join("input");
    std::fs::write(&input, "# Named\n\n**bold**").unwrap();
    let pty = nix::pty::openpty(None, None).unwrap();
    let mut child = blad()
        .arg(input)
        .stdin(pty.slave)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Deadline::new(scaled_secs(3));
    while child.try_wait().unwrap().is_none() {
        if !deadline.remaining() {
            child.kill().unwrap();
            let _ = child.wait();
            timeout("redirected output entered the viewer");
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{:?}", output.stderr);
    assert_eq!(output.stdout, b"# Named\n\nbold\n");
}

#[test]
fn non_pipe_stdout_errors_remain_failures() {
    let temp = tempfile::tempdir().unwrap();
    let input = temp.path().join("input");
    std::fs::write(&input, "# Full output").unwrap();
    let output = blad()
        .arg(&input)
        .stdout(
            std::fs::OpenOptions::new()
                .write(true)
                .open("/dev/full")
                .unwrap(),
        )
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let diagnostic = String::from_utf8_lossy(&output.stderr);
    assert!(
        diagnostic.contains("Failed to display document:"),
        "{diagnostic}"
    );
    assert!(
        diagnostic.contains(&std::io::Error::from_raw_os_error(libc::ENOSPC).to_string()),
        "{diagnostic}"
    );
}

#[cfg(feature = "sessions")]
#[test]
fn empty_session_list_handles_a_fully_closed_stdout_without_panicking() {
    let temp = tempfile::tempdir().unwrap();
    let (reader, writer) = std::os::unix::net::UnixStream::pair().unwrap();
    drop(reader);
    let output = blad()
        .args(["list", "--log-dir"])
        .arg(temp.path())
        .stdout(std::process::Stdio::from(std::os::fd::OwnedFd::from(
            writer,
        )))
        .output()
        .unwrap();
    assert!(output.status.success(), "{:?}", output.stderr);
    assert!(output.stderr.is_empty(), "{:?}", output.stderr);
}

#[test]
fn explicit_stdin_on_a_terminal_is_rejected_without_waiting() {
    let pty = nix::pty::openpty(None, None).unwrap();
    let mut child = blad()
        .arg("-")
        .stdin(pty.slave)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Deadline::new(scaled_secs(3));
    while child.try_wait().unwrap().is_none() {
        if !deadline.remaining() {
            child.kill().unwrap();
            let _ = child.wait();
            timeout("explicit terminal stdin waited for input");
        }

        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("redirected stdin"));
}

#[test]
fn piped_stdin_with_terminal_output_requires_a_controlling_terminal_unless_dumping() {
    use std::process::Stdio;
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("input.md");
    std::fs::write(&path, "# Still unread").unwrap();
    let mut input = std::fs::File::open(&path).unwrap();
    let pty = nix::pty::openpty(None, None).unwrap();
    let output = Command::new("/usr/bin/setsid")
        .args(["--wait", env!("CARGO_BIN_EXE_blad")])
        .stdin(input.try_clone().unwrap())
        .stdout(pty.slave)
        .stderr(Stdio::piped())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("--dump"));
    let mut unread = String::new();
    use std::io::Read;
    input.read_to_string(&mut unread).unwrap();
    assert_eq!(unread, "# Still unread");
    for color in ["auto", "always"] {
        let pty = nix::pty::openpty(None, None).unwrap();
        let output = Command::new("/usr/bin/setsid")
            .args([
                "--wait",
                env!("CARGO_BIN_EXE_blad"),
                "--dump",
                "--color",
                color,
            ])
            .stdin(std::fs::File::open(&path).unwrap())
            .stdout(pty.slave)
            .stderr(Stdio::piped())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "color={color}: {:?}",
            output.stderr
        );
    }
}
#[test]
fn file_arguments_are_extension_independent_ordered_and_deduplicated() {
    let temp = tempfile::tempdir().unwrap();
    let first = temp.path().join("first");
    let second = temp.path().join("second.txt");
    std::fs::write(&first, "# First").unwrap();
    std::fs::write(&second, "# Second").unwrap();
    let output = blad()
        .arg("--dump")
        .arg(&first)
        .arg(&second)
        .arg(&first)
        .output()
        .unwrap();
    assert!(output.status.success(), "{:?}", output.stderr);
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        "# First\n# Second\n"
    );

    let missing = blad()
        .arg("--dump")
        .arg(&first)
        .arg(temp.path().join("missing"))
        .output()
        .unwrap();
    assert!(!missing.status.success());
    assert!(
        missing.stdout.is_empty(),
        "all initial files are loaded before output"
    );
    assert!(String::from_utf8_lossy(&missing.stderr).contains("missing"));
}

/// `--input-format` trusts the user's selection instead of detecting the
/// input: a structured format overrides the path and content, a plain or
/// Markdown selection overrides detection, unknown formats fail explicitly,
/// and redirected stdin (the streaming case) honors the selection without
/// guessing (R-006).
#[test]
fn input_format_trusts_the_user_selection() {
    let temp = tempfile::tempdir().unwrap();

    // A `.md` file containing JSON stays JSON when the format says so.
    let data = temp.path().join("payload.md");
    std::fs::write(&data, "{\"key\": \"value\"}\n").unwrap();
    let json = blad()
        .args(["--dump", "--color", "always", "--input-format", "json"])
        .arg(&data)
        .output()
        .unwrap();
    assert!(json.status.success(), "{:?}", json.stderr);
    let styled = String::from_utf8(json.stdout).unwrap();
    assert!(styled.contains("\x1b["), "JSON must be styled: {styled:?}");
    assert!(
        !styled.contains("#"),
        "the .md extension must not force Markdown: {styled:?}"
    );

    // Without the flag, the same file is detected as Markdown and styled
    // differently — proving the flag changed the route, not just the name.
    let detected = blad()
        .args(["--dump", "--color", "always"])
        .arg(&data)
        .output()
        .unwrap();
    assert_ne!(
        String::from_utf8(detected.stdout).unwrap(),
        styled,
        "detection and the explicit format must differ"
    );

    // A `text` selection on a Markdown-looking file keeps it literal.
    let notes = temp.path().join("notes.txt");
    std::fs::write(&notes, "# Title\n\n**bold** text\n").unwrap();
    let plain = blad()
        .args(["--dump", "--input-format", "plain"])
        .arg(&notes)
        .output()
        .unwrap();
    assert!(plain.status.success(), "{:?}", plain.stderr);
    let plain_text = String::from_utf8(plain.stdout).unwrap();
    assert_eq!(
        plain_text, "# Title\n\n**bold** text\n",
        "plain text must stay literal"
    );

    // A `markdown` selection renders the same content structurally.
    let markdown = blad()
        .args(["--dump", "--color", "always", "--input-format", "markdown"])
        .arg(&notes)
        .output()
        .unwrap();
    assert!(markdown.status.success(), "{:?}", markdown.stderr);
    assert_ne!(
        String::from_utf8(markdown.stdout).unwrap(),
        plain_text,
        "markdown must render structurally"
    );

    // Redirected stdin — the streaming case — honors the selection instead
    // of defaulting to Markdown.
    use std::process::Stdio;
    let mut child = blad()
        .args(["--dump", "--input-format", "json"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    use std::io::Write;
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"{\"stream\": true}\n")
        .unwrap();
    let streamed = child.wait_with_output().unwrap();
    assert!(streamed.status.success(), "{:?}", streamed.stderr);
    assert!(
        String::from_utf8_lossy(&streamed.stdout).contains("stream"),
        "stdin JSON must render: {:?}",
        streamed
    );

    // An unknown format fails before output, with an actionable message.
    let unknown = blad()
        .args(["--dump", "--input-format", "not-a-format"])
        .arg(&data)
        .output()
        .unwrap();
    assert_eq!(unknown.status.code(), Some(1), "{unknown:?}");
    assert!(unknown.stdout.is_empty(), "{unknown:?}");
    let stderr = String::from_utf8_lossy(&unknown.stderr);
    assert!(stderr.contains("not-a-format"), "{stderr}");
    assert!(stderr.contains("expected"), "{stderr}");
}

#[test]
fn filenames_matching_commands_are_unambiguous_after_double_dash() {
    let temp = tempfile::tempdir().unwrap();
    for name in ["session", "list", "export", "show", "view", "stream"] {
        std::fs::write(temp.path().join(name), format!("# {name}")).unwrap();
        let output = blad()
            .current_dir(temp.path())
            .args(["--dump", "--", name])
            .output()
            .unwrap();
        assert!(output.status.success(), "{name}: {:?}", output.stderr);
        assert_eq!(
            String::from_utf8(output.stdout).unwrap().trim(),
            format!("# {name}")
        );
    }

    if !cfg!(feature = "sessions") {
        let output = blad().args(["--log-dir", "/missing"]).output().unwrap();
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains("unexpected argument"));
    }
}

#[cfg(feature = "sessions")]
#[test]
fn global_options_do_not_hide_commands_and_files_cannot_be_mixed_with_them() {
    let output = blad()
        .args(["--dump", "session", "--help"])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).contains("<SESSION_ID>"));

    let output = blad().args(["session", "--version"]).output().unwrap();
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).contains(env!("CARGO_PKG_VERSION")));

    let temp = tempfile::tempdir().unwrap();
    std::fs::write(temp.path().join("first.md"), "# First").unwrap();
    let output = blad()
        .current_dir(temp.path())
        .args(["--dump", "first.md", "session", "missing"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("cannot be combined"));

    let output = blad()
        .arg("--log-dir")
        .arg(temp.path().join("missing-\x1b[2J"))
        .args(["--dump", "list"])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).contains("No sessions found"));
    assert!(!output.stdout.contains(&0x1b));
}

#[cfg(unix)]
#[test]
fn file_arguments_preserve_non_utf8_paths() {
    use std::os::unix::ffi::OsStringExt;
    let temp = tempfile::tempdir().unwrap();
    let file = temp
        .path()
        .join(std::ffi::OsString::from_vec(b"file-\xff.md".to_vec()));
    std::fs::write(&file, "# Non-UTF-8 filename").unwrap();
    let output = blad().arg("--dump").arg(&file).output().unwrap();
    assert!(output.status.success(), "{:?}", output.stderr);
    assert_eq!(
        String::from_utf8(output.stdout).unwrap().trim(),
        "# Non-UTF-8 filename"
    );
}

#[cfg(feature = "sessions")]
fn session_fixture(root: &std::path::Path, id: &str) -> std::path::PathBuf {
    let session = root.join(id);
    std::fs::create_dir_all(session.join("messages")).unwrap();
    std::fs::write(session.join("messages/one.md"), "message body").unwrap();
    let manifest = serde_json::json!({
        "schema_version": 1,
        "kind": "skott-conversation",
        "session_id": id,
        "status": "completed",
        "created_at": "2026-10-24T10:00:00Z",
        "entries": [{"sequence": 1, "kind": "user", "path": "messages/one.md"}]
    });
    std::fs::write(
        session.join("session.json"),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
    session
}

#[cfg(feature = "sessions")]
#[test]
fn malformed_session_artifacts_fail_explicitly_before_output() {
    for invalid in [b"invalid json".as_slice(), b"{}".as_slice()] {
        let temp = tempfile::tempdir().unwrap();
        let path = session_fixture(temp.path(), "session");
        std::fs::write(path.join("session.json"), invalid).unwrap();
        for args in [["list", ""], ["session", "session"], ["export", "session"]] {
            let mut command = blad();
            command
                .arg("--log-dir")
                .arg(temp.path())
                .arg("--dump")
                .arg(args[0]);
            if !args[1].is_empty() {
                command.arg(args[1]);
            }
            let output = output_before_deadline(&mut command);
            assert_eq!(output.status.code(), Some(1), "{:?}", output.stdout);
            assert!(output.stdout.is_empty());
            assert!(!output.stderr.is_empty());
        }
    }
}

#[cfg(feature = "sessions")]
#[test]
fn failed_message_reads_do_not_become_empty_successful_transcripts() {
    let temp = tempfile::tempdir().unwrap();
    let path = session_fixture(temp.path(), "session");
    std::fs::remove_file(path.join("messages/one.md")).unwrap();
    for command in ["session", "export"] {
        let output = output_before_deadline(
            blad()
                .arg("--log-dir")
                .arg(temp.path())
                .args(["--dump", command, "session"]),
        );
        assert_eq!(output.status.code(), Some(1));
        assert!(output.stdout.is_empty());
        assert!(String::from_utf8_lossy(&output.stderr).contains("one.md"));
    }
}

#[cfg(feature = "sessions")]
#[test]
fn session_artifact_symlinks_and_nonregular_inputs_are_rejected() {
    for target in ["session", "session.json", "messages", "messages/one.md"] {
        let temp = tempfile::tempdir().unwrap();
        let path = session_fixture(temp.path(), "session");
        let candidate = if target == "session" {
            path.clone()
        } else {
            path.join(target)
        };
        let saved = temp.path().join("saved");
        std::fs::rename(&candidate, &saved).unwrap();
        std::os::unix::fs::symlink(&saved, &candidate).unwrap();
        let output = output_before_deadline(blad().arg("--dump").arg("session").arg(&path));
        assert_eq!(output.status.code(), Some(1), "followed {target}");
        assert!(output.stdout.is_empty(), "{target}: {:?}", output.stdout);
    }
    let temp = tempfile::tempdir().unwrap();
    let path = session_fixture(temp.path(), "session");
    std::fs::remove_file(path.join("messages/one.md")).unwrap();
    nix::unistd::mkfifo(&path.join("messages/one.md"), nix::sys::stat::Mode::S_IRUSR).unwrap();
    let output = output_before_deadline(blad().args(["--dump", "session"]).arg(&path));
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
}

#[cfg(feature = "sessions")]
#[test]
fn session_paths_and_ambiguous_prefixes_fail_explicitly() {
    for entry in [
        "../outside.md",
        "/etc/passwd",
        "messages/../outside.md",
        "messages/nested/file.md",
    ] {
        let temp = tempfile::tempdir().unwrap();
        let path = session_fixture(temp.path(), "session");
        let manifest_path = path.join("session.json");
        let mut manifest: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&manifest_path).unwrap()).unwrap();
        manifest["entries"][0]["path"] = entry.into();
        std::fs::write(manifest_path, serde_json::to_vec(&manifest).unwrap()).unwrap();
        let output = output_before_deadline(blad().args(["--dump", "session"]).arg(&path));
        assert_eq!(output.status.code(), Some(1), "{entry}");
        assert!(output.stdout.is_empty());
    }

    let temp = tempfile::tempdir().unwrap();
    session_fixture(temp.path(), "prefix-a");
    session_fixture(temp.path(), "prefix-b");
    for id in ["prefix", ""] {
        let output = output_before_deadline(
            blad()
                .arg("--log-dir")
                .arg(temp.path())
                .args(["--dump", "session", id]),
        );
        assert_eq!(output.status.code(), Some(1), "{id:?}");
        assert!(output.stdout.is_empty());
    }
}

#[cfg(feature = "sessions")]
#[test]
fn session_roots_reject_symlinks_even_with_a_trailing_slash() {
    let temp = tempfile::tempdir().unwrap();
    let session = session_fixture(temp.path(), "session");
    let link = temp.path().join("link");
    std::os::unix::fs::symlink(&session, &link).unwrap();
    let target = format!("{}/", link.display());
    let output = output_before_deadline(blad().args(["--dump", "session", &target]));
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
}
