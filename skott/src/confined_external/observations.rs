use std::{
    collections::{BTreeMap, BTreeSet},
    time::Instant,
};

use sav::{
    acp::{AcpDenialReason, AcpEvent},
    observation::RunJournal,
    runtime::ProgressTelemetry,
};
use serde_json::json;

use crate::session::{Event, EventSink, TokenAccounting};

pub(super) struct Observations {
    pub answer: String,
    pub tools_executed: u32,
    pub permission_interrupted: bool,
    copilot: bool,
    started: Instant,
    context: Option<(usize, usize)>,
    usage: Option<Usage>,
    tools: BTreeMap<String, ReportedTool>,
    shown_denials: BTreeSet<(&'static str, Option<&'static str>, AcpDenialReason)>,
}

struct Usage {
    input: Option<u64>,
    output: Option<u64>,
    total: u64,
    cached_input: Option<u64>,
}

struct ReportedTool {
    title: String,
    finished: bool,
}

impl Observations {
    pub(super) fn new(started: Instant, copilot: bool) -> Self {
        Self {
            answer: String::new(),
            tools_executed: 0,
            permission_interrupted: false,
            copilot,
            started,
            context: None,
            usage: None,
            tools: BTreeMap::new(),
            shown_denials: BTreeSet::new(),
        }
    }

    pub(super) fn observe(
        &mut self,
        journal: Option<&mut RunJournal>,
        sink: &impl EventSink,
        event: AcpEvent,
    ) -> sav::Result<()> {
        let structure = match event {
            AcpEvent::Output { text } => {
                let content = text.trim();
                if self.copilot
                    && content == "Info: Operation cancelled by user"
                    && self
                        .shown_denials
                        .iter()
                        .any(|&(method, ..)| method == "session/request_permission")
                {
                    self.permission_interrupted = true;
                } else {
                    if !content.is_empty() {
                        self.permission_interrupted = false;
                    }
                    let printable = crate::error::terminal_text(&text);
                    self.answer.push_str(&printable);
                    send(sink, Event::Text(printable.into_owned()))?;
                }
                json!({"type":"acp_output","data":{"redacted_bytes":text.len()}})
            }
            AcpEvent::Reasoning { text } => {
                // Emit the reasoning fragment without surrounding
                // whitespace: ACP agents pad thought chunks with trailing
                // blank lines, which are paragraph structure the frontend
                // re-derives, not content of the fragment itself.
                let raw_len = text.len();
                let text = text.trim();
                if !text.is_empty() {
                    send(
                        sink,
                        Event::Reasoning(crate::error::terminal_text(text).into_owned()),
                    )?;
                }
                json!({"type":"acp_reasoning","data":{"redacted_bytes":raw_len}})
            }
            AcpEvent::Plan { entries } => {
                json!({"type":"acp_plan","data":{"entries":entries.len()}})
            }
            AcpEvent::ToolCall { id, title, status } => {
                let title = crate::operational::printable(&title);
                send(
                    sink,
                    Event::ToolCall {
                        description: title.clone(),
                        name: "external".into(),
                        detail: None,
                    },
                )?;
                if let Some(result) = self
                    .tools
                    .entry(id)
                    .or_insert(ReportedTool {
                        title,
                        finished: false,
                    })
                    .result(status)
                {
                    self.tools_executed += 1;
                    send(sink, result)?;
                }
                json!({"type":"acp_tool_call","data":{"status":status}})
            }
            AcpEvent::ToolCallUpdate { id, title, status } => {
                if let Some(tool) = self.tools.get_mut(&id) {
                    if let Some(title) = title {
                        tool.title = crate::operational::printable(&title);
                    }
                    if let Some(result) = status.and_then(|status| tool.result(status)) {
                        self.tools_executed += 1;
                        send(sink, result)?;
                    }
                }
                json!({"type":"acp_tool_call_update","data":{"status":status}})
            }
            AcpEvent::Context { used, size } => {
                self.context = usize::try_from(used)
                    .ok()
                    .zip(usize::try_from(size).ok())
                    .filter(|&(_, size)| size > 0);
                send(sink, self.progress())?;
                json!({"type":"acp_context","data":{"used":used,"size":size}})
            }
            AcpEvent::Usage {
                input_tokens,
                output_tokens,
                total_tokens,
                cached_input_tokens,
            } => {
                self.usage = Some(Usage {
                    input: input_tokens,
                    output: output_tokens,
                    total: total_tokens,
                    cached_input: cached_input_tokens,
                });
                json!({"type":"acp_usage","data":{
                    "input_tokens":input_tokens, "output_tokens":output_tokens,
                    "total_tokens":total_tokens, "cached_input_tokens":cached_input_tokens
                }})
            }
            AcpEvent::RequestDenied {
                method,
                tool_kind,
                reason,
            } => {
                if self.shown_denials.insert((method, tool_kind, reason)) {
                    let detail = match reason {
                        AcpDenialReason::PermissionPolicy => {
                            "additional permission was not granted"
                        }
                        AcpDenialReason::NoOneTimeRejection => {
                            "agent offered no one-time denial option"
                        }
                        AcpDenialReason::UnsupportedMethod => "client method is not supported",
                    };
                    let operation = tool_kind.map_or_else(String::new, |kind| format!(" [{kind}]"));
                    send(
                        sink,
                        Event::Note(format!(
                            "ACP request denied: {method}{operation} — {detail}"
                        )),
                    )?;
                }
                json!({"type":"acp_request_denied","data":{
                    "method":method, "tool_kind":tool_kind, "reason":reason
                }})
            }
            AcpEvent::Stop { reason } => {
                send(sink, self.progress())?;
                json!({"type":"acp_stop","data":{
                    "reason":reason, "elapsed_secs":self.started.elapsed().as_secs_f64(),
                    "tool_results":self.tools_executed
                }})
            }
        };
        if let Some(journal) = journal {
            journal.record(&structure)?;
        }
        Ok(())
    }

