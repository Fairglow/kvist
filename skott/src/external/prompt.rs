use std::{
    collections::BTreeMap,
    path::PathBuf,
    time::{Duration, Instant},
};

use sav::{
    CancellationToken, CommandSpec, OutputStream, ReasoningEffort, SupervisionPolicy,
    observation::RunJournal,
    registry::{ExternalAgent, ExternalProvider},
    runtime::ProgressTelemetry,
};
use serde::Serialize;
use serde_json::{Value, json};

use crate::{
    Error, Result,
    config::Config,
    session::{Event, EventSink, RunSummary, StopReason, TokenAccounting},
    tui::Overrides,
};

const PERMISSION_DENIED: &str = "Copilot denied a tool permission despite --yolo. Inspect any completed effects before retrying; check Copilot's permission policy or use interactive Copilot.";
const COPILOT_PERMISSION_NOTICE: &str = "HOST UNCONFINED: Copilot auto-approves tools, paths, and URLs (--yolo); provider policies still apply.";

pub(super) struct Agent {
    id: String,
    command: CommandSpec,
    provider: ExternalProvider,
    model: Option<String>,
    logs: Option<PathBuf>,
    policy: SupervisionPolicy,
}

impl Agent {
    pub(super) fn new(
        id: &str,
        agent: &ExternalAgent,
        config: &Config,
        overrides: &Overrides,
        effort: ReasoningEffort,
    ) -> Result<Self> {
        if overrides.profile.is_some()
            || overrides.context_limit.is_some()
            || overrides.response_reserve.is_some()
            || overrides.limits.max_tokens.is_some()
            || overrides.max_turns.is_some()
            || overrides.disable_generation_loop_detection
        {
            return Err(config_error(
                "external prompt mode does not support native tool, context, token or turn controls",
            ));
        }
        let workspace = crate::config::resolve_working_directory(
            overrides
                .cwd
                .as_deref()
                .unwrap_or(&config.working_directory),
        )?;
        let executable = crate::sandbox::resolve_executable(&agent.executable)?.canonicalize()?;
        let executable = executable
            .to_str()
            .ok_or_else(|| config_error("external prompt executable must be UTF-8"))?;
        let mut command = CommandSpec::new(
            executable,
            agent.model.iter().map(|model| format!("--model={model}")),
        )
        .in_directory(&workspace);
        match agent.provider {
            ExternalProvider::Copilot => {
                command.arguments.extend([
                    "--output-format=json".into(),
                    "--stream=off".into(),
                    "--disable-builtin-mcps".into(),
                    "--disable-client-telemetry".into(),
                    "--no-auto-update".into(),
                    "--no-ask-user".into(),
                    "--yolo".into(),
                    format!("--reasoning-effort={}", effort.as_str()),
                ]);
                command = command
                    .without_env(super::COPILOT_ROUTING_ENV)
                    .without_env(&["COPILOT_ALLOW_ALL", "COPILOT_ASSISTED_APPROVAL"]);
            }
            ExternalProvider::Gemini => {
                command.arguments.extend([
                    "--output-format=json".into(),
                    "--approval-mode=auto_edit".into(),
                ]);
            }
            _ => {
                return Err(config_error(
                    "selected provider has no prompt session adapter",
                ));
            }
        }
        let timeout = overrides
            .limits
            .wall_time
            .unwrap_or(Duration::from_secs(86_400));
        let policy = SupervisionPolicy {
            idle_timeout: timeout.min(Duration::from_secs(3_600)),
            attempt_timeout: Some(timeout),
            detect_loops: false,
            max_retries: 0,
            max_output_bytes: 16 * 1024 * 1024,
        };
        policy.validate()?;
        let logs = if overrides.no_logs {
            None
        } else {
            Some(crate::headless::workspace_state_directory(
                overrides.log_dir.as_deref(),
                &workspace,
            )?)
        };
        Ok(Self {
            id: id.into(),
            command,
            provider: agent.provider,
            model: agent.model.clone(),
            logs,
            policy,
        })
    }

