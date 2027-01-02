//! Owned argument-vector subprocesses and bounded, backpressured output.

use std::io::{self, Read, Write};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use clap::CommandFactory;
use nix::sys::signal::{Signal, killpg};
use nix::unistd::Pid;

use crate::bark::response;

pub(crate) enum Output {
    Text { stderr: bool, text: String },
    Error(io::Error),
    Eof,
}

pub(crate) struct Running {
    child: Child,
    pub(super) command_label: Option<String>,
    input: Option<SyncSender<String>>,
    output: Option<Receiver<Output>>,
    readers: Vec<JoinHandle<()>>,
    pub(super) started: Instant,
    cancelled: Option<Instant>,
    ended: Option<(ExitStatus, Instant)>,
    eof: usize,
}

fn reader(
    mut source: impl Read + Send + 'static,
    stderr: bool,
    sender: SyncSender<Output>,
) -> JoinHandle<()> {
    thread::spawn(move || {
        let mut buffer = [0; 4096];
        let mut pending = Vec::new();
        loop {
            let size = match source.read(&mut buffer) {
                Ok(0) => break,
                Ok(size) => size,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => {
                    let _ = sender.send(Output::Error(error));
                    break;
                }
            };
            pending.extend_from_slice(&buffer[..size]);
            let valid = match std::str::from_utf8(&pending) {
                Ok(_) => pending.len(),
                Err(error) if error.error_len().is_none() => error.valid_up_to(),
                Err(error) => {
                    let _ = sender.send(Output::Error(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("command output is not UTF-8: {error}"),
                    )));
                    break;
                }
            };
            if valid > 0 {
                match String::from_utf8(pending.drain(..valid).collect()) {
                    Ok(text) => {
                        if sender.send(Output::Text { stderr, text }).is_err() {
                            return;
                        }
                    }
                    Err(error) => {
                        let _ = sender.send(Output::Error(io::Error::other(error)));
                        break;
                    }
                }
            }
        }
        if !pending.is_empty() {
            let _ = sender.send(Output::Error(io::Error::new(
                io::ErrorKind::InvalidData,
                "command output ends in incomplete UTF-8",
            )));
        }
        let _ = sender.send(Output::Eof);
    })
}

impl Running {
    pub(crate) fn spawn_with_feed(
        directory: &Path,
        arguments: &[String],
        feed: Option<&Path>,
        authored_prompt: Option<String>,
    ) -> io::Result<Self> {
        let mut running = Self::spawn_inner(
            &std::env::current_exe()?,
            directory,
            arguments,
            feed,
            authored_prompt,
        )?;
        if let Ok(matches) = crate::cli::Cli::command().try_get_matches_from(
            std::iter::once("kvist").chain(arguments.iter().map(String::as_str)),
        ) && let Some((command, submatches)) = matches.subcommand()
        {
            running.command_label = Some(match submatches.subcommand_name() {
                Some(subcommand) => format!("{command} {subcommand}"),
                None => command.to_owned(),
            });
        }
        Ok(running)
    }

    #[cfg(test)]
    fn spawn_program(program: &Path, directory: &Path, arguments: &[String]) -> io::Result<Self> {
        Self::spawn_inner(program, directory, arguments, None, None)
    }

    fn spawn_inner(
        program: &Path,
        directory: &Path,
        arguments: &[String],
        feed: Option<&Path>,
        authored_prompt: Option<String>,
    ) -> io::Result<Self> {
        let mut command = Command::new(program);
        command.env(response::SHELL_RESPONSE, "1");
        command.env_remove(crate::workspace_feed::ENV);
        if let Some(path) = feed {
            command.env(crate::workspace_feed::ENV, path);
        }
        let mut child = command
            .args(arguments)
            .current_dir(directory)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .spawn()?;
        let mut input = child
            .stdin
            .take()
            .ok_or_else(|| io::Error::other("missing child stdin"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("missing child stdout"))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| io::Error::other("missing child stderr"))?;
        let (sender, receiver) = mpsc::sync_channel(32);
        let (answers, answer_receiver) = mpsc::sync_channel::<String>(2);
        let writer = sender.clone();
        let accepts_answers = authored_prompt.is_none();
        let readers = vec![
            thread::spawn(move || {
                if let Some(prompt) = authored_prompt {
                    if let Err(error) = input.write_all(prompt.as_bytes()) {
                        let _ = writer.send(Output::Error(io::Error::other(format!(
                            "authored prompt input failed: {error}"
                        ))));
                    }
                    return;
                }
                for answer in answer_receiver {
                    if let Err(error) = writeln!(input, "{answer}").and_then(|_| input.flush()) {
                        let _ = writer.send(Output::Error(io::Error::other(format!(
                            "command input failed: {error}"
                        ))));
                        break;
                    }
                }
            }),
            reader(stdout, false, sender.clone()),
            reader(stderr, true, sender),
        ];
        Ok(Self {
            child,
            command_label: None,
            input: accepts_answers.then_some(answers),
            output: Some(receiver),
            readers,
            started: Instant::now(),
            cancelled: None,
            ended: None,
            eof: 0,
        })
    }

