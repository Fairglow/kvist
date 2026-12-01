//! Run-scoped host broker. The payload chooses neither provider, endpoint nor model.

mod upstream;
pub(crate) use upstream::{Upstream, checked_provider_socket};

use std::{
    io::{self, BufRead, BufReader, Read, Write},
    net::SocketAddr,
    os::unix::net::UnixStream,
    time::{Duration, Instant},
};

use galla::session_relay::{MAX_EXCHANGES, REQUEST_LIMIT, RESPONSE_LIMIT};
use sav::CancellationToken;
use serde_json::{Value, json};

pub(super) fn endpoint(value: &str) -> Option<SocketAddr> {
    let address = value.strip_prefix("http://")?.trim_end_matches('/');
    let socket: SocketAddr = address.parse().ok()?;
    (socket.ip().is_loopback() && socket.port() != 0).then_some(socket)
}

pub(super) enum RelayError {
    Connect {
        endpoint: SocketAddr,
        source: io::Error,
    },
    Io(io::Error),
    Provider {
        provider: sav::registry::ExternalProvider,
        source: io::Error,
    },
}

impl From<io::Error> for RelayError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

pub(super) fn serve(
    channel: UnixStream,
    upstream: Upstream,
    model: &str,
    deadline: Instant,
    cancel: &CancellationToken,
) -> Result<usize, RelayError> {
    channel.set_read_timeout(Some(Duration::from_millis(100)))?;
    channel.set_write_timeout(Some(Duration::from_millis(100)))?;
    let mut channel = BudgetIo {
        stream: channel,
        deadline,
        cancel,
    };
    let mut remaining = 64 * 1024 * 1024;
    let mut completions = 0;
    for _ in 0..MAX_EXCHANGES {
        let mut size = [0; 4];
        match channel.read(&mut size[..1]) {
            Ok(0) => return Ok(completions),
            Err(_) if cancel.is_cancelled() => return Ok(completions),
            result => {
                result?;
            }
        }
        channel.read_exact(&mut size[1..])?;
        let size = u32::from_be_bytes(size) as usize;
        if !(1..=REQUEST_LIMIT).contains(&size) || size > remaining {
            return Err(io::Error::other("inference request budget exceeded").into());
        }
        remaining -= size;
        let mut body = vec![0; size];
        channel.read_exact(&mut body)?;
        match request_body(&body, model, matches!(upstream, Upstream::Provider(_))) {
            Some(body) => {
                let stream = upstream.connect().map_err(|source| match upstream {
                    Upstream::Local(endpoint) => RelayError::Connect { endpoint, source },
                    Upstream::Provider(provider) => RelayError::Provider { provider, source },
                })?;
                if let Err(error) =
                    exchange(&mut channel, stream, upstream, model, &body, &mut remaining)
                {
                    if cancel.is_cancelled() {
                        return Ok(completions);
                    }
                    return Err(match upstream {
                        Upstream::Provider(provider) => RelayError::Provider {
                            provider,
                            source: error,
                        },
                        Upstream::Local(_) => error.into(),
                    });
                }
                completions += 1;
            }
            None if let Upstream::Provider(provider) = upstream => {
                return Err(RelayError::Provider {
                    provider,
                    source: io::Error::other("invalid model or unsupported inference input"),
                });
            }
            None => frame(
                &mut channel,
                b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            )?,
        }
        frame(&mut channel, &[])?;
    }
    Ok(completions)
}

