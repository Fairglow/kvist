use std::cell::Cell;
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use sav::observation::RunJournal;
use sav::{
    CancellationToken, ModelRequest, ModelStreamEvent, ModelTransport, ModelTurn, ToolIntent,
};
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::{KvistError, Result};

use super::{StreamRedactor, redact, redact_bounded};

/// Diagnostic recording is required independently of whether an observer exists.
pub(super) struct LiveRun {
    started: Instant,
    journal: Mutex<RunJournal>,
    redactions: Vec<String>,
    feed: Mutex<Option<crate::workspace_feed::Writer>>,
}

impl LiveRun {
    pub(super) fn create(
        path: &Path,
        run_id: &str,
        task: &str,
        profile: &str,
        redactions: &[String],
    ) -> Result<Self> {
        let started = Instant::now();
        let mut metadata = json!({"host":"kvist","task_id":task,"profile":profile,"canonical_evidence":false,
                "execution_scope":"protected_task"});
        redact_values(&mut metadata, redactions);
        let identity = format!("kvist-{}", hex::encode(Sha256::digest(run_id.as_bytes())));
        let journal = RunJournal::create(path, &identity, metadata)?;
        blad::diagnostic!(
            "live run journal: {}",
            path.display().to_string().escape_debug()
        );
        let feed = match crate::workspace_feed::Writer::open() {
            Ok(feed) => feed,
            Err(error) => {
                blad::diagnostic!("Skott presentation feed unavailable: {error}");
                None
            }
        };
        let live = Self {
            started,
            journal: Mutex::new(journal),
            redactions: redactions.to_owned(),
            feed: Mutex::new(feed),
        };
        live.present(&json!({"type":"workspace_session","data":path}));
        Ok(live)
    }

    pub(super) fn elapsed_seconds(&self) -> f64 {
        self.started.elapsed().as_secs_f64()
    }

    pub(super) fn presenting(&self) -> bool {
        self.feed.lock().is_ok_and(|feed| feed.is_some())
    }

    pub(super) fn present(&self, value: &serde_json::Value) {
        if let Ok(mut feed) = self.feed.lock()
            && let Some(writer) = feed.as_mut()
            && let Err(error) = writer.send(value)
        {
            *feed = None;
            blad::diagnostic!("Skott presentation feed stopped: {error}");
        }
    }

    pub(super) fn propose_tools(&self, intents: &[ToolIntent], redactions: &[String]) {
        for intent in intents {
            let preview = tool_preview(intent, redactions);
            // Operator narration is regular tool output: name the tool
            // and its bounded, redacted target so the user can follow
            // what the agent is doing (including an overly broad
            // search) without waiting for the turn to end. Content is
            // never echoed here; results are reported by the broker.
            if self.presenting() {
                self.present(&preview);
            } else if std::env::var_os(crate::bark::response::SHELL_RESPONSE).is_none()
                && let Some(label) = preview
                    .get("data")
                    .and_then(|data| data.get("description"))
                    .and_then(serde_json::Value::as_str)
            {
                blad::diagnostic!("tool: {label}");
            }
        }
    }

    pub(super) fn record(&self, event: &serde_json::Value, checkpoint: bool) -> sav::Result<()> {
        let mut journal = self.journal.lock().map_err(|_| sav::Error::Observation {
            reason: "required live journal lock is poisoned".into(),
        })?;
        let mut event = event.clone();
        redact_values(&mut event, &self.redactions);
        journal.record(&event)?;
        if checkpoint {
            journal.checkpoint()?;
        }
        if matches!(
            event["type"].as_str(),
            Some(
                "model_request"
                    | "model_result"
                    | "model_failure"
                    | "tool_result"
                    | "context_compaction"
                    | "context_rollover"
                    | "task_refocus"
                    | "capacity_rejected"
                    | "control"
            )
        ) || (event["type"] == "tool_recovery" && event["data"]["notice"].is_string())
        {
            self.present(&event);
        }
        Ok(())
    }