    pub(super) fn run(
        &self,
        prompt: &str,
        cancel: &CancellationToken,
        sink: &impl EventSink,
    ) -> Result<RunSummary> {
        if cancel.is_cancelled() {
            return Ok(cancelled());
        }
        if prompt.trim().is_empty() || prompt.len() > 64 * 1024 || prompt.contains('\0') {
            return Err(config_error(
                "external prompt must be nonblank, at most 64 KiB, and contain no NUL",
            ));
        }
        let mut command = self.command.clone();
        command.arguments.push(format!("--prompt={prompt}"));
        let is_copilot = self.provider == ExternalProvider::Copilot;
        if is_copilot {
            sink.send(Event::Note(COPILOT_PERMISSION_NOTICE.into()))?;
        }
        let mut journal = self.open_journal(sink)?;
        let mut copilot = Copilot::default();
        let mut metrics = Metrics::default();
        let started = Instant::now();
        let result = sink
            .send(Event::TurnStart {
                model: self.id.clone(),
            })
            .and_then(|()| {
                sav::run_supervised_observed(&self.policy, &command, cancel, &mut |stream, bytes| {
                    if stream == OutputStream::Stdout && is_copilot {
                        copilot.ingest(bytes, self.model.as_deref(), &mut journal, sink)
                    } else {
                        record(&mut journal, json!({"type":"prompt_output","data":{
                            "stream":if stream == OutputStream::Stdout {"stdout"} else {"stderr"},
                            "redacted_bytes":bytes.len()
                        }}))
                    }
                })
                .map_err(|source| Error::ExternalAgent { source })
            });
        let summary = match result {
            Err(Error::ExternalAgent {
                source: sav::Error::Cancelled,
            }) => Ok(cancelled()),
            Err(error) => Err(error),
            Ok(_) if is_copilot => copilot
                .ingest(b"\n", self.model.as_deref(), &mut journal, sink)
                .map(|()| copilot.summary(self.model.as_deref()))
                .map_err(|source| Error::ExternalAgent { source }),
            Ok(report) => {
                let (summary, reported) = gemini_summary(&report.stdout);
                metrics = reported;
                if let Some(answer) = &summary.answer {
                    sink.send(Event::Text(answer.clone())).map(|()| summary)
                } else {
                    Ok(summary)
                }
            }
        };
        if is_copilot {
            metrics = Metrics {
                turns: Some(copilot.turns),
                tool_calls: Some(u64::from(copilot.tools_executed)),
                usage: copilot.usage,
            };
        }
        let reported = metrics.report(
            started.elapsed(),
            !copilot.incomplete_usage && summary.as_ref().is_ok_and(RunSummary::success),
            &mut journal,
            sink,
        );
        let summary = match (summary, reported) {
            (Ok(summary), Ok(())) => Ok(summary),
            (Ok(summary), Err(Error::Cancelled)) if summary.cancelled => Ok(summary),
            (Ok(_), Err(error)) => Err(error),
            (Err(error), reported) => {
                if let Err(report_error) = reported {
                    tracing::warn!(%report_error, "could not report external prompt metrics");
                }
                Err(error)
            }
        };
        if let Some(mut journal) = journal {
            journal.finish(match &summary {
                Ok(summary) if summary.cancelled => "cancelled",
                Ok(summary) if summary.success() => "completed",
                Ok(_) if copilot.denied => "permission_blocked",
                _ => "failed",
            })?;
        }
        summary
    }

    fn open_journal(&self, sink: &impl EventSink) -> Result<Option<RunJournal>> {
        let Some(logs) = &self.logs else {
            return Ok(None);
        };
        let (logs, _held) = crate::session_log::private_directory(logs)?;
        let nonce = tempfile::Builder::new()
            .prefix("prompt-")
            .tempdir_in(&logs)?;
        let id = nonce
            .path()
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| config_error("cannot construct external prompt run identity"))?;
        let path = logs.join(format!("{id}.events.jsonl"));
        let mut journal = RunJournal::create(
            &path,
            id,
            json!({
                "execution_scope":"host_unconfined", "profile":self.id, "provider":self.provider,
                "model":self.model, "transport":"prompt", "canonical_evidence":false,
                "permission_mode": if self.provider == ExternalProvider::Copilot { "yolo" } else { "auto_edit" },
            }),
        )?;
        sink.send(Event::Note(format!(
            "Run journal: {}",
            crate::error::terminal_text(&path.to_string_lossy())
        )))?;
        journal.checkpoint()?;
        Ok(Some(journal))
    }
}