fn request_body(bytes: &[u8], model: &str, hosted: bool) -> Option<Vec<u8>> {
    let mut body: Value = serde_json::from_slice(bytes).ok()?;
    let fields = body.as_object_mut()?;
    if fields.get("model")?.as_str()? != model
        || !fields
            .get("messages")?
            .as_array()?
            .iter()
            .all(|message| valid_message(message, hosted))
    {
        return None;
    }
    if let Some(tools) = fields.get_mut("tools") {
        for tool in tools.as_array_mut()? {
            if hosted && tool["type"] == "custom" {
                let custom = tool.get("custom")?.as_object()?;
                let name = custom.get("name")?.as_str()?;
                let mut definition = json!({"name":name});
                if let Some(desc) = custom.get("description") {
                    definition["description"] = json!(desc.as_str()?);
                }
                if let Some(format) = custom.get("format") {
                    definition["format"] = match format.get("type")?.as_str()? {
                        "text" => json!({"type":"text"}),
                        "grammar" => {
                            let grammar = format.get("grammar")?;
                            let syntax = grammar.get("syntax")?.as_str()?;
                            if !matches!(syntax, "lark" | "regex") {
                                return None;
                            }
                            json!({"type":"grammar","grammar":{"syntax":syntax,"definition":grammar.get("definition")?.as_str()?}})
                        }
                        _ => return None,
                    };
                }
                *tool = json!({"type":"custom","custom":definition});
                continue;
            }
            if tool["type"] != "function" {
                return None;
            }
            let tool = tool.as_object_mut()?;
            tool.retain(|key, _| matches!(key.as_str(), "type" | "function"));
            let function = tool.get_mut("function")?.as_object_mut()?;
            function.get("name")?.as_str()?;
            function.retain(|key, value| match key.as_str() {
                "name" | "description" => value.is_string(),
                "parameters" => value.is_object(),
                "strict" => value.is_boolean(),
                _ => false,
            });
        }
    }
    if let Some(choice) = fields.get_mut("tool_choice")
        && !matches!(choice.as_str(), Some("auto" | "none" | "required"))
    {
        let kind = match choice["type"].as_str()? {
            "function" => "function",
            "custom" if hosted => "custom",
            _ => return None,
        };
        *choice = json!({"type":kind, (kind): {"name": choice[kind]["name"].as_str()?}});
    }
    fields.retain(|key, value| match key.as_str() {
        "model" | "messages" | "tools" | "tool_choice" => true,
        "parallel_tool_calls" | "stream" => value.is_boolean(),
        "stream_options" => value.is_object(),
        "temperature" | "top_p" | "max_tokens" | "max_completion_tokens" => value.is_number(),
        "reasoning_effort" => {
            hosted
                && matches!(
                    value.as_str(),
                    Some("none" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max")
                )
        }
        _ => false,
    });
    if let Some(options) = fields
        .get_mut("stream_options")
        .and_then(Value::as_object_mut)
    {
        options.retain(|key, value| key == "include_usage" && value.is_boolean());
    }
    let max = ["max_tokens", "max_completion_tokens"]
        .into_iter()
        .filter_map(|name| fields.remove(name))
        .filter_map(|value| value.as_u64().filter(|count| *count > 0))
        .fold(4096, u64::min);
    fields.insert("max_tokens".into(), json!(max));
    fields.insert("n".into(), json!(1));
    serde_json::to_vec(fields)
        .ok()
        .filter(|body| body.len() <= REQUEST_LIMIT)
}

fn valid_message(message: &Value, hosted: bool) -> bool {
    let Some(fields) = message.as_object() else {
        return false;
    };
    if !matches!(
        fields.get("role").and_then(Value::as_str),
        Some("system" | "developer" | "user" | "assistant" | "tool")
    ) || !fields.keys().all(|key| {
        matches!(
            key.as_str(),
            "role" | "content" | "name" | "tool_calls" | "tool_call_id"
        )
    }) {
        return false;
    }
    let content_ok = fields.get("content").is_none_or(|value| {
        value.is_null()
            || value.is_string()
            || value.as_array().is_some_and(|parts| {
                parts.iter().all(|part| {
                    part.as_object().is_some_and(|part| {
                        part.len() == 2
                            && part.get("type").and_then(Value::as_str) == Some("text")
                            && part.get("text").is_some_and(Value::is_string)
                    })
                })
            })
    });
    content_ok
        && fields.get("name").is_none_or(Value::is_string)
        && fields.get("tool_call_id").is_none_or(Value::is_string)
        && fields.get("tool_calls").is_none_or(|calls| {
            calls.as_array().is_some_and(|calls| {
                calls.iter().all(|call| {
                    let (kind, input) = match call["type"].as_str() {
                        Some("function") => ("function", "arguments"),
                        Some("custom") if hosted => ("custom", "input"),
                        _ => return false,
                    };
                    call["id"].is_string()
                        && call[kind]["name"].is_string()
                        && call[kind][input].is_string()
                        && call.as_object().is_some_and(|fields| fields.len() == 3)
                        && call[kind]
                            .as_object()
                            .is_some_and(|fields| fields.len() == 2)
                })
            })
        })
}

fn frame(output: &mut impl Write, data: &[u8]) -> io::Result<()> {
    output.write_all(&(data.len() as u32).to_be_bytes())?;
    output.write_all(data)
}

fn exchange(
    channel: &mut BudgetIo<'_, UnixStream>,
    stream: impl Read + Write,
    upstream: Upstream,
    model: &str,
    body: &[u8],
    remaining: &mut usize,
) -> io::Result<()> {
    let (authority, exact_model) = match upstream {
        Upstream::Local(address) => (address.to_string(), false),
        Upstream::Provider(_) => ("localhost".into(), true),
    };
    let mut stream = BudgetIo {
        stream,
        deadline: channel.deadline,
        cancel: channel.cancel,
    };
    write!(
        stream,
        "POST /v1/chat/completions HTTP/1.1\r\nHost: {authority}\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
        body.len()
    )?;
    stream.write_all(body)?;
    let mut reader = BufReader::new(stream);
    let Some((kind, framing)) = response_headers(&mut reader, exact_model)? else {
        if exact_model {
            return Err(io::Error::other(
                "provider rejected inference or returned an unsupported response; check provider sign-in and model availability",
            ));
        }
        return frame(
            channel,
            b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
    };
    let limit = RESPONSE_LIMIT.min(*remaining);
    let mut raw = reader.take((limit + 1) as u64);
    match framing {
        Framing::Chunked => {
            let mut input = BufReader::new(Chunked {
                input: &mut raw,
                pending: 0,
                done: false,
            });
            forward_completion(channel, &mut input, kind, model, limit, exact_model)?;
        }
        Framing::Length(length) if length <= limit => {
            let mut input = (&mut raw).take(length as u64);
            forward_completion(channel, &mut input, kind, model, limit, exact_model)?;
            if exact_model && input.limit() != 0 {
                let mut tail = [0; 512];
                while input.limit() != 0 {
                    let n = input.read(&mut tail)?;
                    if n == 0 || !tail[..n].iter().all(u8::is_ascii_whitespace) {
                        return Err(io::Error::other("incomplete or trailing provider response"));
                    }
                }
            }
        }
        Framing::Close => forward_completion(channel, &mut raw, kind, model, limit, exact_model)?,
        Framing::Length(_) => return Err(io::Error::other("inference response budget exceeded")),
    }
    let transferred = limit + 1 - raw.limit() as usize;
    if transferred > limit {
        return Err(io::Error::other("inference response budget exceeded"));
    }
    *remaining -= transferred;
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
enum Framing {
    Chunked,
    Length(usize),
    Close,
}

fn response_headers(
    reader: &mut impl BufRead,
    hosted: bool,
) -> io::Result<Option<(&'static str, Framing)>> {
    let mut data = Vec::new();
    loop {
        let room = 8000_usize.saturating_sub(data.len());
        if room == 0 || reader.take(room as u64).read_until(b'\n', &mut data)? == 0 {
            return Err(io::Error::other("upstream headers incomplete"));
        }
        if data.ends_with(b"\r\n\r\n") {
            break;
        }
    }
    let headers = std::str::from_utf8(&data).map_err(io::Error::other)?;
    let mut lines = headers.split("\r\n");
    let status = lines.next().and_then(|line| line.split(' ').nth(1));
    if status != Some("200") {
        if hosted {
            return Err(io::Error::other(match status {
                Some("401" | "403") => {
                    "provider denied access; sign in and authorize the selected model with the provider"
                }
                Some("404") => {
                    "exact model unavailable from the provider adapter; check the provider's model catalog"
                }
                Some("429") => {
                    "provider inference is busy or its budget is exhausted; check the provider adapter"
                }
                Some("400" | "413") => "provider adapter rejected the model request format or size",
                _ => "provider inference failed; check model access and sign-in with the provider",
            }));
        }
        return Ok(None);
    }
    let mut content_type = None;
    let mut framing = None;
    for line in lines.take_while(|line| !line.is_empty()) {
        let (key, value) = line
            .split_once(':')
            .ok_or_else(|| io::Error::other("invalid upstream header"))?;
        let value = value.trim();
        match key.to_ascii_lowercase().as_str() {
            "content-type" if content_type.is_none() => {
                content_type = match value.split(';').next() {
                    Some("application/json") => Some("application/json"),
                    Some("text/event-stream") => Some("text/event-stream"),
                    _ => return Ok(None),
                };
            }
            "transfer-encoding" if framing.is_none() && value.eq_ignore_ascii_case("chunked") => {
                framing = Some(Framing::Chunked)
            }
            "content-length" if framing.is_none() => {
                let count = value.parse::<usize>().map_err(io::Error::other)?;
                if count > RESPONSE_LIMIT {
                    return Ok(None);
                }
                framing = Some(Framing::Length(count));
            }
            "content-type" | "content-length" | "transfer-encoding" | "content-encoding" => {
                return Ok(None);
            }
            _ => {}
        }
    }
    let Some(content_type) = content_type else {
        return Ok(None);
    };
    Ok(Some((content_type, framing.unwrap_or(Framing::Close))))
}

fn forward_completion(
    channel: &mut impl Write,
    input: &mut impl BufRead,
    kind: &str,
    model: &str,
    limit: usize,
    exact_model: bool,
) -> io::Result<()> {
    let header = format!("HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: {kind}\r\n\r\n");
    frame(channel, header.as_bytes())?;
    let mut remaining = limit.saturating_sub(header.len());
    let mut forward = |bytes: &[u8]| {
        remaining = remaining
            .checked_sub(bytes.len())
            .ok_or_else(|| io::Error::other("inference response budget exceeded"))?;
        for chunk in bytes.chunks(8192) {
            frame(channel, chunk)?;
        }
        Ok(())
    };
    if kind == "application/json" {
        let mut bytes = Vec::new();
        input.take((limit + 1) as u64).read_to_end(&mut bytes)?;
        let value = completion(&bytes, model, exact_model)?;
        if exact_model {
            let mut evidence = CompletionEvidence::default();
            evidence.observe(&value, "message")?;
            evidence.require_complete()?;
        }
        return forward(&serde_json::to_vec(&value)?);
    }
    let mut line = Vec::new();
    let mut evidence = CompletionEvidence::default();
    loop {
        line.clear();
        let count = input.take(256 * 1024).read_until(b'\n', &mut line)?;
        if count == 0 || !line.ends_with(b"\n") {
            return Err(io::Error::other(
                "incomplete or oversized inference event stream",
            ));
        }
        let line = line.trim_ascii();
        if line.is_empty() || line.starts_with(b":") {
            continue;
        }
        let data = line
            .strip_prefix(b"data:")
            .ok_or_else(|| io::Error::other("unsupported inference event"))?
            .trim_ascii();
        if data == b"[DONE]" {
            if exact_model {
                evidence.require_complete()?;
            }
            return forward(b"data: [DONE]\n\n");
        }
        let value = completion(data, model, exact_model)?;
        if exact_model {
            evidence.observe(&value, "delta")?;
        }
        let mut event = b"data: ".to_vec();
        serde_json::to_writer(&mut event, &value)?;
        event.extend_from_slice(b"\n\n");
        forward(&event)?;
    }
}

#[derive(Default)]
struct CompletionEvidence {
    has_output: bool,
    finished: bool,
}

impl CompletionEvidence {
    fn observe(&mut self, value: &Value, message: &str) -> io::Result<()> {
        let invalid = || io::Error::other("invalid provider completion choice");
        let choices = value["choices"].as_array().ok_or_else(invalid)?;
        if choices.is_empty() && value["usage"].is_object() {
            return Ok(());
        }
        let [choice] = choices.as_slice() else {
            return Err(invalid());
        };
        if self.finished || choice["index"] != 0 || !choice[message].is_object() {
            return Err(invalid());
        }
        let msg = &choice[message];
        self.has_output |= ["content", "refusal", "reasoning_content"]
            .iter()
            .any(|key| msg[key].as_str().is_some_and(|text| !text.is_empty()))
            || msg["tool_calls"].as_array().is_some_and(|calls| {
                calls.iter().any(|call| {
                    call["function"]["name"].is_string() || call["custom"]["name"].is_string()
                })
            });
        self.finished = match &choice["finish_reason"] {
            Value::Null => false,
            reason
                if matches!(
                    reason.as_str(),
                    Some("stop" | "tool_calls" | "length" | "content_filter")
                ) =>
            {
                true
            }
            _ => return Err(invalid()),
        };
        Ok(())
    }

    fn require_complete(&self) -> io::Result<()> {
        if self.finished && self.has_output {
            Ok(())
        } else {
            Err(io::Error::other(
                "provider returned no completed model output",
            ))
        }
    }
}

fn completion(bytes: &[u8], model: &str, exact_model: bool) -> io::Result<Value> {
    let invalid = || io::Error::other("inference response is not a text chat completion");
    let mut value: Value = serde_json::from_slice(bytes).map_err(|_| invalid())?;
    let fields = value.as_object_mut().ok_or_else(invalid)?;
    if exact_model && fields.get("model").and_then(Value::as_str) != Some(model) {
        return Err(io::Error::other(
            "provider response does not identify the selected model",
        ));
    }
    if exact_model && fields.contains_key("error") {
        return Err(io::Error::other("provider returned an inference error"));
    }
    fields.retain(|key, value| match key.as_str() {
        "id" | "object" => value.is_string(),
        "created" => value.is_u64(),
        "choices" => value.is_array(),
        "usage" => value.is_object() || value.is_null(),
        _ => false,
    });
    fields.insert("model".into(), json!(model));
    if let Some(usage) = fields.get_mut("usage").and_then(Value::as_object_mut) {
        usage.retain(|key, value| {
            matches!(
                key.as_str(),
                "prompt_tokens" | "completion_tokens" | "total_tokens"
            ) && value.is_u64()
        });
    }
    for choice in fields
        .get_mut("choices")
        .and_then(Value::as_array_mut)
        .ok_or_else(invalid)?
    {
        let choice = choice.as_object_mut().ok_or_else(invalid)?;
        choice.retain(|key, value| match key.as_str() {
            "index" => value.is_u64(),
            "delta" | "message" => value.is_object(),
            "finish_reason" => value.is_string() || value.is_null(),
            _ => false,
        });
        for field in ["delta", "message"] {
            let Some(message) = choice.get_mut(field).and_then(Value::as_object_mut) else {
                continue;
            };
            message.retain(|key, value| match key.as_str() {
                "content" | "refusal" | "reasoning_content" | "role" => {
                    value.is_string() || value.is_null()
                }
                "tool_calls" => value.is_array(),
                _ => false,
            });
            if let Some(calls) = message.get_mut("tool_calls").and_then(Value::as_array_mut) {
                for call in calls {
                    let call = call.as_object_mut().ok_or_else(invalid)?;
                    call.retain(|key, value| match key.as_str() {
                        "index" => value.is_u64(),
                        "id" => value.is_string(),
                        "type" => value == "function" || (exact_model && value == "custom"),
                        "function" => value.is_object(),
                        "custom" => exact_model && value.is_object(),
                        _ => false,
                    });
                    if let Some(custom) = call.get_mut("custom").and_then(Value::as_object_mut) {
                        custom.retain(|key, value| {
                            matches!(key.as_str(), "name" | "input") && value.is_string()
                        });
                    }
                    if let Some(function) = call.get_mut("function").and_then(Value::as_object_mut)
                    {
                        function.retain(|key, value| {
                            matches!(key.as_str(), "name" | "arguments") && value.is_string()
                        });
                    }
                }
            }
        }
    }
    Ok(value)
}

struct Chunked<'a, R> {
    input: &'a mut R,
    pending: usize,
    done: bool,
}

impl<R: BufRead> Read for Chunked<'_, R> {
    fn read(&mut self, data: &mut [u8]) -> io::Result<usize> {
        if self.done || data.is_empty() {
            return Ok(0);
        }
        let invalid = || io::Error::other("invalid upstream chunk framing");
        if self.pending == 0 {
            let mut line = String::new();
            (&mut self.input).take(256).read_line(&mut line)?;
            let length = line
                .strip_suffix("\r\n")
                .ok_or_else(invalid)?
                .split(';')
                .next()
                .ok_or_else(invalid)?;
            self.pending = usize::from_str_radix(length, 16).map_err(|_| invalid())?;
            if self.pending == 0 {
                self.done = true;
                return Ok(0);
            }
        }
        let count = data.len().min(self.pending);
        self.input.read_exact(&mut data[..count])?;
        self.pending -= count;
        if self.pending == 0 {
            let mut end = [0; 2];
            self.input.read_exact(&mut end)?;
            if end != *b"\r\n" {
                return Err(invalid());
            }
        }
        Ok(count)
    }
}

struct BudgetIo<'a, T> {
    stream: T,
    deadline: Instant,
    cancel: &'a CancellationToken,
}

