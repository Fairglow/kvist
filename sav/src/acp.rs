//! ACP v1 protocol driver for an agent in the host-selected effect scope.

use std::{
    collections::HashSet,
    io::{BufRead, Write},
    path::{Component, Path},
    time::Instant,
};

use agent_client_protocol_schema::{ProtocolVersion, v1 as wire};
use serde::{Deserialize, Deserializer, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};

use crate::{CancellationToken, Error, Result, acp_wire};

const MAX_TURNS: usize = 64;
const MAX_FRAMES: usize = 8192;
const MAX_TRAFFIC_BYTES: usize = 8 * 1024 * 1024;
const MAX_ID_BYTES: usize = 256;
const MAX_TEXT_CHUNK: usize = 8 * 1024;
const MAX_PLAN_ENTRIES: usize = 64;

/// Bounded work for a single connection to an already-started ACP agent.
pub struct SessionRequest<'a> {
    /// Absolute working directory in the sandbox, not a host filesystem grant.
    pub cwd: &'a Path,
    /// One to 64 text prompts. An encoded request must fit one 128 KiB frame.
    pub prompts: &'a [&'a str],
    /// Explicit provider model, checked if the peer reports its active model.
    pub expected_model: Option<&'a str>,
    /// Shared deadline for negotiation and all prompt turns.
    pub deadline: Instant,
    /// Host cancellation for this session; it must also reach the supplied I/O.
    pub cancellation: &'a CancellationToken,
}

/// Stable stop category reported by the peer. It does not certify task completion.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AcpStopReason {
    EndTurn,
    MaxTokens,
    MaxTurnRequests,
    Refusal,
    Cancelled,
}

/// A bounded, advisory plan entry, independent of upstream wire structs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AcpPlanEntry {
    pub content: String,
    pub priority: &'static str,
    pub status: &'static str,
}

/// Why an ACP reverse request was denied. This is not a task outcome.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AcpDenialReason {
    PermissionPolicy,
    NoOneTimeRejection,
    UnsupportedMethod,
}

/// An ACP observation, never an effect request. Redact before persisting.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum AcpEvent {
    #[serde(rename = "acp_output")]
    Output { text: String },
    #[serde(rename = "acp_reasoning")]
    Reasoning { text: String },
    #[serde(rename = "acp_context")]
    Context { used: u64, size: u64 },
    #[serde(rename = "acp_usage")]
    Usage {
        input_tokens: Option<u64>,
        output_tokens: Option<u64>,
        total_tokens: u64,
        cached_input_tokens: Option<u64>,
    },
    #[serde(rename = "acp_plan")]
    Plan { entries: Vec<AcpPlanEntry> },
    #[serde(rename = "acp_tool_call")]
    ToolCall {
        id: String,
        title: String,
        status: &'static str,
    },
    #[serde(rename = "acp_tool_call_update")]
    ToolCallUpdate {
        id: String,
        title: Option<String>,
        status: Option<&'static str>,
    },
    #[serde(rename = "acp_request_denied")]
    RequestDenied {
        method: &'static str,
        tool_kind: Option<&'static str>,
        reason: AcpDenialReason,
    },
    #[serde(rename = "acp_stop")]
    Stop { reason: AcpStopReason },
}

/// Drive the connection without launching a process, granting reverse requests,
/// or replaying a turn. A non-`EndTurn` stop is recorded and ends the session.
///
/// The host must arrange for blocking I/O and the event sink to return on
/// deadline/cancellation. The sink is synchronous, must propagate mandatory
/// recording failures, and must redact untrusted text before publishing it.
/// `cleanup` is called once after the streams are dropped, even on failure.
pub fn run_session(
    reader: impl BufRead,
    writer: impl Write,
    request: SessionRequest<'_>,
    mut record: impl FnMut(AcpEvent) -> Result<()>,
    cleanup: impl FnOnce() -> Result<()>,
) -> Result<AcpStopReason> {
    let result = Driver {
        reader,
        writer,
        request,
        bytes: 0,
        frames: 0,
        tools: HashSet::new(),
    }
    .run(&mut record);

    match cleanup() {
        Ok(()) => result,
        Err(cleanup) => Err(Error::AcpCleanup {
            session: result.err().map(Box::new),
            cleanup: Box::new(cleanup),
        }),
    }
}