    fn record_text(&self, text: &str, kind: &str) -> sav::Result<()> {
        let text = redact(text, &self.redactions);
        let mut remaining = text.as_str();
        let mut journal = if kind == "text" {
            Some(self.journal.lock().map_err(|_| sav::Error::Observation {
                reason: "required live journal lock is poisoned".into(),
            })?)
        } else {
            None
        };
        while !remaining.is_empty() {
            // JSON can expand each byte to six bytes; keep envelope headroom.
            let mut end = remaining.len().min(8192);
            while !remaining.is_char_boundary(end) {
                end -= 1;
            }
            let (chunk, rest) = remaining.split_at(end);
            let event = json!({"type":kind,"data":chunk});
            if let Some(journal) = &mut journal {
                journal.record(&event)?;
            }
            self.present(&event);
            remaining = rest;
        }
        Ok(())
    }

    pub(super) fn finish(&self, disposition: &str) -> Result<()> {
        self.journal
            .lock()
            .map_err(|_| {
                KvistError::Sav(sav::Error::Observation {
                    reason: "required live journal lock is poisoned".into(),
                })
            })?
            .finish(disposition)?;
        self.present(&json!({"type":"workspace_end","data":disposition}));
        Ok(())
    }

    pub(super) fn control_path(&self, path: &Path) {
        if std::env::var_os(crate::workspace_feed::ENV).is_some() {
            self.present(&json!({"type":"workspace_control","data":path}));
        } else {
            blad::diagnostic!(
                "private run control: {}",
                path.display().to_string().escape_debug()
            );
        }
    }
}

fn tool_preview(intent: &ToolIntent, redactions: &[String]) -> serde_json::Value {
    let display = |value: &str| {
        let safe = redact_bounded(value, redactions, 256);
        redact_bounded(&safe.escape_debug().to_string(), &[], 256)
    };
    let text = |key| {
        intent
            .arguments
            .get(key)
            .and_then(serde_json::Value::as_str)
    };
    let target = |key, default: &str| {
        text(key)
            .filter(|value| !value.trim().is_empty())
            .map_or_else(|| default.to_owned(), display)
    };
    let name = display(&intent.name);
    let details = match intent.name.as_str() {
        "read_file" => {
            let number = |key| {
                intent
                    .arguments
                    .get(key)
                    .and_then(serde_json::Value::as_u64)
            };
            let range = match (number("start_line"), number("end_line")) {
                (Some(start), Some(end)) => format!(" (lines {start}–{end})"),
                (Some(start), None) => format!(" (from line {start})"),
                (None, Some(end)) => format!(" (through line {end})"),
                (None, None) => String::new(),
            };
            let search = text("search")
                .filter(|search| !search.is_empty())
                .map_or_else(String::new, |search| {
                    format!(" search: {}", display(search))
                });
            format!(
                "{}{range}{search}",
                target("path", "<missing or invalid path>")
            )
        }
        "list_files" => {
            if intent.arguments.as_object().is_some_and(|obj| {
                !obj.contains_key("path") && !obj.contains_key("_malformed_arguments_error")
            }) {
                ".".into()
            } else {
                target("path", "<invalid path>")
            }
        }
        "search_files" => {
            let path = target("path", "<missing or invalid search path>");
            let query = text("query")
                .filter(|query| !query.trim().is_empty())
                .map_or_else(String::new, |query| format!(" query: {}", display(query)));
            format!("{path}{query}")
        }
        "edit_file" | "write_file" => target("destination", "<missing or invalid destination>"),
        "request_dependency" => {
            let dependency = target("name", "<missing dependency name>");
            text("origin")
                .filter(|origin| !origin.is_empty())
                .map_or_else(
                    || dependency.clone(),
                    |origin| {
                        if origin.len() <= 64
                            && origin
                                .bytes()
                                .all(|byte| byte.is_ascii_digit() || byte == b'.')
                        {
                            format!("{dependency} @ {}", display(origin))
                        } else {
                            format!("{dependency} (non-registry origin)")
                        }
                    },
                )
        }
        "propose_decision" => {
            let summary = target("summary", "<missing summary>");
            match text("intent_reference") {
                Some(reference) => format!("{summary} ({})", display(reference)),
                None => summary,
            }
        }
        "report_result" => {
            let summary = target("summary", "<missing summary>");
            let paths = intent
                .arguments
                .get("evidence")
                .and_then(serde_json::Value::as_array)
                .into_iter()
                .flatten()
                .take(3)
                .filter_map(|entry| entry.get("path").and_then(serde_json::Value::as_str))
                .map(display)
                .collect::<Vec<_>>()
                .join(", ");
            if paths.is_empty() {
                summary
            } else {
                format!("{summary} ({paths})")
            }
        }
        _ => String::new(),
    };
    let description = if details.is_empty() {
        name.clone()
    } else {
        format!("{name} {details}")
    };
    json!({"type":"workspace_tool_call","data":{"name":name,"description":description}})
}