impl<T> BudgetIo<'_, T> {
    fn ready<U>(&mut self, mut io: impl FnMut(&mut T) -> io::Result<U>) -> io::Result<U> {
        let until = self.deadline.min(Instant::now() + Duration::from_secs(60));
        loop {
            if self.cancel.is_cancelled() || Instant::now() >= until {
                return Err(io::ErrorKind::TimedOut.into());
            }
            match io(&mut self.stream) {
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock
                            | io::ErrorKind::TimedOut
                            | io::ErrorKind::Interrupted
                    ) => {}
                result => return result,
            }
        }
    }
}

impl<T: Read> Read for BudgetIo<'_, T> {
    fn read(&mut self, data: &mut [u8]) -> io::Result<usize> {
        self.ready(|stream| stream.read(data))
    }
}

impl<T: Write> Write for BudgetIo<'_, T> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.ready(|stream| stream.write(data))
    }

    fn flush(&mut self) -> io::Result<()> {
        self.ready(Write::flush)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn confined_inference_pins_model_and_limits_and_refuses_media() {
        let body = json!({
            "model":"pinned","messages":[{"role":"user","content":[{"type":"text","text":"Hello"}]}],
            "tools":[{"type":"function","function":{"name":"read_note","extra":"private"},"extra":"private"}],
            "max_completion_tokens":100_000,"n":500,"user":"not forwarded","stream":true,
        });
        let forwarded: Value = serde_json::from_slice(
            &request_body(body.to_string().as_bytes(), "pinned", false).unwrap(),
        )
        .unwrap();
        assert_eq!(forwarded["max_tokens"], 4096);
        assert_eq!(forwarded["n"], 1);
        assert!(forwarded.get("user").is_none());
        assert!(!forwarded.to_string().contains("private"));
        assert!(request_body(body.to_string().as_bytes(), "other", false).is_none());
        let mut media = body;
        media["messages"][0]["content"] =
            json!([{"type":"image_url","image_url":{"url":"https://example.invalid/"}}]);
        assert!(request_body(media.to_string().as_bytes(), "pinned", false).is_none());
    }

    #[test]
    fn confined_inference_rejects_redirects_and_does_not_forward_upstream_headers() {
        assert!(endpoint("http://127.0.0.1:8080").is_some());
        assert!(endpoint("http://127.0.0.1:8080/v1").is_none());
        assert!(endpoint("http://example.invalid:8080").is_none());
        let mut redirect =
            b"HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:15/\r\n\r\n".as_slice();
        assert!(response_headers(&mut redirect, false).unwrap().is_none());
        let mut stream = b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nSet-Cookie: private\r\nTransfer-Encoding: chunked\r\n\r\n".as_slice();
        assert_eq!(
            response_headers(&mut stream, false).unwrap(),
            Some(("text/event-stream", Framing::Chunked))
        );
    }

    #[test]
    fn confined_inference_rebuilds_chunked_text_events_without_media_or_custom_fields() {
        let data = b"data: {\"choices\":[{\"delta\":{\"content\":\"hello\",\"audio\":{\"data\":\"PRIVATE\"}}}],\"custom\":\"PRIVATE\"}\n\ndata: [DONE]\n\n";
        let mut wire = format!("{:x}\r\n", data.len()).into_bytes();
        wire.extend(data);
        wire.extend(b"\r\n0\r\n\r\n");
        let mut wire = wire.as_slice();
        let mut body = BufReader::new(Chunked {
            input: &mut wire,
            pending: 0,
            done: false,
        });
        let mut forwarded = Vec::new();
        forward_completion(
            &mut forwarded,
            &mut body,
            "text/event-stream",
            "pinned",
            4096,
            false,
        )
        .unwrap();
        let forwarded = String::from_utf8_lossy(&forwarded);
        assert!(forwarded.contains("hello"));
        assert!(forwarded.contains("data: [DONE]"));
        assert!(!forwarded.contains("PRIVATE"));
        assert!(!forwarded.contains("Transfer-Encoding"));
    }

    #[test]
    fn hosted_stream_requires_output_and_a_terminal_choice_from_the_exact_model() {
        let chunk = |delta: Value, finish: Value, model: &str| {
            format!(
                "data: {}\n\n",
                json!({"model":model,"choices":[{"index":0,"delta":delta,"finish_reason":finish}]})
            )
        };
        let answer = chunk(json!({"content":"answer"}), Value::Null, "selected");
        let stop = chunk(json!({}), json!("stop"), "selected");
        let done = "data: [DONE]\n\n";
        for (stream, ok) in [
            (format!("{answer}{stop}{done}"), true),
            (done.to_owned(), false),
            (format!("{stop}{done}"), false),
            (format!("{answer}{done}"), false),
            (format!("{answer}{stop}"), false),
            (format!("{answer}{stop}{answer}{done}"), false),
            (
                format!(
                    "{}{stop}{done}",
                    chunk(json!({"content":"wrong"}), Value::Null, "other")
                ),
                false,
            ),
        ] {
            assert_eq!(
                forward_completion(
                    &mut Vec::new(),
                    &mut stream.as_bytes(),
                    "text/event-stream",
                    "selected",
                    4096,
                    true
                )
                .is_ok(),
                ok
            );
        }
    }
}
