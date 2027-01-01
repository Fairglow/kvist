//! Composite session recorder that writes both the NDJSON journal and the
//! structured transcript format that Blad reads.
//!
//! The NDJSON journal (.jsonl) is the operational record. The structured
//! transcript (session.json manifest + messages/*.md) enables source-derived
//! re-theming and faithful reproduction in any viewer.

use std::io;
use std::path::{Path, PathBuf};

use sav::observation::RunJournal;
use sav::{ModelRequest, ModelTurn, ModelUsage, ToolIntent};
use serde_json::json;

use crate::error::Result;
use crate::sandbox::ToolOutcome;
use crate::session::{Recorder, RunSummary};
use crate::session_log::SessionLog;
use crate::transcript_writer::TranscriptWriter;

/// A recorder that writes both the NDJSON journal and the structured transcript.
pub struct SessionTranscript {
    log: SessionLog,
    transcript: TranscriptWriter,
    live: Option<RunJournal>,
    live_number: u64,
    terminal_summary: Option<RunSummary>,
    model: Option<String>,
}

impl SessionTranscript {
    /// Opens a new session, creating both the journal files and the structured
    /// transcript directory.
    pub fn open(
        log_dir: &Path,
        task_id: impl Into<String>,
        model: Option<&str>,
    ) -> io::Result<Self> {
        let log = SessionLog::open(log_dir, task_id)?;
        // The transcript directory uses the same naming convention as the journal
        // files (session-{id}) so it can be found by matching the session id.
        let transcript_dir = format!("session-{}", log.session_id());
        let directory = log
            .journal_path()
            .parent()
            .ok_or_else(|| io::Error::other("session journal has no parent directory"))?;
        let transcript = TranscriptWriter::new(&transcript_dir, directory, model)?;
        Ok(Self {
            log,
            transcript,
            live: None,
            live_number: 0,
            terminal_summary: None,
            model: model.map(str::to_owned),
        })
    }

    /// Opens an operational record outside the agent's writable workspace.
    pub fn open_private_workspace(workdir: &Path, model: &str) -> Result<Self> {
        let directory = crate::headless::control_log_directory(None, workdir)?;
        Self::open(&directory, format!("skott-{model}"), Some(model))
            .map_err(|source| crate::error::io_error("open embedded session record", None, source))
    }

    /// Attaches caller-supplied operational scope.
    pub fn with_metadata(mut self, metadata: crate::session_log::SessionMetadata) -> Self {
        self.log = self.log.with_metadata(metadata);
        self
    }

    pub(crate) fn terminal_summary(&self) -> Option<&RunSummary> {
        self.terminal_summary.as_ref()
    }

    /// Location of the version-one journal.
    pub fn journal_path(&self) -> &Path {
        self.log.journal_path()
    }

    /// Location of the bounded, potentially sensitive transcript.
    pub fn transcript_path(&self) -> &Path {
        self.log.transcript_path()
    }

    /// The native session identifier, after any first-prompt annotation.
    pub fn session_id(&self) -> &str {
        self.log.session_id()
    }

    /// Caller-supplied descriptive label.
    pub fn task_id(&self) -> &str {
        self.log.task_id()
    }

    /// Folds the first few words of a prompt into the session id.
    pub fn annotate_prompt(&mut self, prompt: &str) -> io::Result<()> {
        self.log.annotate_prompt(prompt)
    }

    /// Total input tokens observed.
    pub fn total_input_tokens(&self) -> u64 {
        self.log.total_input_tokens()
    }

    /// Total output tokens observed.
    pub fn total_output_tokens(&self) -> u64 {
        self.log.total_output_tokens()
    }

    /// Total tokens observed.
    pub fn total_tokens(&self) -> u64 {
        self.log.total_tokens()
    }

    /// Elapsed wall-clock time since the session started.
    pub fn elapsed_secs(&self) -> f64 {
        self.log.elapsed_secs()
    }

    fn start_live(&mut self) -> Result<()> {
        if self.live.is_some() {
            return Ok(());
        }
        self.live_number =
            self.live_number
                .checked_add(1)
                .ok_or_else(|| crate::error::Error::Recording {
                    reason: "live run identity exhausted".into(),
                })?;
        let id = format!("{}-{}", self.log.session_id(), self.live_number);
        let path: PathBuf = self
            .log
            .journal_path()
            .with_file_name(format!("session-{id}.events.jsonl"));
        self.live = Some(
            RunJournal::create(
                &path,
                &id,
                json!({"host":"skott","task_id":self.log.task_id(),"canonical_evidence":false}),
            )
            .map_err(|error| crate::error::Error::Recording {
                reason: error.to_string(),
            })?,
        );
        Ok(())
    }