#[cfg(test)]
#[test]
fn protected_tool_preview_shows_only_redacted_metadata() {
    let describe = |name: &str, arguments| {
        let intent = ToolIntent {
            id: "call".into(),
            provider_id: None,
            name: name.into(),
            arguments,
        };
        tool_preview(&intent, &["sensitive-value".into()])["data"]["description"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let read = describe(
        "read_file",
        json!({
            "path": "src/sensitive-value.rs", "start_line": 2, "end_line": 5, "search": "fn run\n",
        }),
    );
    assert!(read.contains("src/") && read.contains("(lines 2–5) search: fn run\\n"));
    assert!(!read.contains("sensitive-value"));
    assert_eq!(describe("list_files", json!({})), "list_files .");
    assert!(describe("read_file", json!({})).contains("invalid path"));
    let edit = describe(
        "edit_file",
        json!({
            "destination":"tests/example.rs","replace":"private excerpt","content":"private payload"
        }),
    );
    assert_eq!(edit, "edit_file tests/example.rs");
    assert_eq!(
        describe(
            "request_dependency",
            json!({"name":"example","origin":"https://user:password@example.org"})
        ),
        "request_dependency example (non-registry origin)",
    );
    assert_eq!(
        describe(
            "propose_decision",
            json!({"summary":"Choose the parser","intent_reference":"CONTRACT.md#parser","patch":"private patch"})
        ),
        "propose_decision Choose the parser (CONTRACT.md#parser)",
    );
    let report = describe(
        "report_result",
        json!({"summary":"Ready to verify","evidence":[
            {"path":"tests/example.rs","observation":"private observation"},
            {"path":"src/sensitive-value.rs","observation":"private source"}
        ]}),
    );
    assert!(report.contains("tests/example.rs") && report.contains("src/"));
    assert!(!report.contains("private") && !report.contains("sensitive-value"));
    let search = describe(
        "search_files",
        json!({"path":"src","query":"sensitive-value","file_pattern":".rs"}),
    );
    assert!(search.contains("src") && search.contains("query: "));
    assert!(!search.contains("sensitive-value"));
    assert_eq!(
        describe("search_files", json!({"path":"src"})),
        "search_files src"
    );
    assert!(describe("search_files", json!({})).contains("invalid search path"));
}

pub(super) fn redact_values(value: &mut serde_json::Value, redactions: &[String]) {
    match value {
        serde_json::Value::String(text) => *text = redact(text, redactions),
        serde_json::Value::Array(values) => {
            for value in values {
                redact_values(value, redactions);
            }
        }
        serde_json::Value::Object(fields) => {
            for (key, value) in fields {
                if key != "type" {
                    redact_values(value, redactions);
                }
            }
        }
        _ => {}
    }
}

pub(super) struct ObservedTransport<'a, T> {
    pub(super) transport: T,
    pub(super) live: Option<&'a LiveRun>,
    pub(super) redactions: &'a [String],
    pub(super) returned: &'a Cell<Option<RejectedReturn>>,
}

/// One synchronous attempt's returned outcome, rejected before acceptance.
pub(super) struct RejectedReturn {
    pub(super) result: sav::Result<ModelTurn>,
    pub(super) preserve_model_cause: bool,
}

impl<T: ModelTransport> ObservedTransport<'_, T> {
    fn record(&self, event: &serde_json::Value) -> sav::Result<()> {
        self.live.map_or(Ok(()), |live| live.record(event, false))
    }

    fn request(&self, request: &ModelRequest) -> sav::Result<()> {
        self.record(&json!({"type":"model_request","data":{
            "model":request.model,"message_count":request.messages.len(),"tool_count":request.tools.len(),
            "estimated_input_tokens":sav::runtime::context::estimate_request(request),
            "response_reserve":request.max_output_tokens,
            "reasoning_effort":request.reasoning_effort
        }}))
    }

    fn result(&self, turn: &sav::Result<ModelTurn>) -> sav::Result<()> {
        match turn {
            Ok(turn) => {
                let performance = llama_performance(turn);
                self.record(&json!({"type":"model_result","data":{
                    "model":turn.model,"text":redact_bounded(&turn.text,self.redactions,8192),
                    "text_truncated":turn.text.len()>8192,
                    "reasoning_bytes":turn.reasoning.as_ref().map_or(0, String::len),
                    "finish_reason":turn.finish_reason,
                    "tool_count":turn.tool_intents.len(),"usage":turn.usage,"timings":turn.timings,
                    "performance":performance
                }}))?;
                if self.live.is_some_and(|live| !live.presenting())
                    && std::env::var_os(crate::bark::response::SHELL_RESPONSE).is_none()
                    && let Some(performance) = performance
                {
                    blad::diagnostic!("{}", redact_bounded(&performance, self.redactions, 1024));
                }
                Ok(())
            }
            Err(error) => self.record(&json!({"type":"model_failure","data":{
                "message":redact_bounded(&error.to_string(),self.redactions,1024)
            }})),
        }
    }

    fn reject(
        &self,
        result: sav::Result<ModelTurn>,
        recording: sav::Error,
        preserve_model_cause: bool,
    ) -> sav::Result<ModelTurn> {
        let cause = result.as_ref().err().map_or(String::new(), |source| {
            format!("model operation failed: {source}; ")
        });
        let reason = redact_bounded(
            &format!("{cause}required model result/callback recording failed: {recording}"),
            self.redactions,
            4096,
        );
        self.returned.set(Some(RejectedReturn {
            result,
            preserve_model_cause,
        }));
        Err(sav::Error::Observation { reason })
    }
}