struct Driver<'a, R, W> {
    reader: R,
    writer: W,
    request: SessionRequest<'a>,
    bytes: usize,
    frames: usize,
    tools: HashSet<String>,
}

enum Updates<'a> {
    Reject,
    Opening(&'a mut Option<String>),
    Prompt(&'a wire::SessionId),
}

impl<R: BufRead, W: Write> Driver<'_, R, W> {
    fn run(mut self, sink: &mut impl FnMut(AcpEvent) -> Result<()>) -> Result<AcpStopReason> {
        self.check()?;
        let cwd = self.request.cwd;
        if !cwd.is_absolute()
            || cwd.components().any(|part| part == Component::ParentDir)
            || !cwd
                .to_str()
                .is_some_and(|path| path.len() <= 4096 && !path.chars().any(char::is_control))
        {
            return Err(invalid("cwd must be a bounded absolute UTF-8 sandbox path"));
        }
        let prompts = self.request.prompts;
        if !(1..=MAX_TURNS).contains(&prompts.len())
            || prompts.iter().any(|text| {
                text.len() > acp_wire::MAX_FRAME_BYTES
                    || text.trim().is_empty()
                    || text.contains('\0')
            })
        {
            return Err(invalid("expected one to 64 nonblank bounded text prompts"));
        }
        // The schema crate supplies payloads, not framing, correlation or authority.
        self.send(
            1,
            "initialize",
            wire::InitializeRequest::new(ProtocolVersion::V1).client_capabilities(
                wire::ClientCapabilities::new().session(
                    wire::ClientSessionCapabilities::new()
                        .token_usage(wire::TokenUsageCapabilities::new()),
                ),
            ),
        )?;
        let initialized: wire::InitializeResponse = self.receive(1, Updates::Reject, sink)?;
        if initialized.protocol_version != ProtocolVersion::V1 {
            return Err(invalid("initialize did not negotiate ACP v1"));
        }
        self.send(2, "session/new", wire::NewSessionRequest::new(cwd))?;
        let mut opening_session = None;
        let opened: wire::NewSessionResponse =
            self.receive(2, Updates::Opening(&mut opening_session), sink)?;
        validate_id(&opened.session_id.0)?;
        if opening_session
            .as_deref()
            .is_some_and(|id| id != opened.session_id.0.as_ref())
        {
            return Err(invalid("ACP setup update did not match the opened session"));
        }

        for (index, prompt) in (3_u64..).zip(prompts) {
            self.send(
                index,
                "session/prompt",
                wire::PromptRequest::new(
                    opened.session_id.clone(),
                    vec![wire::ContentBlock::Text(wire::TextContent::new(*prompt))],
                ),
            )?;
            let done: wire::PromptResponse =
                match self.receive(index, Updates::Prompt(&opened.session_id), sink) {
                    Err(Error::Cancelled) if self.request.cancellation.is_cancelled() => {
                        self.send_cancel(&opened.session_id)?;
                        return Err(Error::Cancelled);
                    }
                    result => result?,
                };
            let reason = match done.stop_reason {
                wire::StopReason::EndTurn => AcpStopReason::EndTurn,
                wire::StopReason::MaxTokens => AcpStopReason::MaxTokens,
                wire::StopReason::MaxTurnRequests => AcpStopReason::MaxTurnRequests,
                wire::StopReason::Refusal => AcpStopReason::Refusal,
                wire::StopReason::Cancelled => AcpStopReason::Cancelled,
                _ => return Err(invalid("unsupported ACP stop reason")),
            };
            self.emit(sink, AcpEvent::Stop { reason })?;
            if reason != AcpStopReason::EndTurn {
                return Ok(reason);
            }
        }
        Ok(AcpStopReason::EndTurn)
    }

    fn check(&self) -> Result<()> {
        if self.request.cancellation.is_cancelled() {
            Err(Error::Cancelled)
        } else if Instant::now() >= self.request.deadline {
            Err(Error::AcpSessionTimedOut)
        } else {
            Ok(())
        }
    }

    fn send(&mut self, id: u64, method: &'static str, params: impl Serialize) -> Result<()> {
        self.check()?;
        let params = serde_json::to_value(params)
            .map_err(|_| invalid("cannot encode ACP request payload"))?;
        self.write_frame(
            json!({"jsonrpc":"2.0", "id":id, "method":method, "params":params}),
            false,
        )
    }

    fn send_cancel(&mut self, session: &wire::SessionId) -> Result<()> {
        self.write_frame(
            json!({
                "jsonrpc":"2.0", "method":"session/cancel",
                "params": wire::CancelNotification::new(session.clone())
            }),
            true,
        )
    }

    fn check_write(&self, allow_cancelled: bool) -> Result<()> {
        if !allow_cancelled {
            self.check()
        } else if Instant::now() >= self.request.deadline {
            Err(Error::AcpSessionTimedOut)
        } else {
            Ok(())
        }
    }

    fn write_frame(&mut self, envelope: Value, allow_cancelled: bool) -> Result<()> {
        let mut frame = serde_json::to_vec(&envelope)
            .map_err(|_| invalid("cannot encode ACP request envelope"))?;
        if frame.len() > acp_wire::MAX_FRAME_BYTES {
            return Err(invalid("outgoing ACP frame exceeds 128 KiB"));
        }
        frame.push(b'\n');
        self.bytes = charged(self.bytes, frame.len())?;
        let mut pending = frame.as_slice();
        while !pending.is_empty() {
            self.check_write(allow_cancelled)?;
            let result = self.writer.write(pending);
            match result {
                Ok(0) => return Err(invalid("ACP protocol writer stopped accepting bytes")),
                Ok(written) => pending = &pending[written..],
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(error) => {
                    self.check_write(allow_cancelled)?;
                    return Err(io_failure("write protocol frame", error));
                }
            }
        }
        let result = self.writer.flush();
        if let Err(error) = result {
            self.check_write(allow_cancelled)?;
            return Err(io_failure("flush protocol frame", error));
        }
        Ok(())
    }

    fn read_frame(&mut self) -> Result<Envelope> {
        if self.frames >= MAX_FRAMES {
            return Err(invalid("ACP session exceeded 8192 received frames"));
        }
        let mut frame = Vec::new();
        loop {
            self.check()?;
            let available = match self.reader.fill_buf() {
                Ok(bytes) => bytes,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(error) => {
                    self.check()?;
                    return Err(io_failure("read protocol frame", error));
                }
            };
            if available.is_empty() {
                self.check()?;
                return Err(invalid("ACP stream ended in a truncated frame"));
            }
            let room = acp_wire::MAX_FRAME_BYTES + 2 - frame.len();
            let newline = available[..available.len().min(room)]
                .iter()
                .position(|byte| *byte == b'\n');
            let size = newline.map_or(available.len(), |index| index + 1);
            if frame.len() + size > acp_wire::MAX_FRAME_BYTES + 2 {
                return Err(invalid("incoming ACP frame exceeds 128 KiB"));
            }
            self.bytes = charged(self.bytes, size)?;
            frame.extend_from_slice(&available[..size]);
            self.reader.consume(size);
            if newline.is_some() {
                break;
            }
            if frame.len() > acp_wire::MAX_FRAME_BYTES
                && !(frame.len() == acp_wire::MAX_FRAME_BYTES + 1 && frame.ends_with(b"\r"))
            {
                return Err(invalid("incoming ACP frame exceeds 128 KiB"));
            }
        }
        self.check()?;
        self.frames += 1;
        frame.pop();
        acp_wire::decode(&frame).map_err(|error| match error {
            acp_wire::FrameError::Oversized => invalid("incoming ACP frame exceeds 128 KiB"),
            acp_wire::FrameError::Malformed => invalid("malformed ACP JSON-RPC frame"),
        })
    }

    fn receive<T: DeserializeOwned>(
        &mut self,
        expected: u64,
        mut updates: Updates<'_>,
        sink: &mut impl FnMut(AcpEvent) -> Result<()>,
    ) -> Result<T> {
        loop {
            let frame = self.read_frame()?;
            if frame.jsonrpc != "2.0" {
                return Err(invalid("ACP envelope did not declare JSON-RPC 2.0"));
            }
            if let Some(method) = frame.method {
                if frame.result.is_some() || frame.error.is_some() {
                    return Err(invalid(
                        "ACP message with a method carried response members",
                    ));
                }
                if let Some(id) = frame.id {
                    let Updates::Prompt(session) = updates else {
                        return Err(invalid("ACP provider-to-client request outside a prompt"));
                    };
                    self.deny_request(method, id, frame.params, session, sink)?;
                    continue;
                }
                let method = method
                    .as_str()
                    .filter(|method| validate_id(method).is_ok())
                    .ok_or_else(|| invalid("invalid ACP notification method"))?;
                if optional_notification(method) {
                    if !valid_rpc_params(frame.params.as_ref()) {
                        return Err(invalid("invalid ACP optional notification params"));
                    }
                    continue;
                }
                if method != "session/update" {
                    return Err(invalid("unsupported ACP notification method"));
                }
                let params = frame
                    .params
                    .ok_or_else(|| invalid("ACP update has no params"))?;
                if params["update"]["sessionUpdate"] == "config_option_update" {
                    check_reported_model(self.request.expected_model, &params["update"])?;
                }
                match &mut updates {
                    Updates::Reject => {
                        return Err(invalid("ACP session update arrived during initialize"));
                    }
                    Updates::Opening(session) => opening_update(params, session)?,
                    Updates::Prompt(session) => self.update(params, session, sink)?,
                }
                continue;
            }
            if frame.id.as_ref().and_then(Value::as_u64) != Some(expected) {
                return Err(invalid(format!(
                    "ACP response did not match numeric request ID {expected}"
                )));
            }
            if frame.params.is_some() || frame.result.is_some() == frame.error.is_some() {
                return Err(invalid(
                    "ACP response must carry exactly one of result or error",
                ));
            }
            if let Some(error) = frame.error {
                let code = error["code"]
                    .as_i64()
                    .ok_or_else(|| invalid("malformed ACP error"))?;
                return Err(invalid(format!(
                    "ACP request {expected} failed (peer code {code})"
                )));
            }
            let result = frame.result.ok_or_else(|| invalid("missing ACP result"))?;
            if matches!(updates, Updates::Opening(_)) {
                check_reported_model(self.request.expected_model, &result)?;
            }
            return decode_object(result);
        }
    }

    fn deny_request(
        &mut self,
        method: Value,
        id: Value,
        params: Option<Value>,
        session: &wire::SessionId,
        sink: &mut impl FnMut(AcpEvent) -> Result<()>,
    ) -> Result<()> {
        let method = method
            .as_str()
            .filter(|method| validate_id(method).is_ok())
            .ok_or_else(|| invalid("invalid ACP provider-to-client request method"))?;
        if !(id.is_i64() || id.is_u64() || id.as_str().is_some_and(|id| validate_id(id).is_ok())) {
            return Err(invalid("invalid ACP provider-to-client request ID"));
        }
        if !valid_rpc_params(params.as_ref()) {
            return Err(invalid("invalid ACP provider-to-client request params"));
        }
        let (response, tool_kind, reason) = if method == "session/request_permission" {
            let params = params.ok_or_else(|| invalid("ACP permission request has no params"))?;
            let tool_kind = reported_tool_kind(&params["toolCall"]["kind"]);
            let request: wire::RequestPermissionRequest = decode_object(params)?;
            if request.session_id != *session {
                return Err(invalid(
                    "ACP permission request did not match the open session",
                ));
            }
            validate_id(&request.tool_call.tool_call_id.0)?;
            let mut ids = HashSet::new();
            let mut rejection = None;
            for option in request.options {
                validate_id(&option.option_id.0)?;
                if !ids.insert(option.option_id.clone()) {
                    return Err(invalid("duplicate ACP permission option identity"));
                }
                if option.kind == wire::PermissionOptionKind::RejectOnce && rejection.is_none() {
                    rejection = Some(option.option_id);
                }
            }
            let outcome = if self.request.cancellation.is_cancelled() {
                Some(wire::RequestPermissionOutcome::Cancelled)
            } else {
                rejection.map(|id| {
                    wire::RequestPermissionOutcome::Selected(wire::SelectedPermissionOutcome::new(
                        id,
                    ))
                })
            };
            if let Some(outcome) = outcome {
                let result = serde_json::to_value(wire::RequestPermissionResponse::new(outcome))
                    .map_err(|_| invalid("cannot encode ACP permission response"))?;
                (
                    json!({"jsonrpc":"2.0","id":id,"result":result}),
                    tool_kind,
                    AcpDenialReason::PermissionPolicy,
                )
            } else {
                (
                    json!({"jsonrpc":"2.0","id":id,"error":{
                        "code":-32602,"message":"No one-time rejection option"
                    }}),
                    tool_kind,
                    AcpDenialReason::NoOneTimeRejection,
                )
            }
        } else {
            (
                json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Method not found"}}),
                None,
                AcpDenialReason::UnsupportedMethod,
            )
        };
        // Finish a bounded denial reply even if the user cancels during the write.
        self.write_frame(response, true)?;
        self.emit(
            sink,
            AcpEvent::RequestDenied {
                method: callback_label(method),
                tool_kind,
                reason,
            },
        )
    }

    fn emit(&self, sink: &mut impl FnMut(AcpEvent) -> Result<()>, event: AcpEvent) -> Result<()> {
        self.check()?;
        sink(event)?;
        self.check()
    }

    fn update(
        &mut self,
        params: Value,
        session: &wire::SessionId,
        sink: &mut impl FnMut(AcpEvent) -> Result<()>,
    ) -> Result<()> {
        if params["sessionId"].as_str() != Some(&session.0) {
            return Err(invalid("ACP update did not match the open session"));
        }
        let raw = &params["update"];
        let kind = raw["sessionUpdate"].as_str();
        // Some schema fields default on invalid input. Check consumed status and
        // plan shape against the raw payload so malformed observations stay visible.
        let status = if matches!(kind, Some("tool_call" | "tool_call_update")) {
            raw.get("status")
                .filter(|value| !(kind == Some("tool_call_update") && value.is_null()))
                .map(|value| {
                    let text = value
                        .as_str()
                        .ok_or_else(|| invalid("malformed ACP tool status"))?;
                    if !matches!(text, "pending" | "in_progress" | "completed" | "failed") {
                        return Err(invalid("malformed ACP tool status"));
                    }
                    serde_json::from_value::<wire::ToolCallStatus>(value.clone())
                        .map_err(|_| invalid("malformed ACP tool status"))
                        .and_then(tool_status)
                })
                .transpose()?
        } else {
            None
        };
        if kind == Some("tool_call_update")
            && raw
                .get("title")
                .is_some_and(|value| !value.is_null() && !value.is_string())
        {
            return Err(invalid("malformed ACP tool title update"));
        }
        let plan_count = raw["entries"].as_array().map(Vec::len);
        if kind == Some("plan") {
            let entries = raw["entries"]
                .as_array()
                .ok_or_else(|| invalid("malformed or oversized ACP plan"))?;
            if entries.len() > MAX_PLAN_ENTRIES {
                return Err(invalid("malformed or oversized ACP plan"));
            }
            for entry in entries {
                let priority = entry["priority"]
                    .as_str()
                    .ok_or_else(|| invalid("malformed or oversized ACP plan"))?;
                if !matches!(priority, "high" | "medium" | "low") {
                    return Err(invalid("malformed or oversized ACP plan"));
                }
                let entry_status = entry["status"]
                    .as_str()
                    .ok_or_else(|| invalid("malformed or oversized ACP plan"))?;
                if !matches!(entry_status, "pending" | "in_progress" | "completed") {
                    return Err(invalid("malformed or oversized ACP plan"));
                }
            }
        }
        let reasoning = kind == Some("agent_thought_chunk");
        let update: wire::SessionNotification = decode_object(params)?;
        let event = match update.update {
            wire::SessionUpdate::AgentMessageChunk(chunk)
            | wire::SessionUpdate::AgentThoughtChunk(chunk) => {
                let wire::ContentBlock::Text(content) = chunk.content else {
                    return Err(invalid("unsupported nontext ACP output"));
                };
                let mut text = content.text.as_str();
                while !text.is_empty() {
                    let length = text.floor_char_boundary(MAX_TEXT_CHUNK.min(text.len()));
                    let (part, remaining) = text.split_at(length);
                    let event = if reasoning {
                        AcpEvent::Reasoning { text: part.into() }
                    } else {
                        AcpEvent::Output { text: part.into() }
                    };
                    self.emit(sink, event)?;
                    text = remaining;
                }
                return Ok(());
            }
            wire::SessionUpdate::Plan(plan) => {
                if plan_count != Some(plan.entries.len()) || plan.entries.len() > MAX_PLAN_ENTRIES {
                    return Err(invalid("malformed or oversized ACP plan"));
                }
                let entries = plan
                    .entries
                    .into_iter()
                    .map(plan_entry)
                    .collect::<Result<_>>()?;
                AcpEvent::Plan { entries }
            }
            wire::SessionUpdate::ToolCall(call) => {
                validate_id(&call.tool_call_id.0)?;
                let id = call.tool_call_id.0.to_string();
                if !self.tools.insert(id.clone()) {
                    return Err(invalid("duplicate ACP tool call identity"));
                }
                AcpEvent::ToolCall {
                    id,
                    title: excerpt(&call.title, 1024),
                    status: status.unwrap_or("pending"),
                }
            }
            wire::SessionUpdate::ToolCallUpdate(call) => {
                let id = call.tool_call_id.0.to_string();
                if !self.tools.contains(&id) {
                    return Err(invalid(
                        "ACP tool update did not match an observed tool call",
                    ));
                }
                AcpEvent::ToolCallUpdate {
                    id,
                    title: call
                        .fields
                        .title
                        .as_deref()
                        .map(|title| excerpt(title, 1024)),
                    status,
                }
            }
            wire::SessionUpdate::UsageUpdate(usage) => AcpEvent::Context {
                used: usage.used,
                size: usage.size,
            },
            wire::SessionUpdate::TokenUsage(token) => AcpEvent::Usage {
                input_tokens: token.usage.input_tokens,
                output_tokens: token.usage.output_tokens,
                total_tokens: token.usage.total_tokens,
                cached_input_tokens: token.usage.cached_read_tokens,
            },
            wire::SessionUpdate::UserMessageChunk(_)
            | wire::SessionUpdate::AvailableCommandsUpdate(_)
            | wire::SessionUpdate::CurrentModeUpdate(_)
            | wire::SessionUpdate::ConfigOptionUpdate(_)
            | wire::SessionUpdate::SessionInfoUpdate(_) => return Ok(()),
            _ => {
                return Err(invalid(
                    "ACP update requires an unsupported client capability",
                ));
            }
        };
        self.emit(sink, event)
    }
}