#[derive(Default)]
struct Copilot {
    line: Vec<u8>,
    answer: String,
    tools: BTreeMap<String, String>,
    tools_executed: u32,
    turns: u32,
    usage: Option<Usage>,
    incomplete_usage: bool,
    model_verified: bool,
    denied: bool,
    failed: bool,
    exit: Option<i64>,
}

impl Copilot {
    fn ingest(
        &mut self,
        bytes: &[u8],
        model: Option<&str>,
        journal: &mut Option<RunJournal>,
        sink: &impl EventSink,
    ) -> sav::Result<()> {
        for part in bytes.split_inclusive(|byte| *byte == b'\n') {
            self.line.extend_from_slice(part);
            if part.ends_with(b"\n") {
                let line = std::mem::take(&mut self.line);
                if !line.iter().all(u8::is_ascii_whitespace) {
                    let event = serde_json::from_slice(&line)
                        .map_err(|_| observation("invalid Copilot prompt JSONL event"))?;
                    self.event(&event, model, journal, sink)?;
                }
                self.line = line;
                self.line.clear();
            }
        }
        Ok(())
    }

    fn event(
        &mut self,
        event: &Value,
        model: Option<&str>,
        journal: &mut Option<RunJournal>,
        sink: &impl EventSink,
    ) -> sav::Result<()> {
        if self.exit.is_some() {
            return Err(observation("unexpected Copilot prompt event after result"));
        }
        let data = &event["data"];
        match event["type"].as_str() {
            Some("session.start") => {
                if let Some(model) = explicit_model(model)
                    && data["selectedModel"].as_str() != Some(model)
                {
                    return Err(observation("Copilot prompt selected a different model"));
                }
                self.model_verified = true;
            }
            Some("assistant.turn_start") => self.answer.clear(),
            Some("assistant.turn_end") => self.turns += 1,
            Some("assistant.usage") => {
                if let Some(usage) = Usage::copilot(data) {
                    self.usage = Some(self.usage.map_or(usage, |total| total.plus(usage)));
                } else {
                    self.incomplete_usage = true;
                }
            }
            Some("assistant.reasoning") => {
                if let Some(text) = data["content"]
                    .as_str()
                    .filter(|text| !text.trim().is_empty())
                {
                    send(sink, Event::Reasoning(crate::operational::printable(text)))?;
                    record(
                        journal,
                        json!({"type":"prompt_reasoning","data":{"redacted_bytes":text.len()}}),
                    )?;
                }
            }
            Some("assistant.message") => {
                if let Some(text) = data["content"]
                    .as_str()
                    .filter(|text| !text.trim().is_empty())
                {
                    let safe = crate::error::terminal_text(text);
                    send(sink, Event::Text(format!("{safe}\n")))?;
                    if matches!(data["phase"].as_str(), None | Some("final_answer"))
                        && (data["toolRequests"].is_null()
                            || data["toolRequests"].as_array().is_some_and(Vec::is_empty))
                    {
                        self.answer = safe.into_owned();
                    }
                    record(
                        journal,
                        json!({"type":"prompt_output","data":{
                            "stream":"stdout","redacted_bytes":text.len()
                        }}),
                    )?;
                }
            }
            Some("tool.execution_start") => {
                self.answer.clear();
                if let Some(id) = data["toolCallId"].as_str() {
                    let description = tool_description(data);
                    self.tools.insert(id.into(), description.clone());
                    send(
                        sink,
                        Event::ToolCall {
                            description,
                            name: "external".into(),
                            detail: None,
                        },
                    )?;
                }
            }
            Some("tool.execution_complete") => {
                let denied = matches!(data["error"]["code"].as_str(), Some("denied" | "rejected"));
                self.denied |= denied;
                if let Some(description) = data["toolCallId"]
                    .as_str()
                    .and_then(|id| self.tools.remove(id))
                {
                    self.tools_executed += 1;
                    send(
                        sink,
                        Event::ToolResult {
                            description,
                            name: "external".into(),
                            failed: data["success"] != true,
                        },
                    )?;
                }
                record(
                    journal,
                    json!({"type":"prompt_tool_result","data":{
                        "success":data["success"].as_bool(),"permission_denied":denied
                    }}),
                )?;
            }
            Some("abort" | "session.error") => self.failed = true,
            Some("result") => {
                let exit = event["exitCode"].as_i64().ok_or_else(|| {
                    observation("Copilot prompt result did not report an exit code")
                })?;
                self.exit = Some(exit);
                record(
                    journal,
                    json!({"type":"prompt_result","data":{"exit_code":exit}}),
                )?;
            }
            Some(_) => {}
            None => return Err(observation("Copilot prompt event did not report its type")),
        }
        Ok(())
    }