fn llama_performance(turn: &ModelTurn) -> Option<String> {
    if turn.provider != sav::LocalModelProvider::LlamaServer {
        return None;
    }
    let timings = turn.timings?;
    let mut phases = Vec::new();
    let mut phase = |label, seconds: Option<f64>, tokens: Option<u64>| {
        if let Some(seconds) = seconds.filter(|s| s.is_finite() && *s > 0.0) {
            let mut value = format!("{label} {seconds:.3}s");
            if let Some(tokens) = tokens {
                use std::fmt::Write as _;
                let rate = tokens as f64 / seconds;
                if rate.is_finite() {
                    let _ = write!(value, " ({tokens} tok, {rate:.1} tok/s)");
                }
            }
            phases.push(value);
        }
    };
    phase(
        "prefill",
        timings.prompt_seconds,
        timings.prompt_eval_tokens,
    );
    phase(
        "generation",
        timings.generation_seconds,
        timings.generation_tokens,
    );
    if let Some(tokens) = timings.cached_input_tokens {
        phases.push(format!("{tokens} cached input tok"));
    }
    (!phases.is_empty()).then(|| format!("llama-server: {}", phases.join(" | ")))
}

impl<T: ModelTransport> ModelTransport for ObservedTransport<'_, T> {
    fn complete(
        &self,
        request: &ModelRequest,
        cancellation: &CancellationToken,
    ) -> sav::Result<ModelTurn> {
        self.request(request)?;
        let result = self.transport.complete(request, cancellation);
        if let Some(live) = self.live.filter(|live| live.presenting())
            && let Ok(turn) = &result
            && let Some(reasoning) = turn.reasoning.as_deref().filter(|text| !text.is_empty())
        {
            live.present(&json!({
                "type":"reasoning","data":redact_bounded(reasoning, self.redactions, 8192)
            }));
        }
        if let Err(error) = self.result(&result) {
            return self.reject(result, error, true);
        }
        result
    }

    fn stream(
        &self,
        request: &ModelRequest,
        cancellation: &CancellationToken,
        on_event: &mut dyn FnMut(ModelStreamEvent) -> sav::Result<()>,
    ) -> sav::Result<ModelTurn> {
        self.request(request)?;
        let mut redactor = StreamRedactor::new(self.redactions);
        let mut reasoning = StreamRedactor::new(self.redactions);
        let presentation = self.live.filter(|live| live.presenting());
        let mut decode_started = None;
        let mut decode_seconds = 0.0;
        let mut output_chars = 0usize;
        let mut last_sample = 0.0;
        let mut record_error = None;
        let mut callback_stopped = false;
        let mut relay = |event: ModelStreamEvent| {
            if callback_stopped {
                return Err(sav::Error::ModelTransportCancelled);
            }
            if let Some(live) = presentation
                && let ModelStreamEvent::TextDelta(text) | ModelStreamEvent::ReasoningDelta(text) =
                    &event
                && !text.is_empty()
            {
                let now = Instant::now();
                decode_seconds = now
                    .saturating_duration_since(*decode_started.get_or_insert(now))
                    .as_secs_f64();
                output_chars = output_chars.saturating_add(text.chars().count());
                if last_sample == 0.0 || decode_seconds - last_sample >= 0.2 {
                    live.present(&json!({"type":"workspace_decode","data":{
                        "output":output_chars.div_ceil(4),"seconds":decode_seconds
                    }}));
                    last_sample = decode_seconds.max(f64::EPSILON);
                }
            }
            if let ModelStreamEvent::TextDelta(text) = &event {
                let text = redactor.absorb(text);
                if !text.is_empty()
                    && let Some(live) = self.live
                    && let Err(error) = live.record_text(&text, "text")
                {
                    callback_stopped = true;
                    record_error = Some(error);
                    return Err(sav::Error::ModelTransportCancelled);
                }
            }
            if let ModelStreamEvent::ReasoningDelta(text) = &event
                && let Some(live) = self.live.filter(|live| live.presenting())
            {
                live.record_text(&reasoning.absorb(text), "reasoning")?;
            }
            match on_event(event) {
                Ok(()) => Ok(()),
                Err(error) => {
                    callback_stopped = true;
                    if matches!(
                        error,
                        sav::Error::Cancelled | sav::Error::ModelTransportCancelled
                    ) {
                        Err(error)
                    } else {
                        record_error = Some(error);
                        Err(sav::Error::ModelTransportCancelled)
                    }
                }
            }
        };
        let result = self.transport.stream(request, cancellation, &mut relay);
        if let Some(error) = record_error {
            return self.reject(result, error, false);
        }
        let tail = redactor.finish();
        if !tail.is_empty()
            && let Some(live) = self.live
            && let Err(error) = live.record_text(&tail, "text")
        {
            return self.reject(result, error, true);
        }
        if let Some(live) = self.live.filter(|live| live.presenting())
            && let Err(error) = live.record_text(&reasoning.finish(), "reasoning")
        {
            return self.reject(result, error, true);
        }
        if let Some(live) = presentation
            && decode_seconds > last_sample
        {
            live.present(&json!({"type":"workspace_decode","data":{
                "output":output_chars.div_ceil(4),"seconds":decode_seconds
            }}));
        }
        if let Err(error) = self.result(&result) {
            return self.reject(result, error, true);
        }
        result
    }

    fn deadline(&self) -> Duration {
        self.transport.deadline()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sav::observation::JournalFollower;

    #[test]
    fn phase4_failed_stream_callback_is_latched_before_later_callbacks() {
        struct IgnoresCallbackFailure;
        impl ModelTransport for IgnoresCallbackFailure {
            fn complete(&self, _: &ModelRequest, _: &CancellationToken) -> sav::Result<ModelTurn> {
                unreachable!("stream fixture")
            }
            fn stream(
                &self,
                _: &ModelRequest,
                _: &CancellationToken,
                on_event: &mut dyn FnMut(ModelStreamEvent) -> sav::Result<()>,
            ) -> sav::Result<ModelTurn> {
                assert!(on_event(ModelStreamEvent::TextDelta("first".into())).is_err());
                assert!(on_event(ModelStreamEvent::TextDelta("later".into())).is_err());
                Ok(ModelTurn {
                    model: "fixture".into(),
                    text: "not accepted".into(),
                    reasoning: None,
                    tool_intents: vec![],
                    usage: None,
                    finish_reason: sav::FinishReason::Stop,
                    provider: sav::LocalModelProvider::Ollama,
                    response_id: None,
                    provider_request_id: None,
                    timings: None,
                })
            }
            fn deadline(&self) -> Duration {
                Duration::from_secs(5)
            }
        }
        let fixture = tempfile::tempdir_in(".").unwrap();
        let path = fixture.path().join("callback.events.jsonl");
        let live = LiveRun::create(&path, "failed-callback", "task", "fixture", &[]).unwrap();
        let observed = ObservedTransport {
            transport: IgnoresCallbackFailure,
            live: Some(&live),
            redactions: &[],
            returned: &Cell::new(None),
        };
        let request = ModelRequest {
            model: "fixture".into(),
            messages: vec![],
            tools: vec![],
            tool_choice: sav::ToolChoice::None,
            reasoning_effort: None,
            output_schema: None,
            max_output_tokens: Some(256),
        };
        let mut callbacks = 0;
        let result = observed.stream(&request, &CancellationToken::new(), &mut |_| {
            callbacks += 1;
            Err(sav::Error::Observation {
                reason: "injected required callback record failure".into(),
            })
        });
        assert_eq!(callbacks, 1, "broken callback was called again");
        assert!(
            result.is_err(),
            "ignored callback failure fabricated completion"
        );
        live.finish("failed").unwrap();
        assert!(
            !std::fs::read_to_string(path)
                .unwrap()
                .contains("\"type\":\"model_result\"")
        );
    }

    #[test]
    fn cancelled_journaled_stream_event_is_not_presented() {
        struct CancelBeforeEvent<'a> {
            controls: Option<&'a sav::runtime::ControlMailbox>,
        }
        impl ModelTransport for CancelBeforeEvent<'_> {
            fn complete(&self, _: &ModelRequest, _: &CancellationToken) -> sav::Result<ModelTurn> {
                Err(sav::Error::ModelTransportCancelled)
            }

            fn stream(
                &self,
                _: &ModelRequest,
                cancellation: &CancellationToken,
                on_event: &mut dyn FnMut(ModelStreamEvent) -> sav::Result<()>,
            ) -> sav::Result<ModelTurn> {
                let guidance = self
                    .controls
                    .map(|controls| (controls, controls.steer("supplemental constraint").unwrap()));
                if guidance.is_none() {
                    cancellation.cancel();
                }
                let result = on_event(ModelStreamEvent::TextDelta("stale answer".into()));
                if let Some((controls, id)) = guidance {
                    controls.withdraw(id).unwrap();
                }
                result?;
                Err(sav::Error::ModelTransportCancelled)
            }

            fn deadline(&self) -> Duration {
                Duration::from_secs(1)
            }
        }

        let fixture = tempfile::tempdir_in(".").unwrap();
        let path = fixture.path().join("cancelled.events.jsonl");
        let live = LiveRun::create(&path, "cancelled-event", "task", "model", &[]).unwrap();
        let observed = ObservedTransport {
            transport: CancelBeforeEvent { controls: None },
            live: Some(&live),
            redactions: &[],
            returned: &Cell::new(None),
        };
        let cancellation = CancellationToken::new();
        let budget = super::super::TurnBudget::new(Duration::from_secs(5));
        let protected = super::super::generation::DetectedTransport {
            transport: &observed,
            live: Some(&live),
            rejection: &std::cell::Cell::new(None),
            inspection: super::super::generation::Inspection {
                cancellation: &cancellation,
                controls: None,
                budget: &budget,
            },
        };
        let request = ModelRequest {
            model: "fixture".into(),
            messages: vec![sav::ModelMessage::User("original task".into())],
            tools: vec![],
            tool_choice: sav::ToolChoice::None,
            reasoning_effort: None,
            output_schema: None,
            max_output_tokens: Some(256),
        };
        let mut presented = 0;
        let result = protected.stream(&request, &cancellation, &mut |_| {
            presented += 1;
            Ok(())
        });
        assert!(matches!(result, Err(sav::Error::ModelTransportCancelled)));
        assert_eq!(
            presented, 0,
            "cancelled provisional output reached presentation"
        );
        live.finish("cancelled").unwrap();
        let mut follower = JournalFollower::open(&path).unwrap();
        let records = follower.poll().unwrap();
        assert!(records.iter().any(|record| {
            record.event["type"] == "text" && record.event["data"] == "stale answer"
        }));
        assert!(!records.iter().any(|record| {
            matches!(
                record.event["type"].as_str(),
                Some("generation_repetition" | "generation_recovery")
            )
        }));
        assert!(follower.is_finished());

        let controls = sav::runtime::ControlMailbox::default();
        controls.begin_run().unwrap();
        let live = LiveRun::create(
            &fixture.path().join("withdrawn.events.jsonl"),
            "withdrawn-event",
            "task",
            "model",
            &[],
        )
        .unwrap();
        let observed = ObservedTransport {
            transport: CancelBeforeEvent {
                controls: Some(&controls),
            },
            live: Some(&live),
            redactions: &[],
            returned: &Cell::new(None),
        };
        let cancellation = CancellationToken::new();
        let interrupted = std::sync::atomic::AtomicBool::new(false);
        let protected = super::super::generation::DetectedTransport {
            transport: &observed,
            live: Some(&live),
            rejection: &std::cell::Cell::new(None),
            inspection: super::super::generation::Inspection {
                cancellation: &cancellation,
                controls: Some(super::super::generation::Controls {
                    mailbox: &controls,
                    interrupted: &interrupted,
                }),
                budget: &budget,
            },
        };
        let mut presented = 0;
        let result = protected.stream(&request, &cancellation, &mut |_| {
            presented += 1;
            Ok(())
        });
        assert!(matches!(result, Err(sav::Error::ModelTransportCancelled)));
        assert_eq!(presented, 0);
        assert!(!cancellation.is_cancelled());
        assert!(!controls.has_pending());
        assert!(interrupted.load(std::sync::atomic::Ordering::Relaxed));
        live.finish("interrupted").unwrap();
        controls.end_run().unwrap();
    }

    #[test]
    fn large_text_records_preserve_redacted_utf8_and_json_escaping_bounds() {
        let fixture = tempfile::tempdir().unwrap();
        let path = fixture.path().join("run.events.jsonl");
        let live = LiveRun::create(&path, "chunks", "task", "model", &["secret".into()]).unwrap();
        let text = format!("{}secret{}", "a".repeat(8190), "\0\u{03bb}".repeat(40_000));
        live.record_text(&text, "text").unwrap();
        live.finish("success").unwrap();
        let serialized = std::fs::read_to_string(&path).unwrap();
        assert!(serialized.lines().all(|line| line.len() < 65_536));
        assert!(!serialized.contains("secret"));
        let mut follower = JournalFollower::open(&path).unwrap();
        let observed: String = follower
            .poll()
            .unwrap()
            .iter()
            .filter(|record| record.event["type"] == "text")
            .map(|record| record.event["data"].as_str().unwrap())
            .collect();
        assert_eq!(observed, text.replace("secret", "[REDACTED]"));
        assert!(follower.is_finished());
    }

    #[test]
    fn all_diagnostic_values_are_redacted_without_corrupting_envelopes() {
        let fixture = tempfile::tempdir().expect("fixture");
        let path = fixture.path().join("run.events.jsonl");
        let redactions = vec!["private-value".into()];
        let live = LiveRun::create(
            &path,
            "private-value-run",
            "private-value-task",
            "private-value-profile",
            &redactions,
        )
        .expect("live run");
        live.record(
            &json!({"type":"model_result","data":{
                "model":"private-value-model",
                "calls":[{"call_id":"private-value-id","destination":"src/private-value.rs"}]
            }}),
            true,
        )
        .expect("metadata");
        live.finish("success").expect("finish");
        let text = std::fs::read_to_string(&path).expect("journal");
        assert!(!text.contains("private-value"));
        assert!(text.contains("[REDACTED]"));
        let mut follower = JournalFollower::open(&path).expect("follower");
        let events = follower.poll().expect("valid protocol");
        assert!(follower.is_finished());
        assert_eq!(events[1].event["type"], "model_result");
    }
}