fn check_reported_model(expected: Option<&str>, state: &Value) -> Result<()> {
    let Some(expected) = expected else {
        return Ok(());
    };
    let current = &state["models"]["currentModelId"];
    if (!current.is_null() && current.as_str() != Some(expected))
        || state["configOptions"].as_array().is_some_and(|options| {
            options.iter().any(|option| {
                (option["category"] == "model" || option["id"] == "model")
                    && option["currentValue"].as_str() != Some(expected)
            })
        })
    {
        return Err(invalid(
            "ACP agent reported a different model than the explicit selection",
        ));
    }
    Ok(())
}

fn callback_label(method: &str) -> &'static str {
    match method {
        "session/request_permission" => "session/request_permission",
        "elicitation/create" => "elicitation/create",
        "fs/read_text_file" => "fs/read_text_file",
        "fs/write_text_file" => "fs/write_text_file",
        "terminal/create" => "terminal/create",
        "terminal/output" => "terminal/output",
        "terminal/release" => "terminal/release",
        "terminal/wait_for_exit" => "terminal/wait_for_exit",
        "terminal/kill" => "terminal/kill",
        _ => "unknown",
    }
}

fn reported_tool_kind(value: &Value) -> Option<&'static str> {
    const KINDS: &[&str] = &[
        "read",
        "edit",
        "delete",
        "move",
        "search",
        "execute",
        "think",
        "fetch",
        "switch_mode",
        "other",
    ];
    let kind = value.as_str()?;
    KINDS.iter().copied().find(|known| *known == kind)
}