    fn live_record(&mut self, event: serde_json::Value, checkpoint: bool) -> Result<()> {
        if let Some(live) = &mut self.live {
            live.record(&event)
                .and_then(|()| {
                    if checkpoint {
                        live.checkpoint()
                    } else {
                        Ok(())
                    }
                })
                .map_err(|error| crate::error::Error::Recording {
                    reason: error.to_string(),
                })?;
        }
        Ok(())
    }
}

impl Recorder for SessionTranscript {
    fn rollover(&mut self, limit: usize, source: &str, reserve: u32) -> Result<Option<String>> {
        let directory = self.transcript.session_dir();
        let predecessor = directory.join("session.json");
        let log_dir = directory
            .parent()
            .ok_or_else(|| crate::error::Error::Recording {
                reason: "transcript has no parent directory".into(),
            })?;
        let mut successor = Self::open(log_dir, self.log.task_id(), self.model.as_deref())
            .map_err(|error| crate::error::io_error("open context successor", None, error))?;
        if let Some(mut metadata) = self.log.metadata().cloned() {
            metadata.context_limit = limit;
            metadata.context_source = source.into();
            metadata.response_reserve = reserve;
            let path = predecessor
                .strip_prefix(&metadata.working_directory)
                .ok()
                .map(|path| {
                    if matches!(
                        metadata.execution_scope,
                        crate::session_log::ExecutionScope::HostUnconfined
                    ) {
                        predecessor.clone()
                    } else {
                        Path::new(&metadata.write_root).join(path)
                    }
                });
            successor = successor.with_metadata(metadata);
            self.seal_for_rollover(&successor)?;
            *self = successor;
            return Ok(Some(path.unwrap_or(predecessor).display().to_string()));
        }
        self.seal_for_rollover(&successor)?;
        *self = successor;
        Ok(Some(predecessor.display().to_string()))
    }
    fn tool_failure(&mut self, failure: &crate::session::ToolFailure) -> Result<()> {
        let failure = crate::operational::safe_failure(failure);
        self.log.tool_failure(&failure)?;
        self.live_record(
            json!({"type":"tool_failure","data":{"failure":failure}}),
            true,
        )?;
        self.transcript
            .record_notice(&crate::operational::failure_text("call", &failure))
            .map_err(|error| {
                crate::error::io_error("record transcript tool failure", None, error)
            })?;
        Ok(())
    }
    fn model_event(&mut self, event: &sav::ModelStreamEvent) -> Result<()> {
        match event {
            sav::ModelStreamEvent::TextDelta(text) | sav::ModelStreamEvent::ReasoningDelta(text) => {
                self.live_record(json!({
                    "type":if matches!(event,sav::ModelStreamEvent::TextDelta(_)) {"text"} else {"reasoning"},
                    "data":bounded_text(text),"provisional":true,"truncated":text.len()>8192
                }), false)
            }
            sav::ModelStreamEvent::ToolIntent(intent) => self.live_record(
                json!({"type":"tool_proposed","data":{"call_id":intent.id,"name":intent.name}}),false),
        }
    }

    fn control(&mut self, notice: &crate::session::GuidanceNotice) -> Result<()> {
        self.live_record(json!({"type":"control","data":notice}), true)?;
        self.log.control(notice)?;
        self.transcript
            .record_notice(&format!("guidance #{}: {:?}", notice.id.0, notice.state))
            .map_err(|error| crate::error::io_error("record transcript control", None, error))?;
        Ok(())
    }

    fn notice(&mut self, message: &str) -> Result<()> {
        self.log.notice(message)?;
        self.live_record(json!({"type":"note","data":bounded_text(message)}), false)?;
        match self.transcript.record_notice(message) {
            Ok(_) => Ok(()),
            Err(e) => {
                tracing::error!(%e, "record transcript notice failed");
                Err(crate::error::io_error("record transcript notice", None, e))
            }
        }
    }

    fn on_prompt(&mut self, prompt: &str) -> Result<()> {
        self.log.on_prompt(prompt)?;
        self.start_live()?;
        self.live_record(json!({"type":"prompt","data":{"text":bounded_text(prompt),"truncated":prompt.len()>8192}}), true)?;
        self.transcript
            .record_user(prompt)
            .map_err(|e| crate::error::io_error("record transcript user message", None, e))?;
        Ok(())
    }

    fn session_start(&mut self) -> Result<()> {
        self.terminal_summary = None;
        self.start_live()?;
        self.log.session_start()
    }

    fn request(&mut self, request: &ModelRequest, attempt: u32) -> Result<()> {
        self.live_record(
            json!({"type":"model_request","data":{
                "model":request.model,"attempt":attempt,"message_count":request.messages.len(),
                "tool_count":request.tools.len()
            }}),
            false,
        )?;
        self.log.request(request, attempt)
    }

