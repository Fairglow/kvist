//! Live following of verification stages.
//!
//! A [`LiveVerification`] follower renders each runner chunk as it is
//! drained — verbatim, including the tool's own ANSI colouring — to the
//! operator's stderr, then collapses on [`finish`](LiveVerification::finish)
//! into a one-line stage summary. The bounded capture in the sandbox
//! machinery is untouched: evidence and live output cannot diverge.
//!
//! Live output is only meaningful on a terminal. When stderr is not a TTY,
//! the follower records nothing and writes nothing, so captured logs and
//! scripted runs stay clean; the stage start/end diagnostics still narrate
//! the run.

use std::io::{self, IsTerminal, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::sandbox::LiveStream;

/// Whether live verification output can be followed on this terminal.
pub fn live_available() -> bool {
    io::stderr().is_terminal()
}

/// Follows one verification stage's runner output as it drains.
pub struct LiveVerification {
    stage: String,
    /// False when stderr is not a TTY (or the sink was built with `None`).
    live: bool,
    /// Shared with the sink: whether the last forwarded chunk ended on a
    /// newline, so `finish` only terminates a partial trailing line.
    ends_with_newline: Arc<AtomicBool>,
}

impl LiveVerification {
    /// Starts following `stage`, or returns a no-op follower when stderr is
    /// not a terminal. Emits the "live output follows" marker when live.
    pub fn start(stage: &str) -> Self {
        let live = live_available();
        if live {
            crate::run_reporting::live_verification_start(stage);
        }
        Self {
            stage: stage.to_owned(),
            live,
            ends_with_newline: Arc::new(AtomicBool::new(true)),
        }
    }

    /// Starts following without the marker (the caller announced the stage
    /// itself, e.g. with `pre_verification_start`).
    pub fn start_quiet(stage: &str) -> Self {
        Self {
            stage: stage.to_owned(),
            live: live_available(),
            ends_with_newline: Arc::new(AtomicBool::new(true)),
        }
    }

    /// Builds the [`crate::sandbox::ExecutionOptions::live_stdout`] sink for
    /// this follower. Returns `None` when live output is unavailable.
    pub fn sink(&mut self) -> Option<crate::sandbox::LiveStdoutSink> {
        if !self.live {
            return None;
        }
        let ends_with_newline = self.ends_with_newline.clone();
        Some(Box::new(move |_stream: LiveStream, bytes: &[u8]| {
            // Verbatim: the tool's own colouring and control sequences are
            // the operator's view of what the tool is doing.
            let _ = io::stderr().write_all(bytes);
            ends_with_newline.store(
                bytes.last().is_some_and(|byte| *byte == b'\n'),
                Ordering::Relaxed,
            );
            let _ = io::stderr().flush();
        }))
    }

    /// Collapses the live output into the stage summary line. Call once, when
    /// the stage has ended; the summary is the only line left behind.
    pub fn finish(&mut self, success: bool, stdout: &str, _stderr: &str) {
        if self.live && !self.ends_with_newline.load(Ordering::Relaxed) {
            // The last chunk ended mid-line; terminate it so the summary
            // starts on its own line.
            let _ = io::stderr().write_all(b"\n");
            let _ = io::stderr().flush();
        }
        crate::run_reporting::verification_end(
            &self.stage,
            success,
            &crate::run_reporting::test_stats(stdout),
        );
    }
}

/// Builds a `live_stdout` sink that forwards chunks verbatim to stderr when
/// stderr is a terminal, and does nothing otherwise. Used by the pre-run
/// baseline build, where the caller announces start/end itself.
pub fn verbatim_sink() -> Option<crate::sandbox::LiveStdoutSink> {
    if !live_available() {
        return None;
    }
    Some(Box::new(|_stream: LiveStream, bytes: &[u8]| {
        let _ = io::stderr().write_all(bytes);
        let _ = io::stderr().flush();
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sink_is_none_when_not_a_terminal_in_tests() {
        // Test harnesses capture stderr, so live following must be a no-op
        // and produce no output at all.
        let mut follower = LiveVerification::start("cargo test");
        assert!(follower.sink().is_none());
        assert!(!live_available());
    }
}