fn valid_rpc_params(params: Option<&Value>) -> bool {
    params.is_none_or(|value| value.is_object() || value.is_array())
}

fn optional_notification(method: &str) -> bool {
    method
        .strip_prefix('_')
        .or_else(|| method.strip_prefix("$/"))
        .is_some_and(|suffix| !suffix.trim().is_empty())
}

fn opening_update(params: Value, opening_session: &mut Option<String>) -> Result<()> {
    let update: wire::SessionNotification = decode_object(params)?;
    // Copilot sends startup warnings as agent text before the open response.
    if !matches!(
        update.update,
        wire::SessionUpdate::AvailableCommandsUpdate(_)
            | wire::SessionUpdate::CurrentModeUpdate(_)
            | wire::SessionUpdate::ConfigOptionUpdate(_)
            | wire::SessionUpdate::SessionInfoUpdate(_)
            | wire::SessionUpdate::UsageUpdate(_)
            | wire::SessionUpdate::AgentMessageChunk(wire::ContentChunk {
                content: wire::ContentBlock::Text(_),
                ..
            })
    ) {
        return Err(invalid("ACP non-setup update arrived during session/new"));
    }
    let id = update.session_id.0.as_ref();
    validate_id(id)?;
    if opening_session.as_deref().is_some_and(|prior| prior != id) {
        return Err(invalid("ACP setup updates referred to multiple sessions"));
    }
    if opening_session.is_none() {
        *opening_session = Some(id.to_owned());
    }
    Ok(())
}