    pub(crate) fn drain(&mut self) -> Vec<Output> {
        let mut events = Vec::new();
        if let Some(output) = &self.output {
            for event in output.try_iter().take(64) {
                match event {
                    Output::Eof => self.eof += 1,
                    event => events.push(event),
                }
            }
        }
        events
    }

    fn signal(&self, signal: Signal) -> io::Result<()> {
        let pid = i32::try_from(self.child.id()).map_err(io::Error::other)?;
        match killpg(Pid::from_raw(pid), signal) {
            Ok(()) | Err(nix::errno::Errno::ESRCH) => Ok(()),
            Err(error) => Err(io::Error::other(error)),
        }
    }

    pub(crate) fn cancel(&mut self) -> io::Result<()> {
        if self.cancelled.is_none() {
            self.signal(Signal::SIGINT)?;
            self.cancelled = Some(Instant::now());
        }

        Ok(())
    }

    pub(super) fn was_cancelled(&self) -> bool {
        self.cancelled.is_some()
    }

    pub(super) fn answer(&mut self, text: &str) -> io::Result<()> {
        let input = self
            .input
            .as_ref()
            .ok_or_else(|| io::Error::other("command stdin is closed"))?;
        input.try_send(text.to_owned()).map_err(|error| {
            io::Error::other(format!(
                "command has not consumed its pending answers: {error}"
            ))
        })
    }

    pub(crate) fn close_input(&mut self) {
        self.input.take();
    }

    pub(crate) fn poll(&mut self) -> io::Result<Option<ExitStatus>> {
        if self.ended.is_none()
            && let Some(status) = self.child.try_wait()?
        {
            self.ended = Some((status, Instant::now()));
        }
        if self
            .cancelled
            .is_some_and(|time| time.elapsed() > Duration::from_secs(5))
            || self
                .ended
                .is_some_and(|(_, time)| time.elapsed() > Duration::from_secs(2) && self.eof < 2)
        {
            self.signal(Signal::SIGKILL)?;
        }
        if self.eof == 2 {
            Ok(self.ended.map(|(status, _)| status))
        } else {
            Ok(None)
        }
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        // A terminal/recording failure must not leave the command executing.
        let _ = self.signal(Signal::SIGKILL);
        self.input.take();
        self.output.take();
        let _ = self.child.wait();
        for reader in self.readers.drain(..) {
            let _ = reader.join();
        }
    }
}

/// Reassembles response records and keeps diagnostic text out of the protocol.
pub(super) struct Stream {
    pending: String,
    redactions: Vec<String>,
    redactor: crate::agent::redaction::StreamRedactor,
    responses: bool,
    preference: response::OutputPreference,
    structured: bool,
}

/// Render a captured line with terminal carriage-return semantics.
///
/// A `\r` returns the cursor to column zero and the following characters
/// overwrite the line in place; the visible result is what a terminal would
/// show. This collapses the agent's in-place progress updates (emitted as
/// `\r`-prefixed rewrites) to their final state so the transcript records one
/// clean line instead of every intermediate update. A bare `\r` immediately
/// followed by a newline leaves the existing text untouched, matching a
/// terminal.
fn collapse_cr(line: &str) -> String {
    let mut visible: Vec<char> = Vec::new();
    let mut position = 0usize;
    let mut newline = "";
    for ch in line.chars() {
        match ch {
            '\r' => position = 0,
            '\n' => {
                newline = "\n";
                break;
            }
            _ => {
                if position == visible.len() {
                    visible.push(ch);
                } else {
                    visible[position] = ch;
                }
                position += 1;
            }
        }
    }
    let mut rendered: String = visible.into_iter().collect();
    rendered.push_str(newline);
    rendered
}

impl Default for Stream {
    fn default() -> Self {
        Self::with_redactions(Vec::new(), false)
    }
}

