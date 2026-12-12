//! Scoped stderr capture for the process-terminal UI.

use std::fs::File;
use std::io::{self, Read, Write};
use std::net::Shutdown;
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle};

const QUEUE_SIZE: usize = 64;
const LINES_PER_FRAME: usize = 16;
const MAX_LINE_BYTES: usize = 4096;

/// The full-screen UI exclusively owns the terminal. Capture the process's
/// stderr during that ownership, without changing stdout or tracing filters.
/// A reader keeps writes from waiting on the UI even if its queue fills up.
pub(super) struct Diagnostics {
    original: File,
    capture: Option<(UnixStream, JoinHandle<io::Result<()>>)>,
    lines: mpsc::Receiver<String>,
    omitted: Arc<AtomicUsize>,
}

impl Diagnostics {
    pub(super) fn start() -> io::Result<Self> {
        let original = File::from(io::stderr().as_fd().try_clone_to_owned()?);
        let (reader, writer) = UnixStream::pair()?;
        let (send, lines) = mpsc::sync_channel(QUEUE_SIZE);
        let omitted = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&omitted);
        let thread = thread::Builder::new()
            .name("skott-diagnostics".into())
            .spawn(move || read_lines(reader, &send, &count))?;
        if let Err(error) = redirect_stderr(writer.as_fd()) {
            drop(writer);
            let _ = thread.join();
            return Err(error);
        }
        Ok(Self {
            original,
            capture: Some((writer, thread)),
            lines,
            omitted,
        })
    }

    pub(super) fn display_pending(&self, app: &mut super::App) {
        for line in self.lines.try_iter().take(LINES_PER_FRAME) {
            app.push_diagnostic(&line);
        }
        if let Some(notice) = self.omission_notice() {
            app.push_diagnostic(&notice);
        }
    }

    pub(super) fn restore(&mut self) -> io::Result<()> {
        let Some((writer, reader)) = self.capture.take() else {
            return Ok(());
        };
        let restored = redirect_stderr(self.original.as_fd());
        // Shutdown also wakes the reader if a child inherited the socket.
        let shutdown = writer.shutdown(Shutdown::Write);
        drop(writer);
        let drained = reader
            .join()
            .map_err(|_| io::Error::other("diagnostic reader panicked"))
            .and_then(|result| result);
        // The screen is already restored. Preserve messages that arrived
        // after the last draw, including panic and startup diagnostics.
        let pending = (|| {
            let renderer = blad::MarkdownRenderer::with_options(blad::RenderOptions::plain());
            for line in self.lines.try_iter().chain(self.omission_notice()) {
                renderer.render_log(&format!("{line}\n"), &mut &self.original)?;
            }
            Ok(())
        })();
        restored.and(shutdown).and(drained).and(pending)
    }

    pub(super) fn report_error(&self, message: &str) {
        let renderer = blad::MarkdownRenderer::with_options(blad::RenderOptions::plain());
        if let Err(error) = renderer.render_log(&format!("{message}\n"), &mut &self.original) {
            let _ = writeln!(&self.original, "could not write diagnostic: {error}");
        }
    }

    fn omission_notice(&self) -> Option<String> {
        let count = self.omitted.swap(0, Ordering::Relaxed);
        (count > 0).then(|| format!("Omitted {count} application diagnostic line(s)"))
    }
}

impl Drop for Diagnostics {
    fn drop(&mut self) {
        if let Err(error) = self.restore() {
            self.report_error(&format!("skott: cannot restore stderr: {error}"));
        }
    }
}

fn redirect_stderr(fd: BorrowedFd<'_>) -> io::Result<()> {
    loop {
        match nix::unistd::dup2_stderr(fd) {
            Ok(()) => return Ok(()),
            Err(nix::errno::Errno::EINTR | nix::errno::Errno::EBUSY) => {}
            Err(error) => return Err(error.into()),
        }
    }
}

fn read_lines(
    mut reader: impl Read,
    send: &mpsc::SyncSender<String>,
    omitted: &AtomicUsize,
) -> io::Result<()> {
    let mut buffer = [0; MAX_LINE_BYTES];
    let mut line = Vec::new();
    let mut truncated = false;
    loop {
        let count = match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        for chunk in buffer[..count].split_inclusive(|&byte| byte == b'\n') {
            let content = chunk.strip_suffix(b"\n").unwrap_or(chunk);
            let length = content.len().min(MAX_LINE_BYTES - line.len());
            line.extend_from_slice(&content[..length]);
            truncated |= length < content.len();
            if content.len() != chunk.len() {
                send_line(send, omitted, &line, truncated);
                line.clear();
                truncated = false;
            }
        }
    }
    if !line.is_empty() {
        send_line(send, omitted, &line, truncated);
    }
    Ok(())
}

fn send_line(send: &mpsc::SyncSender<String>, omitted: &AtomicUsize, line: &[u8], truncated: bool) {
    let text = String::from_utf8_lossy(line.strip_suffix(b"\r").unwrap_or(line));
    let mut plain = String::with_capacity(text.len());
    let mut rest = text.as_ref();
    // Discard SGR color from the stderr logger; escape any other control text.
    while let Some((before, after)) = rest.split_once("\x1b[") {
        plain.push_str(before);
        match after
            .bytes()
            .position(|byte| !byte.is_ascii_digit() && !matches!(byte, b';' | b':'))
        {
            Some(end) if after.as_bytes()[end] == b'm' => rest = &after[end + 1..],
            _ => {
                plain.push_str("\x1b[");
                rest = after;
            }
        }
    }
    plain.push_str(rest);
    if truncated {
        plain.push_str(" [truncated]");
    }
    if let Err(mpsc::TrySendError::Full(_)) = send.try_send(crate::operational::printable(&plain)) {
        omitted.fetch_add(1, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diagnostic_lines_are_bounded_and_inert() {
        let (send, lines) = mpsc::sync_channel(3);
        let omitted = AtomicUsize::new(0);
        let mut bytes = b"\x1b[33mWARN\x1b[0m \x1b[2J\r\n".to_vec();
        bytes.extend(std::iter::repeat_n(b'x', MAX_LINE_BYTES * 2));
        bytes.extend_from_slice(b"\nfinal");

        read_lines(&bytes[..], &send, &omitted).unwrap();
        let lines: Vec<_> = lines.try_iter().collect();
        assert_eq!(lines[0], "WARN \\u{1b}[2J");
        assert_eq!(lines[1].len(), MAX_LINE_BYTES + " [truncated]".len());
        assert!(lines[1].ends_with(" [truncated]"));
        assert_eq!(lines[2], "final");
        assert_eq!(omitted.into_inner(), 0);
    }

    #[test]
    fn full_diagnostic_queue_counts_omissions_without_blocking() {
        let (send, lines) = mpsc::sync_channel(1);
        let omitted = AtomicUsize::new(0);
        read_lines(&b"first\nsecond\nthird\n"[..], &send, &omitted).unwrap();
        assert_eq!(lines.try_recv().unwrap(), "first");
        assert_eq!(omitted.into_inner(), 2);
    }
}