#[derive(Deserialize)]
struct Envelope {
    jsonrpc: String,
    #[serde(default, deserialize_with = "present")]
    id: Option<Value>,
    #[serde(default, deserialize_with = "present")]
    method: Option<Value>,
    #[serde(default, deserialize_with = "present")]
    params: Option<Value>,
    #[serde(default, deserialize_with = "present")]
    result: Option<Value>,
    #[serde(default, deserialize_with = "present")]
    error: Option<Value>,
}

// An explicit null is still a member; it must not turn a reverse request into a notification.
fn present<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<Option<Value>, D::Error> {
    Value::deserialize(deserializer).map(Some)
}

fn decode_object<T: DeserializeOwned>(value: Value) -> Result<T> {
    if !value.is_object() {
        return Err(invalid("ACP payload must be a JSON object"));
    }
    serde_json::from_value(value).map_err(|_| invalid("malformed or unsupported ACP v1 payload"))
}

fn validate_id(id: &str) -> Result<()> {
    if id.trim().is_empty() || id.len() > MAX_ID_BYTES || id.chars().any(char::is_control) {
        return Err(invalid("invalid ACP session or tool identity"));
    }
    Ok(())
}

fn excerpt(value: &str, max_bytes: usize) -> String {
    if value.len() <= max_bytes {
        value.into()
    } else {
        let end = value.floor_char_boundary(max_bytes - 3);
        format!("{}...", &value[..end])
    }
}