impl Stream {
    pub(super) fn redact_answer(&mut self, answer: &str) {
        if !self.redactions.iter().any(|saved| saved == answer) {
            self.redactions.push(answer.to_owned());
            self.redactor.add(answer);
        }
    }

    pub(super) fn with_redactions(redactions: Vec<String>, responses: bool) -> Self {
        Self::with_preference(redactions, responses, response::OutputPreference::default())
    }

    pub(super) fn with_preference(
        redactions: Vec<String>,
        responses: bool,
        preference: response::OutputPreference,
    ) -> Self {
        let redactor = crate::agent::redaction::StreamRedactor::new(&redactions);
        Self {
            pending: String::new(),
            redactions,
            redactor,
            responses,
            preference,
            structured: false,
        }
    }

    pub(super) fn structured(mut self, enabled: bool) -> Self {
        self.structured = enabled;
        self
    }

    #[cfg(test)]
    fn push(&mut self, text: &str) -> io::Result<String> {
        self.push_observed(text, &mut |_| {})
    }

    pub(super) fn push_observed(
        &mut self,
        text: &str,
        observe: &mut impl FnMut(&serde_json::Value),
    ) -> io::Result<String> {
        let mut output = String::new();
        for piece in text.split_inclusive('\n') {
            if self.pending.len() + piece.len() > response::MAX_BYTES {
                return Err(response::too_large());
            }
            self.pending.push_str(piece);
            if piece.ends_with('\n') {
                output.push_str(&self.complete_record(observe)?);
            }
        }
        Ok(diagnostic_or_response(output, self.responses))
    }

    fn complete_record(
        &mut self,
        observe: &mut impl FnMut(&serde_json::Value),
    ) -> io::Result<String> {
        let pending = std::mem::take(&mut self.pending);
        if self.responses {
            let value = response::parse(pending.as_bytes())?;
            observe(&value);
            if self.structured {
                self.preference
                    .structured_document(&value, &self.redactions)
            } else {
                self.preference.document(&value, &self.redactions)
            }
        } else {
            Ok(self.redactor.absorb(&collapse_cr(&pending)))
        }
    }

    #[cfg(test)]
    fn flush(&mut self, finished: bool) -> io::Result<String> {
        self.flush_observed(finished, &mut |_| {})
    }

    pub(super) fn flush_observed(
        &mut self,
        finished: bool,
        observe: &mut impl FnMut(&serde_json::Value),
    ) -> io::Result<String> {
        if self.responses && !finished {
            return Ok(String::new());
        }
        let mut output = if self.pending.is_empty() {
            String::new()
        } else {
            self.complete_record(observe)?
        };
        if finished && !self.responses {
            output.push_str(&self.redactor.finish());
        }
        Ok(diagnostic_or_response(output, self.responses))
    }
}