    fn progress(&self) -> Event {
        let (used, size) = self.context.unwrap_or_default();
        let usage = self.usage.as_ref();
        Event::Progress {
            token_accounting: if usage.is_some() {
                TokenAccounting::Provider
            } else {
                TokenAccounting::Unavailable
            },
            // Unreported counters show zero because nothing was reported, never an estimate.
            input_tokens: usage.map_or(0, |usage| usage.input.unwrap_or(0)),
            output_tokens: usage.map_or(0, |usage| usage.output.unwrap_or(0)),
            context_tokens: used,
            context_limit: size,
            context_utilization: if size > 0 {
                used as f64 / size as f64
            } else {
                0.0
            },
            compaction_progress: 0.0,
            compactions: 0,
            generation_tokens_per_sec: 0.0,
            average_tokens_per_sec: 0.0,
            total_tokens: usage.map_or(0, |usage| usage.total),
            elapsed_secs: self.started.elapsed().as_secs_f64(),
            telemetry: ProgressTelemetry {
                context_observed: self.context.is_some(),
                capacity_source: if size > 0 { "provider" } else { "" },
                cached_input_tokens: usage.and_then(|usage| usage.cached_input),
                ..ProgressTelemetry::default()
            },
        }
    }
}

impl ReportedTool {
    fn result(&mut self, status: &str) -> Option<Event> {
        if self.finished || !matches!(status, "completed" | "failed") {
            return None;
        }
        self.finished = true;
        Some(Event::ToolResult {
            description: self.title.clone(),
            name: "external".into(),
            failed: status == "failed",
        })
    }
}

fn send(sink: &impl EventSink, event: Event) -> sav::Result<()> {
    sink.send(event).map_err(|error| sav::Error::Observation {
        reason: error.describe(),
    })
}