    fn summary(&mut self, model: Option<&str>) -> RunSummary {
        let mut summary = if self.denied {
            failure(PERMISSION_DENIED)
        } else if self.failed
            || self.exit != Some(0)
            || (explicit_model(model).is_some() && !self.model_verified)
        {
            failure(
                "Copilot prompt mode did not report a successful run. Run Copilot directly for provider diagnostics.",
            )
        } else if self.answer.trim().is_empty() {
            failure("Copilot prompt mode returned no final answer")
        } else {
            completed(std::mem::take(&mut self.answer))
        };
        summary.turns = self.turns;
        summary.tools_executed = self.tools_executed;
        summary
    }
}

fn tool_description(data: &Value) -> String {
    let name = data["toolName"].as_str().unwrap_or("Copilot tool");
    let args = &data["arguments"];
    let path = args["path"]
        .as_str()
        .or_else(|| args["filePath"].as_str())
        .filter(|path| !path.trim().is_empty() && !path.chars().any(char::is_control));
    let command = args["command"]
        .as_str()
        .and_then(|command| command.split_whitespace().next())
        .filter(|name| {
            name.bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"/-._".contains(&byte))
        });
    let name = crate::operational::printable(name);
    match path.or(command) {
        Some(detail) => crate::operational::printable(&format!(
            "{name}: {}",
            crate::operational::printable(detail)
        )),
        None => name,
    }
}

fn explicit_model(model: Option<&str>) -> Option<&str> {
    model.filter(|model| *model != "auto")
}

fn gemini_summary(output: &[u8]) -> (RunSummary, Metrics) {
    let Ok(data) = serde_json::from_slice::<Value>(output) else {
        return (
            failure("invalid Gemini prompt JSON response"),
            Metrics::default(),
        );
    };
    let stats = &data["stats"];
    let metrics = Metrics {
        tool_calls: stats["tools"]["totalCalls"].as_u64(),
        usage: Usage::gemini(&stats["models"]),
        ..Metrics::default()
    };
    let summary = if !data["error"].is_null() {
        failure(
            "Gemini prompt mode reported an error. Run Gemini directly for provider diagnostics.",
        )
    } else if let Some(answer) = data["response"]
        .as_str()
        .filter(|text| !text.trim().is_empty())
    {
        completed(crate::error::terminal_text(answer).into_owned())
    } else {
        failure("Gemini prompt mode returned no final answer")
    };
    (summary, metrics)
}

#[derive(Clone, Copy, Serialize)]
struct Usage {
    input_tokens: u64,
    output_tokens: u64,
    total_tokens: u64,
    cached_input_tokens: Option<u64>,
}

impl Usage {
    fn copilot(data: &Value) -> Option<Self> {
        let input_tokens = data["inputTokens"].as_u64()?;
        let output_tokens = data["outputTokens"].as_u64()?;
        Some(Self {
            input_tokens,
            output_tokens,
            total_tokens: input_tokens.saturating_add(output_tokens),
            cached_input_tokens: data["cacheReadTokens"].as_u64(),
        })
    }