fn diagnostic_or_response(output: String, responses: bool) -> String {
    if responses || output.is_empty() {
        output
    } else {
        format!("\n\n{}\n\n", crate::presentation::fence(&output, "log"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_split_across_reads_decode_at_record_boundary() {
        let mut stream = Stream::with_redactions(vec!["line\nsecret".into()], true);
        assert!(stream.push("{\"report\":\"# Rev").unwrap().is_empty());
        assert!(stream.flush(false).unwrap().is_empty());
        let rendered = stream
            .push("iew\\n\\n**Done**\\nline\\nsecret\",\"tokens\":12}\n{\"done\":true}\n")
            .unwrap();
        assert!(rendered.contains("```yaml+markdown"));
        assert!(rendered.contains("tokens: 12") && rendered.contains("done: true"));
        assert!(rendered.contains("**Done**") && !rendered.contains("secret"));
        assert_eq!(rendered.matches("```yaml+markdown").count(), 2);
    }

    #[test]
    fn stream_renders_each_selected_format_through_blad() {
        let record = "{\"status\":\"success\",\"report\":\"# Review\\n\\n**Readable** output.\",\"count\":3}\n";
        let yaml = Stream::with_preference(
            vec![],
            true,
            response::OutputPreference {
                format: crate::output_format::OutputFormat::Yaml,
                yaml_markdown_multiline: true,
            },
        )
        .push(record)
        .unwrap();
        assert!(yaml.contains("```yaml+markdown"), "{yaml}");
        assert!(yaml.contains("count: 3"), "{yaml}");

        let json = Stream::with_preference(
            vec![],
            true,
            response::OutputPreference {
                format: crate::output_format::OutputFormat::Json,
                yaml_markdown_multiline: true,
            },
        )
        .push(record)
        .unwrap();
        assert!(json.contains("```json"), "{json}");
        assert!(json.contains("\"count\":3"), "{json}");

        let markdown = Stream::with_preference(
            vec![],
            true,
            response::OutputPreference {
                format: crate::output_format::OutputFormat::Markdown,
                yaml_markdown_multiline: true,
            },
        )
        .push(record)
        .unwrap();
        assert!(markdown.contains("# report"), "{markdown}");
        assert!(markdown.contains("**Readable**"), "{markdown}");
        assert!(markdown.contains("**count:** 3"), "{markdown}");
    }

    #[test]
    fn consecutive_response_records_keep_separate_fences() {
        // Two JSON records in one batch render as two distinct
        // ```yaml+markdown fences. Merging their delimiters (a closing
        // fence directly followed by an opening one with no newline
        // between) flips fence pairing for the rest of the transcript and
        // corrupts the render; the rendered output must keep them apart.
        let mut stream = Stream::with_redactions(vec![], true);
        let rendered = stream
            .push(
                "{\"report\":\"# Agent report\\n\\n**Readable** output.\\n\\n| Key | Value |\\n|---|---|\\n| mode | test |\",\"decision_required\":false}\n{\"message\":\"Accepted default\"}\n",
            )
            .unwrap();
        assert_eq!(rendered.matches("```yaml+markdown").count(), 2);
        assert!(
            rendered.contains("```\n```yaml+markdown\n"),
            "closing and opening delimiters stay on separate lines: {rendered:?}"
        );
        assert!(
            !rendered.contains("``````"),
            "delimiters must not merge: {rendered:?}"
        );
        assert!(rendered.contains("decision_required: false"));
        assert!(rendered.contains("Accepted default"));
    }

    #[test]
    fn invalid_or_truncated_response_is_not_rendered_as_text() {
        let mut stream = Stream::with_redactions(vec![], true);
        assert!(stream.push("not json\n").is_err());
        assert!(stream.push("{\"status\":").unwrap().is_empty());
        assert!(stream.flush(true).is_err());
    }

    #[test]
    fn carriage_return_progress_rewrites_collapse_to_the_final_update() {
        // The agent rewrites one status line in place with a bare carriage
        // return each turn. The transcript must record the final update, not
        // every intermediate rewrite, and a bare \r before a newline must not
        // erase the line that precedes it.
        let mut stream = Stream::default();
        let output = stream
            .push("\r\u{27f3} Turn 1 \u{2502} reads: 0\r\u{27f3} Turn 2 \u{2502} reads: 5\n")
            .unwrap();
        assert!(output.contains("\u{27f3} Turn 2 \u{2502} reads: 5") && !output.contains("Turn 1"));
        let output = stream.push("plain line\r\n").unwrap();
        assert!(output.contains("plain line\n"));
    }

    #[test]
    fn ordinary_multiline_secrets_remain_redacted_across_lines_and_chunks() {
        for chunks in [vec!["line\nsecret\n"], vec!["li", "ne\nse", "cret\n"]] {
            let mut stream = Stream::with_redactions(vec!["line\nsecret".into()], false);
            let mut output = String::new();
            for chunk in chunks {
                output.push_str(&stream.push(chunk).unwrap());
                output.push_str(&stream.flush(false).unwrap());
            }
            output.push_str(&stream.flush(true).unwrap());
            assert!(
                output.contains("[REDACTED]") && !output.contains("secret"),
                "{output}"
            );
        }
    }

    #[test]
    fn command_io_and_exit_status_are_owned() {
        let mut run = Running::spawn_program(
            Path::new("/usr/bin/printf"),
            Path::new("/"),
            &["# Hello\n".into()],
        )
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut output = String::new();
        loop {
            for event in run.drain() {
                if let Output::Text { text, .. } = event {
                    output.push_str(&text);
                }
            }
            if let Some(status) = run.poll().unwrap() {
                assert!(status.success());
                break;
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(output, "# Hello\n");
    }

    #[test]
    fn cancellation_reaps_a_command_without_waiting_for_its_timeout() {
        let mut run =
            Running::spawn_program(Path::new("/usr/bin/sleep"), Path::new("/"), &["60".into()])
                .unwrap();
        run.cancel().unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            run.drain();
            if let Some(status) = run.poll().unwrap() {
                assert!(!status.success());
                break;
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(5));
        }
    }
}
