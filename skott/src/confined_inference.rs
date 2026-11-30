//! Host-only, loopback-only broker for the confined ACP session.

use std::{
    io::{self, BufRead, BufReader, Read, Write},
    net::{SocketAddr, TcpStream},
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

pub(super) fn serve(
    channel: UnixStream,
    upstream: SocketAddr,
    model: &str,
    deadline: Instant,
    cancel: &CancellationToken,
) -> io::Result<()> {
    channel.set_read_timeout(Some(Duration::from_millis(100)))?;
    channel.set_write_timeout(Some(Duration::from_millis(100)))?;
    let mut channel = BudgetIo {
        stream: channel,
        deadline,
        cancel,
    };
    let mut remaining = 64 * 1024 * 1024;
    for _ in 0..MAX_EXCHANGES {
        let mut size = [0; 4];
        if channel.read(&mut size[..1])? == 0 {
            return Ok(());
        }
        channel.read_exact(&mut size[1..])?;
        let size = u32::from_be_bytes(size) as usize;
        if !(1..=REQUEST_LIMIT).contains(&size) || size > remaining {
            return Err(io::Error::other("inference request budget exceeded"));
        }
        remaining -= size;
        let mut body = vec![0; size];
        channel.read_exact(&mut body)?;
        match request_body(&body, model) {
            Some(body) => {
                if let Err(error) = exchange(&mut channel, upstream, &body, &mut remaining) {
                    if cancel.is_cancelled() {
                        return Ok(());
                    }
                    return Err(error);
                }
            }
            None => frame(
                &mut channel,
                b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            )?,
        }
        frame(&mut channel, &[])?;
    }
    Ok(())
}

fn request_body(bytes: &[u8], model: &str) -> Option<Vec<u8>> {
    let mut body: Value = serde_json::from_slice(bytes).ok()?;
    let fields = body.as_object_mut()?;
    if fields.get("model")?.as_str()? != model
        || !fields
            .get("messages")?
            .as_array()?
            .iter()
            .all(valid_message)
    {
        return None;
    }
    if fields.get("tools").is_some_and(|tools| {
        !tools.as_array().is_some_and(|tools| {
            tools
                .iter()
                .all(|tool| tool["type"] == "function" && tool["function"].is_object())
        })
    }) {
        return None;
    }
    fields.retain(|key, _| {
        matches!(
            key.as_str(),
            "model"
                | "messages"
                | "tools"
                | "tool_choice"
                | "parallel_tool_calls"
                | "stream"
                | "stream_options"
                | "temperature"
                | "top_p"
                | "max_tokens"
                | "max_completion_tokens"
        )
    });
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

fn valid_message(message: &Value) -> bool {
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
                    call["type"] == "function"
                        && call["id"].is_string()
                        && call["function"]["name"].is_string()
                        && call["function"]["arguments"].is_string()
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
    address: SocketAddr,
    body: &[u8],
    remaining: &mut usize,
) -> io::Result<()> {
    let stream = TcpStream::connect_timeout(&address, Duration::from_secs(2))?;
    stream.set_read_timeout(Some(Duration::from_millis(100)))?;
    stream.set_write_timeout(Some(Duration::from_millis(100)))?;
    let mut stream = BudgetIo {
        stream,
        deadline: channel.deadline,
        cancel: channel.cancel,
    };
    write!(
        stream,
        "POST /v1/chat/completions HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
        body.len()
    )?;
    stream.write_all(body)?;
    let mut reader = BufReader::new(stream);
    let Some(headers) = response_headers(&mut reader)? else {
        return frame(
            channel,
            b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
    };
    frame(channel, &headers)?;
    let mut bytes = [0; 8192];
    let mut limit = RESPONSE_LIMIT - headers.len();
    loop {
        let count = reader.read(&mut bytes)?;
        if count == 0 {
            return Ok(());
        }
        if count > limit || count > *remaining {
            return Err(io::Error::other("inference response budget exceeded"));
        }
        limit -= count;
        *remaining -= count;
        frame(channel, &bytes[..count])?;
    }
}

fn response_headers(reader: &mut impl BufRead) -> io::Result<Option<Vec<u8>>> {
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
        return Ok(None);
    }
    let mut output = b"HTTP/1.1 200 OK\r\nConnection: close\r\n".to_vec();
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
                framing = Some("Transfer-Encoding: chunked\r\n".to_owned())
            }
            "content-length" if framing.is_none() => {
                let count = value.parse::<usize>().map_err(io::Error::other)?;
                if count > RESPONSE_LIMIT {
                    return Ok(None);
                }
                framing = Some(format!("Content-Length: {count}\r\n"));
            }
            "content-length" | "transfer-encoding" | "content-encoding" => return Ok(None),
            _ => {}
        }
    }
    let Some(content_type) = content_type else {
        return Ok(None);
    };
    write!(
        output,
        "Content-Type: {content_type}\r\n{}\r\n",
        framing.unwrap_or_default()
    )?;
    Ok(Some(output))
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
            "tools":[{"type":"function","function":{"name":"read_note"}}],
            "max_completion_tokens":100_000,"n":500,"user":"not forwarded","stream":true,
        });
        let forwarded: Value =
            serde_json::from_slice(&request_body(body.to_string().as_bytes(), "pinned").unwrap())
                .unwrap();
        assert_eq!(forwarded["max_tokens"], 4096);
        assert_eq!(forwarded["n"], 1);
        assert!(forwarded.get("user").is_none());
        assert!(request_body(body.to_string().as_bytes(), "other").is_none());
        let mut media = body;
        media["messages"][0]["content"] =
            json!([{"type":"image_url","image_url":{"url":"https://example.invalid/"}}]);
        assert!(request_body(media.to_string().as_bytes(), "pinned").is_none());
    }

    #[test]
    fn confined_inference_rejects_redirects_and_does_not_forward_upstream_headers() {
        assert!(endpoint("http://127.0.0.1:8080").is_some());
        assert!(endpoint("http://127.0.0.1:8080/v1").is_none());
        assert!(endpoint("http://example.invalid:8080").is_none());
        let mut redirect =
            b"HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:15/\r\n\r\n".as_slice();
        assert!(response_headers(&mut redirect).unwrap().is_none());
        let mut stream = b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nSet-Cookie: private\r\nTransfer-Encoding: chunked\r\n\r\n".as_slice();
        let safe = response_headers(&mut stream).unwrap().unwrap();
        assert_eq!(safe, b"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n");
    }
}