fn plan_entry(entry: wire::PlanEntry) -> Result<AcpPlanEntry> {
    use wire::{PlanEntryPriority as Priority, PlanEntryStatus as Status};
    Ok(AcpPlanEntry {
        content: excerpt(&entry.content, 128),
        priority: match entry.priority {
            Priority::High => "high",
            Priority::Medium => "medium",
            Priority::Low => "low",
            _ => return Err(invalid("unsupported ACP plan priority")),
        },
        status: match entry.status {
            Status::Pending => "pending",
            Status::InProgress => "in_progress",
            Status::Completed => "completed",
            _ => return Err(invalid("unsupported ACP plan status")),
        },
    })
}

fn tool_status(status: wire::ToolCallStatus) -> Result<&'static str> {
    use wire::ToolCallStatus::*;
    match status {
        Pending => Ok("pending"),
        InProgress => Ok("in_progress"),
        Completed => Ok("completed"),
        Failed => Ok("failed"),
        _ => Err(invalid("unsupported ACP tool status")),
    }
}

fn charged(previous: usize, bytes: usize) -> Result<usize> {
    let total = previous.saturating_add(bytes);
    if total > MAX_TRAFFIC_BYTES {
        return Err(invalid("ACP session exceeded 8 MiB of protocol traffic"));
    }
    Ok(total)
}

fn invalid(reason: impl Into<String>) -> Error {
    Error::AcpSession {
        reason: reason.into(),
    }
}

fn io_failure(operation: &str, error: std::io::Error) -> Error {
    invalid(format!("cannot {operation}: {}", error.kind()))
}