    fn turn_start(&mut self, turn: &ModelTurn) -> Result<usize> {
        let idx = self.log.turn_start(turn)?;
        self.live_record(json!({"type":"model_result","data":{
            "model":turn.model,"text":bounded_text(&turn.text),"text_truncated":turn.text.len()>8192,
            "finish_reason":turn.finish_reason,"tool_count":turn.tool_intents.len(),"usage":turn.usage,
            "timings":turn.timings
        }}), false)?;
        if let Some(reasoning) = turn.reasoning.as_deref()
            && !reasoning.is_empty()
        {
            self.transcript
                .record_reasoning(reasoning)
                .map_err(|e| crate::error::io_error("record transcript reasoning", None, e))?;
        }

        Ok(idx)
    }

    fn turn_finish(
        &mut self,
        turn: usize,
        usage: &Option<ModelUsage>,
        finish_reason: &str,
    ) -> Result<()> {
        self.log.turn_finish(turn, usage, finish_reason)
    }

    fn tool_dispatch(&mut self, turn: usize, intent: &ToolIntent) -> Result<()> {
        self.live_record(
            json!({"type":"tool_dispatch","data":{
                "call_id":intent.id,"name":intent.name
            }}),
            true,
        )?;
        self.log.tool_dispatch(turn, intent)?;
        let args = serde_json::to_string(&intent.arguments).unwrap_or_default();
        self.transcript
            .record_tool_dispatch(&intent.name, &args)
            .map_err(|e| crate::error::io_error("record transcript tool dispatch", None, e))?;
        Ok(())
    }

    fn tool_result(
        &mut self,
        turn: usize,
        call_id: &str,
        tool: &str,
        args: &serde_json::Value,
        outcome: &ToolOutcome,
    ) -> Result<()> {
        self.log.tool_result(turn, call_id, tool, args, outcome)?;
        self.live_record(
            json!({"type":"tool_result","data":{
                "call_id":call_id,"name":tool,"exited":outcome.exited,"status":outcome.status,
                "timed_out":outcome.timed_out,"cancelled":outcome.cancelled,
                "output_limit_exceeded":outcome.output_limit_exceeded
                ,"stderr":crate::operational::printable(&outcome.error_text(8192))
            }}),
            true,
        )?;
        let output = String::from_utf8_lossy(&outcome.stdout);
        if !output.trim().is_empty() {
            self.transcript
                .record_tool_result(tool, &output)
                .map_err(|e| crate::error::io_error("record transcript tool result", None, e))?;
        }
        if !outcome.stderr.is_empty() {
            self.transcript
                .record_tool_result(
                    tool,
                    &format!(
                        "stderr: {}",
                        crate::operational::printable(&outcome.error_text(8192))
                    ),
                )
                .map_err(|error| {
                    crate::error::io_error("record transcript tool stderr", None, error)
                })?;
        }
        Ok(())
    }

    fn message_sequence(&mut self, _kind: &'static str) -> Result<Option<u64>> {
        // Report the exact session-log message-file sequence number the
        // transcript wrote, so a frontend can bind the file number to the
        // content it is presenting and open it by number. The transcript's
        // message sequence is one monotonic counter over all message classes,
        // so the number is kind-agnostic: it is the number of the most recently
        // written message file.
        Ok(Some(self.transcript.sequence()))
    }

    fn session_finish(&mut self, summary: &RunSummary) -> Result<()> {
        // Preserve the actual observed cause and completed counts even when a
        // later required write fails and the native run returns only an error.
        self.terminal_summary = Some(summary.clone());
        self.log.session_finish(summary)?;
        self.live_record(
            json!({"type":"prompt_end","data":{
                "stop_reason":summary.stop_reason,"failure":summary.failure,
                "cancelled":summary.cancelled,"exhausted":summary.exhausted
            }}),
            true,
        )?;
        if let Some(answer) = summary.answer.as_deref() {
            self.transcript
                .record_assistant(answer, true)
                .map_err(|e| crate::error::io_error("record transcript final answer", None, e))?;
        }
        self.transcript
            .complete()
            .map_err(|e| crate::error::io_error("complete transcript", None, e))?;
        if let Some(mut live) = self.live.take() {
            live.finish(summary.disposition())
                .map_err(|error| crate::error::Error::Recording {
                    reason: error.to_string(),
                })?;
        }
        Ok(())
    }
}

impl SessionTranscript {
    fn seal_for_rollover(&mut self, successor: &Self) -> Result<()> {
        self.notice(&format!(
            "Continued in {}.",
            successor
                .transcript
                .session_dir()
                .join("session.json")
                .display()
        ))?;
        self.session_finish(&RunSummary {
            stop_reason: Some(crate::session::StopReason::Limit(
                crate::session::BudgetResource::Context,
            )),
            budget_exhausted: true,
            ..RunSummary::default()
        })
    }
}

fn bounded_text(text: &str) -> &str {
    let mut end = text.len().min(8192);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}