    fn gemini(models: &Value) -> Option<Self> {
        let mut usages = models.as_object()?.values().map(|model| {
            let tokens = &model["tokens"];
            Some(Self {
                input_tokens: tokens["prompt"].as_u64()?,
                output_tokens: tokens["candidates"].as_u64()?,
                total_tokens: tokens["total"].as_u64()?,
                cached_input_tokens: tokens["cached"].as_u64(),
            })
        });
        let first = usages.next()??;
        usages.try_fold(first, |total, usage| Some(total.plus(usage?)))
    }

    fn plus(self, other: Self) -> Self {
        Self {
            input_tokens: self.input_tokens.saturating_add(other.input_tokens),
            output_tokens: self.output_tokens.saturating_add(other.output_tokens),
            total_tokens: self.total_tokens.saturating_add(other.total_tokens),
            cached_input_tokens: self
                .cached_input_tokens
                .zip(other.cached_input_tokens)
                .map(|(left, right)| left.saturating_add(right)),
        }
    }
}

#[derive(Default)]
struct Metrics {
    turns: Option<u32>,
    tool_calls: Option<u64>,
    usage: Option<Usage>,
}

impl Metrics {
    fn report(
        &self,
        elapsed: Duration,
        completed: bool,
        journal: &mut Option<RunJournal>,
        sink: &impl EventSink,
    ) -> Result<()> {
        let elapsed_secs = elapsed.as_secs_f64();
        record(
            journal,
            json!({"type":"prompt_metrics","data":{
                "elapsed_secs":elapsed_secs, "turns":self.turns, "tool_calls":self.tool_calls,
                "reported_usage":self.usage
            }}),
        )?;
        let usage = self.usage;
        sink.send(Event::Progress {
            token_accounting: if usage.is_some() && completed {
                TokenAccounting::Provider
            } else {
                TokenAccounting::Unavailable
            },
            input_tokens: usage.map_or(0, |usage| usage.input_tokens),
            output_tokens: usage.map_or(0, |usage| usage.output_tokens),
            total_tokens: usage.map_or(0, |usage| usage.total_tokens),
            elapsed_secs,
            context_tokens: 0,
            context_limit: 0,
            context_utilization: 0.0,
            compaction_progress: 0.0,
            compactions: 0,
            generation_tokens_per_sec: 0.0,
            average_tokens_per_sec: 0.0,
            telemetry: ProgressTelemetry {
                cached_input_tokens: usage.and_then(|usage| usage.cached_input_tokens),
                ..ProgressTelemetry::default()
            },
        })?;
        let mut parts = vec![format!("{elapsed_secs:.2}s elapsed")];
        if let Some(turns) = self.turns {
            parts.push(format!("{turns} turns"));
        }
        if let Some(calls) = self.tool_calls {
            parts.push(format!("{calls} reported tool calls"));
        }
        parts.push(usage.map_or_else(
            || "provider token usage unavailable".into(),
            |usage| format!("{} reported tokens", usage.total_tokens),
        ));
        sink.send(Event::Note(format!("Prompt run: {}", parts.join("; "))))
    }
}

fn completed(answer: String) -> RunSummary {
    RunSummary {
        answer: Some(answer),
        stop_reason: Some(StopReason::Completed),
        ..RunSummary::default()
    }
}

fn cancelled() -> RunSummary {
    RunSummary {
        cancelled: true,
        stop_reason: Some(StopReason::Cancelled),
        ..RunSummary::default()
    }
}

fn failure(reason: &str) -> RunSummary {
    RunSummary {
        failure: Some(reason.into()),
        stop_reason: Some(StopReason::Failed),
        ..RunSummary::default()
    }
}

fn config_error(reason: &str) -> Error {
    Error::Config {
        path: None,
        reason: reason.into(),
    }
}

fn observation(reason: &str) -> sav::Error {
    sav::Error::Observation {
        reason: reason.into(),
    }
}

fn record(journal: &mut Option<RunJournal>, event: Value) -> sav::Result<()> {
    if let Some(journal) = journal {
        journal.record(&event)?;
    }
    Ok(())
}

fn send(sink: &impl EventSink, event: Event) -> sav::Result<()> {
    sink.send(event)
        .map_err(|error| observation(&error.describe()))
}
