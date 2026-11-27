use std::{
    collections::{BTreeMap, HashSet, VecDeque},
    io::{self, Read, Write},
    net::{IpAddr, SocketAddr, TcpStream},
    str::FromStr,
    time::{Duration, Instant},
};

use serde_json::{Map, Value, json};

use crate::{
    CancellationToken, Error, FinishReason, LocalModelProvider, ModelMessage, ModelRequest,
    ModelStreamEvent, ModelTimings, ModelTransport, ModelTurn, ModelUsage, Result, ToolChoice,
    ToolIntent,
};

const MAX_DEADLINE: Duration = Duration::from_secs(24 * 60 * 60);
const MAX_RESPONSE_BYTES: usize = 16 * 1024 * 1024;
const MAX_REQUEST_BYTES: usize = 8 * 1024 * 1024;
const MAX_MESSAGE_BYTES: usize = 8 * 1024 * 1024;
pub(crate) const MAX_MESSAGES: usize = 1024;
const MAX_TOOLS: usize = 128;
const MAX_OUTPUT_SCHEMA_BYTES: usize = 256 * 1024;
const MAX_OUTPUT_SCHEMA_DEPTH: usize = 32;
const MAX_OUTPUT_SCHEMA_NODES: usize = 4096;
const MAX_OUTPUT_TOKENS: u32 = 1_048_576;
const MAX_HEADER_BYTES: usize = 64 * 1024;
const MAX_RECORD_BYTES: usize = 1024 * 1024;
const IO_POLL_INTERVAL: Duration = Duration::from_millis(100);

/// Default response-header watchdog for streaming model requests (15 seconds).
pub const DEFAULT_SLOT_ALLOCATION_TIMEOUT: Duration = Duration::from_secs(15);

/// Default Time-To-First-Token watchdog timeout for streaming local model requests (45 seconds).
pub const DEFAULT_TTFT_WATCHDOG_TIMEOUT: Duration = Duration::from_secs(45);

/// Serving-capacity discovery is a lightweight metadata read, not a turn. It
/// is capped well below a full turn deadline so a wedged provider cannot stall
/// startup indefinitely, and is otherwise granted the transport's turn deadline:
/// the provider may have to load, or switch to, the selected model first, and a
/// large local model can take several minutes to load and prefill before it
/// answers even a bare metadata probe. A slow model switch is waited for to
/// completion (like the slot-allocation and time-to-first-token phases) instead
/// of timing out, because the model is not yet available rather than failed.
/// A genuinely wedged provider is still bounded by the per-turn deadline.
pub const MAX_CAPACITY_DISCOVERY: Duration = Duration::from_secs(24 * 60 * 60);

/// Direct bounded HTTP transport for local Ollama and llama-server endpoints.
#[derive(Debug, Clone)]
pub struct DirectModelTransport {
    provider: LocalModelProvider,
    endpoint: Endpoint,
    deadline: Duration,
    max_response_bytes: usize,
    slot_allocation_timeout: Duration,
    ttft_watchdog_timeout: Duration,
    cadence_watchdog_timeout: Option<Duration>,
}

#[derive(Debug, Clone)]
struct Endpoint {
    authority: String,
    addresses: Vec<SocketAddr>,
}

#[derive(Debug)]
struct BufferedSocket {
    stream: TcpStream,
    buffered: VecDeque<u8>,
}

#[derive(Debug, Default)]
struct PartialToolCall {
    provider_id: Option<String>,
    name: String,
    arguments: String,
}

#[derive(Debug)]
struct StreamDecoder {
    pending: Vec<u8>,
    state: StreamState,
}

#[derive(Debug)]
enum StreamState {
    OpenAi(OpenAiStreamState),
    Ollama(OllamaStreamState),
}

#[derive(Debug)]
struct OpenAiStreamState {
    requested_model: String,
    text: String,
    reasoning: String,
    calls: BTreeMap<usize, PartialToolCall>,
    terminal: bool,
    finish_reason: Option<FinishReason>,
    model: Option<String>,
    request_id: Option<String>,
    event_id: Option<String>,
    current_event: Option<String>,
    pending_data: String,
    usage: Option<ModelUsage>,
    timings: Option<ModelTimings>,
}

#[derive(Debug)]
struct OllamaStreamState {
    requested_model: String,
    text: String,
    reasoning: String,
    tool_intents: Vec<ToolIntent>,
    terminal: bool,
    finish_reason: Option<FinishReason>,
    model: Option<String>,
    usage: Option<ModelUsage>,
    timings: Option<ModelTimings>,
    provider_ids: HashSet<String>,
}

impl DirectModelTransport {
    /// Creates a local-only transport with explicit deadline and response bound.
    pub fn new(
        provider: LocalModelProvider,
        endpoint: &str,
        deadline: Duration,
        max_response_bytes: usize,
    ) -> Result<Self> {
        Self::with_watchdogs(
            provider,
            endpoint,
            deadline,
            max_response_bytes,
            DEFAULT_SLOT_ALLOCATION_TIMEOUT,
            DEFAULT_TTFT_WATCHDOG_TIMEOUT,
        )
    }

    /// Creates a local transport with explicit deadline, response bound, slot allocation timeout, and TTFT watchdog.
    pub fn with_watchdogs(
        provider: LocalModelProvider,
        endpoint: &str,
        deadline: Duration,
        max_response_bytes: usize,
        slot_allocation_timeout: Duration,
        ttft_watchdog_timeout: Duration,
    ) -> Result<Self> {
        if deadline.is_zero() || deadline > MAX_DEADLINE {
            return Err(Error::InvalidModelTransport {
                reason: "deadline must be between one nanosecond and 24 hours".to_owned(),
            });
        }

        if max_response_bytes == 0 || max_response_bytes > MAX_RESPONSE_BYTES {
            return Err(Error::InvalidModelTransport {
                reason: format!("response limit must be between 1 and {MAX_RESPONSE_BYTES} bytes"),
            });
        }

        if slot_allocation_timeout.is_zero() || slot_allocation_timeout > MAX_DEADLINE {
            return Err(Error::InvalidModelTransport {
                reason: "slot allocation timeout must be between one nanosecond and 24 hours"
                    .to_owned(),
            });
        }

        if ttft_watchdog_timeout.is_zero() || ttft_watchdog_timeout > MAX_DEADLINE {
            return Err(Error::InvalidModelTransport {
                reason: "TTFT watchdog timeout must be between one nanosecond and 24 hours"
                    .to_owned(),
            });
        }

        Ok(Self {
            provider,
            endpoint: parse_endpoint(endpoint)?,
            deadline,
            max_response_bytes,
            slot_allocation_timeout,
            ttft_watchdog_timeout,
            cadence_watchdog_timeout: None,
        })
    }

    /// Configures the streaming response-header watchdog, not a provider slot query.
    pub fn with_slot_timeout(mut self, timeout: Duration) -> Self {
        self.slot_allocation_timeout = timeout;
        self
    }

    /// Configures the Time-To-First-Token watchdog timeout.
    pub fn with_ttft_timeout(mut self, timeout: Duration) -> Self {
        self.ttft_watchdog_timeout = timeout;
        self
    }

    /// Bounds stalls after decoded text, reasoning, or native tool generation progress.
    pub fn with_cadence_timeout(mut self, timeout: Duration) -> Self {
        self.cadence_watchdog_timeout = Some(timeout);
        self
    }

    /// Returns the configured slot allocation timeout.
    pub fn slot_allocation_timeout(&self) -> Duration {
        self.slot_allocation_timeout
    }

    /// Returns the configured TTFT watchdog timeout.
    pub fn ttft_watchdog_timeout(&self) -> Duration {
        self.ttft_watchdog_timeout
    }

    /// Returns the configured inter-token cadence watchdog timeout, if enabled.
    pub fn cadence_watchdog_timeout(&self) -> Option<Duration> {
        self.cadence_watchdog_timeout
    }

    /// Reads selected-model serving capacity without inference or tool execution.
    ///
    /// Missing capacity is distinct from invalid advertised metadata. Discovery
    /// retains the loopback endpoint restriction and a 1-MiB bound, and it is
    /// capped by the transport's turn deadline: the provider may have to load,
    /// or switch to, the selected model before it answers a bare metadata probe,
    /// and a large local model can take several minutes. A slow switch is waited
    /// for to completion instead of timing out; a genuinely wedged provider is
    /// still bounded by the per-turn deadline.
    pub fn context_limit(
        &self,
        model: &str,
        cancellation: &CancellationToken,
    ) -> Result<Option<usize>> {
        if model.trim().is_empty() || model.len() > 256 || model.chars().any(char::is_control) {
            return invalid_request("capacity discovery requires a bounded nonblank model id");
        }
        match self.provider {
            LocalModelProvider::LlamaServer => {
                let deadline = Instant::now() + self.deadline.min(MAX_CAPACITY_DISCOVERY);
                // Many routers list the model but omit serving capacity.
                match self.llama_router_context_limit(model, cancellation, deadline) {
                    Ok(Some(limit)) => Ok(Some(limit)),
                    Ok(None)
                    | Err(Error::ModelProviderStatus {
                        status: 404 | 405 | 501,
                    }) => self.llama_props_context_limit(model, cancellation, deadline),
                    Err(error) => Err(error),
                }
            }
            LocalModelProvider::Ollama => self.ollama_context_limit(model, cancellation),
        }
    }

    /// Read runtime capacity from the model catalog without loading a model.
    fn llama_router_context_limit(
        &self,
        model: &str,
        cancellation: &CancellationToken,
        deadline: Instant,
    ) -> Result<Option<usize>> {
        let bytes = get_bounded(
            &format!("http://{}", self.endpoint.authority),
            "/models",
            Self::capacity_remaining(deadline)?,
            1024 * 1024,
            cancellation,
        )?;
        let value = parse_json(&bytes)?;
        let Some(models) = value.get("data").and_then(Value::as_array) else {
            return malformed("router model metadata must contain a data array");
        };
        if models.len() > 4096 {
            return malformed("router model metadata exceeds 4096 models");
        }
        let selected = models
            .iter()
            .find(|entry| entry.get("id").and_then(Value::as_str) == Some(model))
            .filter(|entry| {
                entry
                    .pointer("/status/value")
                    .is_none_or(|status| status.as_str() == Some("loaded"))
            });
        // context_length and n_ctx_train describe the training window, not the serving slot.
        parse_context_limit(selected.and_then(|entry| entry.pointer("/meta/n_ctx")))
    }

    /// Model-qualified properties can load or switch to the selected model.
    fn llama_props_context_limit(
        &self,
        model: &str,
        cancellation: &CancellationToken,
        deadline: Instant,
    ) -> Result<Option<usize>> {
        let bytes = get_bounded(
            &format!("http://{}", self.endpoint.authority),
            &format!("/props?model={}", query_component(model)),
            Self::capacity_remaining(deadline)?,
            1024 * 1024,
            cancellation,
        )?;
        let value = parse_json(&bytes)?;
        if !value.is_object() {
            return malformed("model capacity metadata must be an object");
        }
        parse_context_limit(value.pointer("/default_generation_settings/n_ctx"))
    }

    /// Ollama capacity discovery: /api/ps lists loaded models with context_length.
    fn ollama_context_limit(
        &self,
        model: &str,
        cancellation: &CancellationToken,
    ) -> Result<Option<usize>> {
        let bytes = get_bounded(
            &format!("http://{}", self.endpoint.authority),
            "/api/ps",
            self.deadline.min(MAX_CAPACITY_DISCOVERY),
            1024 * 1024,
            cancellation,
        )?;
        let value = parse_json(&bytes)?;
        if !value.is_object() {
            return malformed("model capacity metadata must be an object");
        }
        let Some(models) = value.get("models") else {
            return Ok(None);
        };
        let models = models
            .as_array()
            .ok_or_else(|| Error::MalformedModelResponse {
                reason: "loaded model metadata must contain a models array".into(),
            })?;
        if models.len() > 128 {
            return malformed("loaded model metadata exceeds 128 models");
        }
        let implicit_latest = format!("{model}:latest");
        let untagged = model
            .rsplit('/')
            .next()
            .is_some_and(|name| !name.contains([':', '@']));
        let selected = models.iter().find(|entry| {
            ["name", "model"].iter().any(|key| {
                entry
                    .get(key)
                    .and_then(Value::as_str)
                    .is_some_and(|name| name == model || (untagged && name == implicit_latest))
            })
        });
        parse_context_limit(selected.and_then(|entry| entry.get("context_length")))
    }

    /// Reports the provider's currently-loaded model without inference, without
    /// switching, and without widening endpoint authority.
    ///
    /// This is a read-only probe used for active-model-first selection: it reuses
    /// the loopback restriction and the capacity-discovery bounds, and it never
    /// requests a model load or switch. llama-server's unqualified `/props`
    /// describes a standalone server's identity. Router mode instead reads
    /// `/models` and returns an entry whose status is `loaded`; it never uses
    /// the router alias as a model. Both GETs share one deadline. Ollama
    /// `/api/ps` lists loaded models. Errors are returned for callers to report
    /// or deliberately treat as unavailable discovery.
    pub fn loaded_model(&self, cancellation: &CancellationToken) -> Result<Option<String>> {
        let deadline = Instant::now() + self.deadline.min(MAX_CAPACITY_DISCOVERY);
        let bytes = get_bounded(
            &format!("http://{}", self.endpoint.authority),
            match self.provider {
                LocalModelProvider::LlamaServer => "/props",
                LocalModelProvider::Ollama => "/api/ps",
            },
            deadline.saturating_duration_since(Instant::now()),
            1024 * 1024,
            cancellation,
        )?;
        let value = parse_json(&bytes)?;
        if !value.is_object() {
            return malformed("active model metadata must be an object");
        }
        match self.provider {
            LocalModelProvider::LlamaServer => {
                if value.get("role").and_then(Value::as_str) == Some("router") {
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        return Err(Error::ModelTransportTimedOut);
                    }
                    let bytes = get_bounded(
                        &format!("http://{}", self.endpoint.authority),
                        "/models",
                        remaining,
                        1024 * 1024,
                        cancellation,
                    )?;
                    let catalog = parse_json(&bytes)?;
                    let models =
                        catalog
                            .get("data")
                            .and_then(Value::as_array)
                            .ok_or_else(|| Error::MalformedModelResponse {
                                reason: "router metadata must contain a data array".into(),
                            })?;
                    if models.len() > 128 {
                        return malformed("router metadata exceeds 128 models");
                    }
                    let loaded = models.iter().find(|entry| {
                        entry.pointer("/status/value").and_then(Value::as_str) == Some("loaded")
                    });
                    return Self::loaded_model_id(loaded.and_then(|entry| entry.get("id")));
                }
                for key in ["model", "model_alias", "model_path"] {
                    if let Some(name) = Self::loaded_model_id(value.get(key))? {
                        return Ok(Some(name));
                    }
                }
                Ok(None)
            }
            LocalModelProvider::Ollama => {
                let models = value
                    .get("models")
                    .and_then(Value::as_array)
                    .ok_or_else(|| Error::MalformedModelResponse {
                        reason: "loaded model metadata must contain a models array".into(),
                    })?;
                if models.len() > 128 {
                    return malformed("loaded model metadata exceeds 128 models");
                }
                let name = models
                    .iter()
                    .find_map(|entry| entry.get("name").filter(|name| name.is_string()))
                    .or_else(|| {
                        models
                            .iter()
                            .find_map(|entry| entry.get("model").filter(|name| name.is_string()))
                    });
                Self::loaded_model_id(name)
            }
        }
    }

    fn loaded_model_id(value: Option<&Value>) -> Result<Option<String>> {
        let Some(value) = value else {
            return Ok(None);
        };
        let Some(name) = value.as_str() else {
            return malformed("loaded model identity must be a string");
        };
        if name.trim().is_empty() {
            return Ok(None);
        }
        if name.len() > 256 || name.chars().any(char::is_control) {
            return malformed(
                "loaded model identity exceeds bounds or contains control characters",
            );
        }
        Ok(Some(name.to_owned()))
    }

    fn execute_with_body(
        &self,
        request: &ModelRequest,
        stream: bool,
        cancellation: &CancellationToken,
        deadline: Duration,
        on_body: &mut dyn FnMut(&[u8]) -> Result<bool>,
    ) -> Result<()> {
        check_cancelled(cancellation)?;
        validate_request(request)?;
        if self.provider == LocalModelProvider::Ollama
            && request.tool_choice == ToolChoice::Required
        {
            return Err(Error::UnsupportedCapability {
                provider: self.provider.name(),
                capability: "required tool choice",
            });
        }

        let body = encode_request(self.provider, request, stream)?;
        if body.len() > MAX_REQUEST_BYTES {
            return Err(Error::InvalidModelRequest {
                reason: format!("serialized request exceeds {MAX_REQUEST_BYTES} bytes"),
            });
        }

        let deadline = Instant::now() + deadline;
        let mut socket = self.connect(cancellation, deadline)?;
        let path = match self.provider {
            LocalModelProvider::Ollama => "/api/chat",
            LocalModelProvider::LlamaServer => "/v1/chat/completions",
        };
        let head = format!(
            "POST {path} HTTP/1.1\r\nHost: {}\r\nContent-Type: application/json\r\nAccept: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            self.endpoint.authority,
            body.len()
        );
        write_checked(&mut socket, head.as_bytes(), cancellation, deadline)?;
        write_checked(&mut socket, &body, cancellation, deadline)?;
        let watchdogs = ResponseWatchdogs {
            slot_allocation_timeout: stream.then_some(self.slot_allocation_timeout),
            ttft_watchdog_timeout: self.ttft_watchdog_timeout,
            cadence_watchdog_timeout: self.cadence_watchdog_timeout,
            is_streaming: stream,
        };
        read_response(
            socket,
            cancellation,
            deadline,
            watchdogs,
            self.max_response_bytes,
            true,
            on_body,
        )
    }

    fn capacity_remaining(deadline: Instant) -> Result<Duration> {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            Err(Error::ModelTransportTimedOut)
        } else {
            Ok(remaining)
        }
    }

    fn connect(&self, cancellation: &CancellationToken, deadline: Instant) -> Result<TcpStream> {
        connect_endpoint(&self.endpoint, cancellation, deadline)
    }
}

fn query_component(text: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut encoded = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            encoded.push(char::from(byte));
        } else {
            encoded.push('%');
            encoded.push(char::from(HEX[usize::from(byte >> 4)]));
            encoded.push(char::from(HEX[usize::from(byte & 15)]));
        }
    }
    encoded
}

fn parse_context_limit(value: Option<&Value>) -> Result<Option<usize>> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(value) => match value.as_u64() {
            Some(limit @ 1..=1_048_576) => Ok(Some(limit as usize)),
            _ => malformed("serving context must be an integer in 1..=1048576 tokens"),
        },
    }
}

pub(crate) fn get_bounded(
    endpoint: &str,
    path: &str,
    deadline: Duration,
    max_response_bytes: usize,
    cancellation: &CancellationToken,
) -> Result<Vec<u8>> {
    if deadline.is_zero() || deadline > MAX_DEADLINE {
        return Err(Error::InvalidModelTransport {
            reason: "deadline must be between one nanosecond and 24 hours".to_owned(),
        });
    }
    if max_response_bytes == 0 || max_response_bytes > MAX_RESPONSE_BYTES {
        return Err(Error::InvalidModelTransport {
            reason: format!("response limit must be between 1 and {MAX_RESPONSE_BYTES} bytes"),
        });
    }
    if !path.starts_with('/')
        || !path.is_ascii()
        || path.bytes().any(|byte| byte.is_ascii_control())
    {
        return Err(Error::InvalidModelTransport {
            reason: "HTTP request path is invalid".to_owned(),
        });
    }
    let endpoint = parse_endpoint(endpoint)?;
    let expires = Instant::now() + deadline;
    let mut socket = connect_endpoint(&endpoint, cancellation, expires)?;
    let head = format!(
        "GET {path} HTTP/1.1\r\nHost: {}\r\nAccept: application/json\r\nConnection: close\r\n\r\n",
        endpoint.authority
    );
    write_checked(&mut socket, head.as_bytes(), cancellation, expires)?;
    let mut body = Vec::new();
    let watchdogs = ResponseWatchdogs {
        slot_allocation_timeout: None,
        ttft_watchdog_timeout: DEFAULT_TTFT_WATCHDOG_TIMEOUT,
        cadence_watchdog_timeout: None,
        is_streaming: false,
    };
    read_response(
        socket,
        cancellation,
        expires,
        watchdogs,
        max_response_bytes,
        false,
        &mut |chunk| {
            body.extend_from_slice(chunk);
            Ok(false)
        },
    )?;
    Ok(body)
}

fn connect_endpoint(
    endpoint: &Endpoint,
    cancellation: &CancellationToken,
    deadline: Instant,
) -> Result<TcpStream> {
    let mut last_error = None;
    for address in &endpoint.addresses {
        check_cancelled(cancellation)?;
        let timeout = remaining_poll_timeout(deadline)?;
        match TcpStream::connect_timeout(address, timeout) {
            Ok(stream) => {
                stream
                    .set_read_timeout(Some(IO_POLL_INTERVAL))
                    .map_err(|source| Error::ModelTransportIo {
                        operation: "configuring socket reads",
                        source,
                    })?;
                stream
                    .set_write_timeout(Some(IO_POLL_INTERVAL))
                    .map_err(|source| Error::ModelTransportIo {
                        operation: "configuring socket writes",
                        source,
                    })?;
                return Ok(stream);
            }
            Err(source) => last_error = Some(source),
        }
    }
    Err(Error::ModelTransportIo {
        operation: "connecting to local provider",
        source: last_error.unwrap_or_else(|| {
            io::Error::new(io::ErrorKind::AddrNotAvailable, "no loopback address")
        }),
    })
}

impl ModelTransport for DirectModelTransport {
    fn serving_context(
        &self,
        model: &str,
        cancellation: &CancellationToken,
        deadline: Duration,
    ) -> Result<Option<usize>> {
        let mut transport = self.clone();
        transport.deadline = transport.deadline.min(deadline);
        transport.context_limit(model, cancellation)
    }

    fn complete(
        &self,
        request: &ModelRequest,
        cancellation: &CancellationToken,
    ) -> Result<ModelTurn> {
        tracing::debug!(
            provider = ?self.provider,
            endpoint = %self.endpoint.authority,
            streaming = false,
            "dispatching direct model request"
        );
        let mut body = Vec::new();
        self.execute_with_body(request, false, cancellation, self.deadline, &mut |chunk| {
            body.extend_from_slice(chunk);
            Ok(false)
        })?;
        match self.provider {
            LocalModelProvider::Ollama => parse_ollama_unary(&body, request),
            LocalModelProvider::LlamaServer => parse_openai_unary(&body, request),
        }
    }

    fn stream(
        &self,
        request: &ModelRequest,
        cancellation: &CancellationToken,
        on_event: &mut dyn FnMut(ModelStreamEvent) -> Result<()>,
    ) -> Result<ModelTurn> {
        self.stream_with_deadline(request, cancellation, on_event, self.deadline)
    }

    fn stream_with_deadline(
        &self,
        request: &ModelRequest,
        cancellation: &CancellationToken,
        on_event: &mut dyn FnMut(ModelStreamEvent) -> Result<()>,
        deadline: Duration,
    ) -> Result<ModelTurn> {
        // Clamp to the hard maximum so a retrying loop can never ask a single
        // transport call to run without bound.
        let deadline = deadline.min(MAX_DEADLINE);
        tracing::debug!(
            provider = ?self.provider,
            endpoint = %self.endpoint.authority,
            streaming = true,
            "dispatching direct streaming model request"
        );
        let mut decoder = StreamDecoder::new(self.provider, request);
        let decode_deadline = Instant::now() + deadline;
        let mut deliver = |event| {
            check_cancelled(cancellation)?;
            check_deadline(decode_deadline)?;
            let result = on_event(event);
            check_cancelled(cancellation)?;
            check_deadline(decode_deadline)?;
            result
        };
        self.execute_with_body(request, true, cancellation, deadline, &mut |chunk| {
            decoder.push(chunk, cancellation, decode_deadline, &mut deliver)
        })?;
        check_cancelled(cancellation)?;
        check_deadline(decode_deadline)?;
        let turn = decoder.finish(&mut deliver)?;
        check_cancelled(cancellation)?;
        check_deadline(decode_deadline)?;
        Ok(turn)
    }

    fn deadline(&self) -> Duration {
        self.deadline
    }
}

fn parse_endpoint(value: &str) -> Result<Endpoint> {
    if !value.is_ascii()
        || value
            .bytes()
            .any(|byte| byte.is_ascii_control() || byte.is_ascii_whitespace())
        || !value.starts_with("http://")
    {
        return invalid_endpoint("only bounded ASCII HTTP loopback endpoints are supported");
    }

    let remainder = &value["http://".len()..];
    if remainder.contains(['@', '?', '#']) {
        return invalid_endpoint("user information, query, and fragment are forbidden");
    }
    let authority = match remainder.split_once('/') {
        Some((authority, "")) => authority,
        Some(_) => return invalid_endpoint("provider paths are selected by provider kind"),
        None => remainder,
    };
    if authority.is_empty() {
        return invalid_endpoint("host is required");
    }

    let (host, port) = split_authority(authority)?;
    let ip = IpAddr::from_str(host).map_err(|_| Error::InvalidModelTransport {
        reason: "host must be a numeric loopback address".to_owned(),
    })?;
    if !ip.is_loopback() {
        return invalid_endpoint("host must be a numeric loopback address");
    }

    Ok(Endpoint {
        authority: authority.to_owned(),
        addresses: vec![SocketAddr::new(ip, port)],
    })
}

fn split_authority(authority: &str) -> Result<(&str, u16)> {
    if let Some(remainder) = authority.strip_prefix('[') {
        let (host, port) =
            remainder
                .split_once("]:")
                .ok_or_else(|| Error::InvalidModelTransport {
                    reason: "IPv6 endpoint must include a port".to_owned(),
                })?;
        return parse_port(host, port);
    }
    let (host, port) = authority
        .rsplit_once(':')
        .ok_or_else(|| Error::InvalidModelTransport {
            reason: "endpoint must include an explicit port".to_owned(),
        })?;
    if host.contains(':') {
        return invalid_endpoint("IPv6 hosts must use brackets");
    }
    parse_port(host, port)
}

fn parse_port<'a>(host: &'a str, port: &str) -> Result<(&'a str, u16)> {
    if host.is_empty() {
        return invalid_endpoint("host is required");
    }
    let port = port
        .parse::<u16>()
        .ok()
        .filter(|port| *port != 0)
        .ok_or_else(|| Error::InvalidModelTransport {
            reason: "endpoint port must be between 1 and 65535".to_owned(),
        })?;
    Ok((host, port))
}

fn invalid_endpoint<T>(reason: &str) -> Result<T> {
    Err(Error::InvalidModelTransport {
        reason: reason.to_owned(),
    })
}

pub(crate) fn validate_model_selector(model: &str) -> Result<()> {
    if model.trim().is_empty()
        || model.len() > 256
        || !model.is_ascii()
        || model.chars().any(char::is_control)
    {
        return invalid_request(
            "model must be nonblank, control-free ASCII no longer than 256 bytes",
        );
    }
    Ok(())
}

pub(crate) fn validate_request(request: &ModelRequest) -> Result<()> {
    validate_model_selector(&request.model)?;
    if request.messages.is_empty() || request.messages.len() > MAX_MESSAGES {
        return invalid_request("message count must be between 1 and 1024");
    }
    if request.tools.len() > MAX_TOOLS {
        return invalid_request("tool count exceeds 128");
    }
    if request
        .max_output_tokens
        .is_some_and(|bound| bound == 0 || bound > MAX_OUTPUT_TOKENS)
    {
        return invalid_request(&format!(
            "output token limit must be between 1 and {MAX_OUTPUT_TOKENS}"
        ));
    }

    let mut text_bytes = 0_usize;
    for message in &request.messages {
        match message {
            ModelMessage::System(text) | ModelMessage::User(text) => {
                checked_text_total(&mut text_bytes, text.len())?;
            }
            ModelMessage::Assistant { text, tool_intents } => {
                checked_text_total(&mut text_bytes, text.len())?;
                validate_intents(tool_intents)?;
            }
            ModelMessage::ToolResult {
                call_id,
                name,
                content,
            } => {
                validate_identity(call_id, "tool result call identity")?;
                validate_tool_name(name)?;
                checked_text_total(&mut text_bytes, content.len())?;
            }
        }
    }

    let mut names = HashSet::new();
    for tool in &request.tools {
        validate_tool_name(&tool.name)?;
        if !names.insert(tool.name.as_str()) {
            return invalid_request("tool names must be unique");
        }
        if tool.description.len() > 16 * 1024 {
            return invalid_request("tool description exceeds 16384 bytes");
        }
        if !tool.parameters.is_object() {
            return invalid_request("tool parameters must be a JSON object schema");
        }
    }
    if request.tool_choice != ToolChoice::None && request.tools.is_empty() {
        return invalid_request("tool choice requires at least one tool");
    }
    if let Some(schema) = &request.output_schema {
        validate_output_schema(schema)?;
        if request.tool_choice != ToolChoice::None {
            return invalid_request("output schema cannot be combined with callable tools");
        }
    }
    Ok(())
}

fn validate_output_schema(schema: &Value) -> Result<()> {
    let encoded = serde_json::to_vec(schema).map_err(|_| Error::InvalidModelRequest {
        reason: "output schema cannot be serialized".to_owned(),
    })?;
    if encoded.len() > MAX_OUTPUT_SCHEMA_BYTES {
        return invalid_request("output schema exceeds 262144 bytes");
    }

    let mut nodes = 0_usize;
    validate_output_schema_node(schema, 0, &mut nodes)
}

fn validate_output_schema_node(schema: &Value, depth: usize, nodes: &mut usize) -> Result<()> {
    if depth > MAX_OUTPUT_SCHEMA_DEPTH {
        return invalid_request("output schema exceeds 32 levels");
    }
    *nodes = nodes
        .checked_add(1)
        .ok_or_else(|| Error::InvalidModelRequest {
            reason: "output schema node count overflow".to_owned(),
        })?;
    if *nodes > MAX_OUTPUT_SCHEMA_NODES {
        return invalid_request("output schema exceeds 4096 nodes");
    }

    let object = schema
        .as_object()
        .ok_or_else(|| Error::InvalidModelRequest {
            reason: "output schema nodes must be JSON objects".to_owned(),
        })?;
    const ALLOWED_KEYWORDS: &[&str] = &[
        "type",
        "title",
        "description",
        "properties",
        "required",
        "additionalProperties",
        "items",
        "enum",
        "const",
        "anyOf",
        "allOf",
        "minimum",
        "maximum",
        "minLength",
        "maxLength",
        "minItems",
        "maxItems",
    ];
    if let Some(keyword) = object
        .keys()
        .find(|keyword| !ALLOWED_KEYWORDS.contains(&keyword.as_str()))
    {
        return invalid_request(&format!(
            "output schema keyword `{keyword}` is outside the supported provider subset"
        ));
    }

    if let Some(types) = object.get("type") {
        let valid_type = |value: &str| {
            matches!(
                value,
                "null" | "boolean" | "object" | "array" | "number" | "string" | "integer"
            )
        };
        match types {
            Value::String(value) if valid_type(value) => {}
            Value::Array(values)
                if !values.is_empty()
                    && values
                        .iter()
                        .all(|value| value.as_str().is_some_and(valid_type)) => {}
            _ => return invalid_request("output schema `type` is invalid"),
        }
    }
    for keyword in ["title", "description"] {
        if object.get(keyword).is_some_and(|value| !value.is_string()) {
            return invalid_request(&format!("output schema `{keyword}` must be text"));
        }
    }
    for keyword in ["minimum", "maximum"] {
        if object.get(keyword).is_some_and(|value| !value.is_number()) {
            return invalid_request(&format!("output schema `{keyword}` must be a number"));
        }
    }
    for keyword in ["minLength", "maxLength", "minItems", "maxItems"] {
        if object
            .get(keyword)
            .is_some_and(|value| value.as_u64().is_none())
        {
            return invalid_request(&format!(
                "output schema `{keyword}` must be a nonnegative integer"
            ));
        }
    }
    if let Some(values) = object.get("enum")
        && values.as_array().is_none_or(Vec::is_empty)
    {
        return invalid_request("output schema `enum` must be a nonempty array");
    }

    let properties = object.get("properties").map(|value| {
        value.as_object().ok_or_else(|| Error::InvalidModelRequest {
            reason: "output schema `properties` must be an object".to_owned(),
        })
    });
    let properties = properties.transpose()?;
    if let Some(properties) = properties {
        for child in properties.values() {
            validate_output_schema_node(child, depth + 1, nodes)?;
        }
    }
    if let Some(required) = object.get("required") {
        let required = required
            .as_array()
            .filter(|values| {
                values.iter().all(Value::is_string)
                    && values
                        .iter()
                        .filter_map(Value::as_str)
                        .collect::<HashSet<_>>()
                        .len()
                        == values.len()
            })
            .ok_or_else(|| Error::InvalidModelRequest {
                reason: "output schema `required` must contain unique property names".to_owned(),
            })?;
        let Some(properties) = properties else {
            return invalid_request("output schema `required` needs `properties`");
        };
        if required
            .iter()
            .filter_map(Value::as_str)
            .any(|name| !properties.contains_key(name))
        {
            return invalid_request("output schema `required` names an absent property");
        }
    }
    if let Some(additional) = object.get("additionalProperties") {
        match additional {
            Value::Bool(_) => {}
            Value::Object(_) => validate_output_schema_node(additional, depth + 1, nodes)?,
            _ => {
                return invalid_request(
                    "output schema `additionalProperties` must be a boolean or schema",
                );
            }
        }
    }
    if let Some(items) = object.get("items") {
        validate_output_schema_node(items, depth + 1, nodes)?;
    }
    for keyword in ["anyOf", "allOf"] {
        if let Some(branches) = object.get(keyword) {
            let branches = branches
                .as_array()
                .filter(|branches| !branches.is_empty())
                .ok_or_else(|| Error::InvalidModelRequest {
                    reason: format!("output schema `{keyword}` must be a nonempty array"),
                })?;
            for branch in branches {
                validate_output_schema_node(branch, depth + 1, nodes)?;
            }
        }
    }
    Ok(())
}

fn checked_text_total(total: &mut usize, next: usize) -> Result<()> {
    *total = total
        .checked_add(next)
        .ok_or_else(|| Error::InvalidModelRequest {
            reason: "message text size overflow".to_owned(),
        })?;
    if *total > MAX_MESSAGE_BYTES {
        return invalid_request("canonical message text exceeds 8388608 bytes");
    }
    Ok(())
}

fn validate_intents(intents: &[ToolIntent]) -> Result<()> {
    let mut ids = HashSet::new();
    for intent in intents {
        validate_identity(&intent.id, "tool call identity")?;
        validate_tool_name(&intent.name)?;
        if !intent.arguments.is_object() {
            return invalid_request("tool arguments must be a JSON object");
        }
        if !ids.insert(intent.id.as_str()) {
            return Err(Error::DuplicateToolCall);
        }
    }
    Ok(())
}

fn validate_identity(value: &str, label: &str) -> Result<()> {
    if value.trim().is_empty() || value.len() > 256 || value.chars().any(char::is_control) {
        return invalid_request(&format!(
            "{label} must be nonblank and no longer than 256 bytes"
        ));
    }
    Ok(())
}

fn validate_tool_name(value: &str) -> Result<()> {
    if value.is_empty()
        || value.len() > 128
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'))
    {
        return invalid_request("tool name must use 1-128 ASCII letters, digits, `_`, `-`, or `.`");
    }
    Ok(())
}

fn invalid_request<T>(reason: &str) -> Result<T> {
    Err(Error::InvalidModelRequest {
        reason: reason.to_owned(),
    })
}

fn encode_request(
    provider: LocalModelProvider,
    request: &ModelRequest,
    stream: bool,
) -> Result<Vec<u8>> {
    let mut root = Map::new();
    root.insert("model".to_owned(), Value::String(request.model.clone()));
    root.insert(
        "messages".to_owned(),
        Value::Array(
            request
                .messages
                .iter()
                .map(|message| encode_message(provider, message))
                .collect(),
        ),
    );
    root.insert("stream".to_owned(), Value::Bool(stream));
    if stream && provider == LocalModelProvider::LlamaServer {
        root.insert("stream_options".into(), json!({"include_usage": true}));
    }
    if let Some(bound) = request.max_output_tokens {
        match provider {
            LocalModelProvider::LlamaServer => {
                root.insert("max_tokens".to_owned(), json!(bound));
            }
            LocalModelProvider::Ollama => {
                root.insert("options".to_owned(), json!({"num_predict": bound}));
            }
        }
    }
    if let Some(effort) = request.reasoning_effort {
        match provider {
            LocalModelProvider::LlamaServer => {
                root.insert(
                    "reasoning_effort".to_owned(),
                    Value::String(effort.as_str().to_owned()),
                );
            }
            LocalModelProvider::Ollama => {
                root.insert(
                    "think".to_owned(),
                    if effort == crate::ReasoningEffort::None {
                        Value::Bool(false)
                    } else {
                        Value::String(effort.as_str().to_owned())
                    },
                );
            }
        }
    }
    if let Some(schema) = &request.output_schema {
        match provider {
            LocalModelProvider::Ollama => {
                root.insert("format".to_owned(), schema.clone());
            }
            LocalModelProvider::LlamaServer => {
                root.insert(
                    "response_format".to_owned(),
                    json!({
                        "type": "json_schema",
                        "json_schema": {
                            "name": "kvist_output",
                            "strict": true,
                            "schema": schema
                        }
                    }),
                );
                if let Ok(grammar) = crate::gbnf::compile_json_schema(schema) {
                    root.insert("grammar".to_owned(), Value::String(grammar));
                }
            }
        }
    }

    if request.tool_choice != ToolChoice::None {
        root.insert(
            "tools".to_owned(),
            Value::Array(
                request
                    .tools
                    .iter()
                    .map(|tool| {
                        json!({
                            "type": "function",
                            "function": {
                                "name": tool.name,
                                "description": tool.description,
                                "parameters": tool.parameters
                            }
                        })
                    })
                    .collect(),
            ),
        );
    }
    if provider == LocalModelProvider::LlamaServer {
        let choice = match request.tool_choice {
            ToolChoice::None => "none",
            ToolChoice::Auto => "auto",
            ToolChoice::Required => "required",
        };
        root.insert("tool_choice".to_owned(), Value::String(choice.to_owned()));
    }

    serde_json::to_vec(&root).map_err(|_| Error::InvalidModelRequest {
        reason: "canonical request cannot be serialized".to_owned(),
    })
}

fn encode_message(provider: LocalModelProvider, message: &ModelMessage) -> Value {
    match message {
        ModelMessage::System(content) => json!({"role": "system", "content": content}),
        ModelMessage::User(content) => json!({"role": "user", "content": content}),
        ModelMessage::Assistant { text, tool_intents } => {
            let calls = tool_intents
                .iter()
                .map(|intent| {
                    let arguments = match provider {
                        LocalModelProvider::Ollama => intent.arguments.clone(),
                        LocalModelProvider::LlamaServer => {
                            Value::String(intent.arguments.to_string())
                        }
                    };
                    json!({
                        "id": intent.provider_id.as_ref().unwrap_or(&intent.id),
                        "type": "function",
                        "function": {"name": intent.name, "arguments": arguments}
                    })
                })
                .collect::<Vec<_>>();
            if calls.is_empty() {
                json!({"role": "assistant", "content": text})
            } else {
                json!({"role": "assistant", "content": text, "tool_calls": calls})
            }
        }
        ModelMessage::ToolResult {
            call_id,
            name,
            content,
        } => match provider {
            LocalModelProvider::Ollama => json!({
                "role": "tool",
                "content": content,
                "tool_name": name,
                "tool_call_id": call_id
            }),
            LocalModelProvider::LlamaServer => {
                json!({"role": "tool", "content": content, "tool_call_id": call_id, "name": name})
            }
        },
    }
}

fn write_checked(
    stream: &mut TcpStream,
    mut data: &[u8],
    cancellation: &CancellationToken,
    deadline: Instant,
) -> Result<()> {
    while !data.is_empty() {
        check_cancelled(cancellation)?;
        check_deadline(deadline)?;
        match stream.write(data) {
            Ok(0) => {
                return Err(Error::ModelTransportIo {
                    operation: "writing request",
                    source: io::Error::new(io::ErrorKind::WriteZero, "socket closed"),
                });
            }
            Ok(count) => data = &data[count..],
            Err(error) if is_retryable_timeout(&error) => {}
            Err(source) => {
                return Err(Error::ModelTransportIo {
                    operation: "writing request",
                    source,
                });
            }
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Copy)]
struct ResponseWatchdogs {
    slot_allocation_timeout: Option<Duration>,
    ttft_watchdog_timeout: Duration,
    cadence_watchdog_timeout: Option<Duration>,
    is_streaming: bool,
}

struct BodyWatchdog {
    deadline: Instant,
    first_body: bool,
    ttft: Option<(Duration, Instant)>,
    cadence: Option<Duration>,
    cadence_deadline: Option<Instant>,
}

impl BodyWatchdog {
    fn new(
        deadline: Instant,
        first_body: bool,
        ttft: Option<Duration>,
        cadence: Option<Duration>,
    ) -> Self {
        Self {
            deadline,
            first_body,
            ttft: ttft.map(|timeout| (timeout, Instant::now() + timeout)),
            cadence,
            cadence_deadline: None,
        }
    }

    fn read_deadline(&self) -> Instant {
        let stage = if self.first_body {
            self.ttft.map(|(_, deadline)| deadline)
        } else {
            self.cadence_deadline
        };
        stage.map_or(self.deadline, |stage| self.deadline.min(stage))
    }

    fn map_error(&self, error: Error) -> Error {
        if !matches!(error, Error::ModelTransportTimedOut) {
            return error;
        }
        if self.read_deadline() == self.deadline {
            return error;
        }
        if self.first_body {
            if let Some((timeout, _)) = self.ttft {
                return Error::TtftTimedOut { timeout };
            }
        } else if let Some(timeout) = self.cadence {
            return Error::InterTokenCadenceTimedOut { timeout };
        }
        error
    }

    fn check(&self, cancellation: &CancellationToken) -> Result<()> {
        check_cancelled(cancellation)?;
        check_deadline(self.read_deadline()).map_err(|error| self.map_error(error))
    }

    fn observe_body(&mut self, progress: bool) {
        self.first_body = false;
        if progress {
            self.cadence_deadline = self.cadence.map(|timeout| Instant::now() + timeout);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn read_response(
    mut stream: TcpStream,
    cancellation: &CancellationToken,
    deadline: Instant,
    watchdogs: ResponseWatchdogs,
    max_response_bytes: usize,
    classify_generation_errors: bool,
    on_body: &mut dyn FnMut(&[u8]) -> Result<bool>,
) -> Result<()> {
    let mut received = Vec::new();
    let slot_deadline = watchdogs
        .slot_allocation_timeout
        .map(|timeout| Instant::now() + timeout);
    let header_end = loop {
        if let Some(index) = received.windows(4).position(|value| value == b"\r\n\r\n") {
            break index + 4;
        }
        if received.len() >= MAX_HEADER_BYTES {
            return Err(Error::ModelResponseLimitExceeded {
                max_bytes: MAX_HEADER_BYTES,
            });
        }
        let mut buffer = [0_u8; 4096];
        let current_header_deadline = slot_deadline.map_or(deadline, |slot| deadline.min(slot));
        let count = match read_checked(
            &mut stream,
            &mut buffer,
            cancellation,
            current_header_deadline,
            "reading response headers",
        ) {
            Ok(n) => n,
            Err(error) => {
                if matches!(error, Error::ModelTransportTimedOut)
                    && current_header_deadline < deadline
                    && let Some(timeout) = watchdogs.slot_allocation_timeout
                {
                    let _ = stream.shutdown(std::net::Shutdown::Both);
                    return Err(Error::SlotAllocationTimedOut { timeout });
                }
                return Err(error);
            }
        };
        if count == 0 {
            return unexpected_eof("reading response headers");
        }
        received.extend_from_slice(&buffer[..count]);
    };

    let head = std::str::from_utf8(&received[..header_end]).map_err(|_| {
        Error::MalformedModelResponse {
            reason: "HTTP headers are not UTF-8".to_owned(),
        }
    })?;
    let (status, content_length, chunked) = parse_response_head(head)?;
    let initial = received.split_off(header_end);
    if !(200..300).contains(&status) {
        if classify_generation_errors && matches!(status, 400 | 413 | 422) {
            let mut body = Vec::new();
            let mut watchdog = BodyWatchdog::new(
                deadline.min(Instant::now() + Duration::from_secs(1)),
                initial.is_empty(),
                None,
                None,
            );
            let read = read_framed_body(
                stream,
                initial,
                content_length,
                chunked,
                cancellation,
                &mut watchdog,
                max_response_bytes.min(8192),
                &mut |chunk| {
                    body.extend_from_slice(chunk);
                    Ok(false)
                },
            );
            if cancellation.is_cancelled() {
                return Err(Error::ModelTransportCancelled);
            }
            if read.is_ok() && parse_json(&body).is_ok_and(|value| is_context_rejection(&value)) {
                return Err(Error::ModelContextExceeded);
            }
        }
        return Err(Error::ModelProviderStatus { status });
    }

    let ttft_opt = if watchdogs.is_streaming {
        Some(watchdogs.ttft_watchdog_timeout)
    } else {
        None
    };
    let cadence_opt = if watchdogs.is_streaming {
        watchdogs.cadence_watchdog_timeout
    } else {
        None
    };

    let mut body_watchdog = BodyWatchdog::new(deadline, initial.is_empty(), ttft_opt, cadence_opt);
    read_framed_body(
        stream,
        initial,
        content_length,
        chunked,
        cancellation,
        &mut body_watchdog,
        max_response_bytes,
        on_body,
    )
}

#[allow(clippy::too_many_arguments)]
fn read_framed_body(
    mut stream: TcpStream,
    initial: Vec<u8>,
    content_length: Option<usize>,
    chunked: bool,
    cancellation: &CancellationToken,
    body_watchdog: &mut BodyWatchdog,
    max_response_bytes: usize,
    on_body: &mut dyn FnMut(&[u8]) -> Result<bool>,
) -> Result<()> {
    if chunked {
        let mut socket = BufferedSocket {
            stream,
            buffered: initial.into(),
        };
        read_chunked_body(
            &mut socket,
            cancellation,
            body_watchdog,
            max_response_bytes,
            on_body,
        )?;
    } else {
        if content_length.is_some_and(|length| length > max_response_bytes) {
            return Err(Error::ModelResponseLimitExceeded {
                max_bytes: max_response_bytes,
            });
        }
        if content_length.is_some_and(|length| initial.len() > length) {
            return malformed("response contains bytes beyond Content-Length");
        }
        let mut received_body = initial.len();
        if received_body > max_response_bytes {
            return Err(Error::ModelResponseLimitExceeded {
                max_bytes: max_response_bytes,
            });
        }
        if !initial.is_empty() {
            body_watchdog.check(cancellation)?;
            body_watchdog.observe_body(on_body(&initial)?);
            body_watchdog.check(cancellation)?;
        }
        loop {
            if content_length == Some(received_body) {
                break;
            }
            body_watchdog.check(cancellation)?;
            let mut buffer = [0_u8; 8192];
            let count = read_checked(
                &mut stream,
                &mut buffer,
                cancellation,
                body_watchdog.read_deadline(),
                "reading response body",
            )
            .map_err(|error| body_watchdog.map_error(error))?;
            body_watchdog.check(cancellation)?;
            if count == 0 {
                if content_length.is_some() {
                    return unexpected_eof("reading declared response body");
                }
                break;
            }
            if content_length.is_some_and(|length| count > length - received_body) {
                return malformed("response contains bytes beyond Content-Length");
            }
            if received_body.saturating_add(count) > max_response_bytes {
                return Err(Error::ModelResponseLimitExceeded {
                    max_bytes: max_response_bytes,
                });
            }
            body_watchdog.observe_body(on_body(&buffer[..count])?);
            body_watchdog.check(cancellation)?;
            received_body += count;
        }
    }

    Ok(())
}

fn parse_response_head(head: &str) -> Result<(u16, Option<usize>, bool)> {
    let mut lines = head.split("\r\n");
    let status_line = lines.next().ok_or_else(|| Error::MalformedModelResponse {
        reason: "missing HTTP status line".to_owned(),
    })?;
    let mut status_parts = status_line.split_whitespace();
    let version = status_parts.next().unwrap_or_default();
    let status = status_parts
        .next()
        .and_then(|value| value.parse::<u16>().ok())
        .ok_or_else(|| Error::MalformedModelResponse {
            reason: "invalid HTTP status line".to_owned(),
        })?;
    if !matches!(version, "HTTP/1.0" | "HTTP/1.1") {
        return malformed("unsupported HTTP version");
    }

    let mut content_length = None;
    let mut chunked = false;
    for line in lines {
        if line.is_empty() {
            continue;
        }
        let (name, value) = line
            .split_once(':')
            .ok_or_else(|| Error::MalformedModelResponse {
                reason: "malformed HTTP header".to_owned(),
            })?;
        let value = value.trim();
        if name.eq_ignore_ascii_case("content-length") {
            let parsed = value
                .parse::<usize>()
                .map_err(|_| Error::MalformedModelResponse {
                    reason: "invalid Content-Length".to_owned(),
                })?;
            if content_length.replace(parsed).is_some() {
                return malformed("duplicate Content-Length");
            }
        } else if name.eq_ignore_ascii_case("transfer-encoding") {
            if !value.eq_ignore_ascii_case("chunked") {
                return malformed("unsupported Transfer-Encoding");
            }
            chunked = true;
        }
    }
    if chunked && content_length.is_some() {
        return malformed("conflicting HTTP response framing");
    }
    Ok((status, content_length, chunked))
}

fn read_chunked_body(
    socket: &mut BufferedSocket,
    cancellation: &CancellationToken,
    watchdog: &mut BodyWatchdog,
    max_response_bytes: usize,
    on_body: &mut dyn FnMut(&[u8]) -> Result<bool>,
) -> Result<()> {
    let mut body_bytes = 0_usize;
    loop {
        watchdog.check(cancellation)?;
        let line = socket
            .read_crlf_line(cancellation, watchdog.read_deadline(), 1024)
            .map_err(|error| watchdog.map_error(error))?;
        watchdog.check(cancellation)?;
        let size_text = line.split(|byte| *byte == b';').next().unwrap_or_default();
        let size_text =
            std::str::from_utf8(size_text).map_err(|_| Error::MalformedModelResponse {
                reason: "chunk size is not ASCII".to_owned(),
            })?;
        let size = usize::from_str_radix(size_text.trim(), 16).map_err(|_| {
            Error::MalformedModelResponse {
                reason: "invalid HTTP chunk size".to_owned(),
            }
        })?;
        if size == 0 {
            let mut trailer_bytes = 0_usize;
            loop {
                watchdog.check(cancellation)?;
                let trailer = socket
                    .read_crlf_line(cancellation, watchdog.read_deadline(), MAX_HEADER_BYTES)
                    .map_err(|error| watchdog.map_error(error))?;
                watchdog.check(cancellation)?;
                trailer_bytes = trailer_bytes.saturating_add(trailer.len() + 2);
                if trailer_bytes > MAX_HEADER_BYTES {
                    return Err(Error::ModelResponseLimitExceeded {
                        max_bytes: MAX_HEADER_BYTES,
                    });
                }
                if trailer.is_empty() {
                    return Ok(());
                }
            }
        }
        if body_bytes.saturating_add(size) > max_response_bytes {
            return Err(Error::ModelResponseLimitExceeded {
                max_bytes: max_response_bytes,
            });
        }
        let mut remaining = size;
        while remaining > 0 {
            watchdog.check(cancellation)?;
            let chunk = socket
                .read_some(cancellation, watchdog.read_deadline(), remaining.min(8192))
                .map_err(|error| watchdog.map_error(error))?;
            watchdog.check(cancellation)?;
            if chunk.is_empty() {
                return unexpected_eof("reading chunked response body");
            }
            body_bytes += chunk.len();
            remaining -= chunk.len();
            watchdog.observe_body(on_body(&chunk)?);
            watchdog.check(cancellation)?;
        }
        let ending = socket
            .read_exact(cancellation, watchdog.read_deadline(), 2)
            .map_err(|error| watchdog.map_error(error))?;
        watchdog.check(cancellation)?;
        if ending != b"\r\n" {
            return malformed("HTTP chunk is missing CRLF");
        }
    }
}

impl BufferedSocket {
    fn read_some(
        &mut self,
        cancellation: &CancellationToken,
        deadline: Instant,
        length: usize,
    ) -> Result<Vec<u8>> {
        check_cancelled(cancellation)?;
        check_deadline(deadline)?;
        if !self.buffered.is_empty() {
            let count = length.min(self.buffered.len());
            return Ok(self.buffered.drain(..count).collect());
        }
        let mut output = vec![0_u8; length];
        let count = read_checked(
            &mut self.stream,
            &mut output,
            cancellation,
            deadline,
            "reading chunked response body",
        )?;
        output.truncate(count);
        Ok(output)
    }

    fn read_byte(&mut self, cancellation: &CancellationToken, deadline: Instant) -> Result<u8> {
        if let Some(byte) = self.buffered.pop_front() {
            return Ok(byte);
        }
        let mut byte = [0_u8; 1];
        let count = read_checked(
            &mut self.stream,
            &mut byte,
            cancellation,
            deadline,
            "reading chunked response",
        )?;
        if count == 0 {
            return unexpected_eof("reading chunked response");
        }
        Ok(byte[0])
    }

    fn read_exact(
        &mut self,
        cancellation: &CancellationToken,
        deadline: Instant,
        length: usize,
    ) -> Result<Vec<u8>> {
        let mut output = Vec::with_capacity(length);
        while output.len() < length {
            let Some(byte) = self.buffered.pop_front() else {
                break;
            };
            output.push(byte);
        }
        while output.len() < length {
            let remaining = length - output.len();
            let mut buffer = [0_u8; 8192];
            let count = read_checked(
                &mut self.stream,
                &mut buffer[..remaining.min(8192)],
                cancellation,
                deadline,
                "reading chunked response body",
            )?;
            if count == 0 {
                return unexpected_eof("reading chunked response body");
            }
            output.extend_from_slice(&buffer[..count]);
        }
        Ok(output)
    }

    fn read_crlf_line(
        &mut self,
        cancellation: &CancellationToken,
        deadline: Instant,
        max_bytes: usize,
    ) -> Result<Vec<u8>> {
        let mut line = Vec::new();
        loop {
            if line.len() >= max_bytes {
                return Err(Error::ModelResponseLimitExceeded { max_bytes });
            }
            let byte = self.read_byte(cancellation, deadline)?;
            if byte == b'\r' {
                if self.read_byte(cancellation, deadline)? != b'\n' {
                    return malformed("chunked line is missing LF");
                }
                return Ok(line);
            }
            line.push(byte);
        }
    }
}

fn unexpected_eof<T>(operation: &'static str) -> Result<T> {
    Err(Error::ModelTransportIo {
        operation,
        source: io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "provider closed before HTTP response completed",
        ),
    })
}

fn read_checked(
    stream: &mut TcpStream,
    buffer: &mut [u8],
    cancellation: &CancellationToken,
    deadline: Instant,
    operation: &'static str,
) -> Result<usize> {
    loop {
        check_cancelled(cancellation)?;
        check_deadline(deadline)?;
        match stream.read(buffer) {
            Ok(count) => return Ok(count),
            Err(error) if is_retryable_timeout(&error) => {}
            Err(source) => return Err(Error::ModelTransportIo { operation, source }),
        }
    }
}

fn is_retryable_timeout(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut | io::ErrorKind::Interrupted
    )
}

fn check_cancelled(cancellation: &CancellationToken) -> Result<()> {
    if cancellation.is_cancelled() {
        Err(Error::ModelTransportCancelled)
    } else {
        Ok(())
    }
}

fn check_deadline(deadline: Instant) -> Result<()> {
    if Instant::now() >= deadline {
        Err(Error::ModelTransportTimedOut)
    } else {
        Ok(())
    }
}

fn remaining_poll_timeout(deadline: Instant) -> Result<Duration> {
    let remaining = deadline
        .checked_duration_since(Instant::now())
        .ok_or(Error::ModelTransportTimedOut)?;
    Ok(remaining.min(IO_POLL_INTERVAL))
}

fn parse_openai_unary(body: &[u8], request: &ModelRequest) -> Result<ModelTurn> {
    let root = parse_json(body)?;
    if is_context_rejection(&root) {
        return Err(Error::ModelContextExceeded);
    }
    let choice = root
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|choices| choices.first())
        .ok_or_else(|| Error::MalformedModelResponse {
            reason: "OpenAI-compatible response has no choice".to_owned(),
        })?;
    let message = choice
        .get("message")
        .and_then(Value::as_object)
        .ok_or_else(|| Error::MalformedModelResponse {
            reason: "OpenAI-compatible choice has no message".to_owned(),
        })?;
    let text = optional_string(message.get("content"), "message content")?;
    let reasoning = parse_reasoning(message, &["reasoning_content", "reasoning", "thinking"])?;
    let tool_intents = parse_openai_tool_calls(message.get("tool_calls"))?;
    let finish_reason = parse_finish_reason(choice.get("finish_reason"))?;

    Ok(ModelTurn {
        text,
        reasoning,
        tool_intents,
        finish_reason,
        provider: LocalModelProvider::LlamaServer,
        model: optional_bounded_string(root.get("model"), "model identity", 256)?
            .unwrap_or_else(|| request.model.clone()),
        response_id: optional_bounded_string(root.get("id"), "response identity", 256)?,
        provider_request_id: None,
        usage: parse_openai_usage(root.get("usage"))?,
        timings: llama_timings(&root),
    })
}

fn parse_ollama_unary(body: &[u8], request: &ModelRequest) -> Result<ModelTurn> {
    let root = parse_json(body)?;
    if is_context_rejection(&root) {
        return Err(Error::ModelContextExceeded);
    }
    if root.get("done").and_then(Value::as_bool) != Some(true) {
        return malformed("Ollama unary response is not terminal");
    }
    let message = root
        .get("message")
        .and_then(Value::as_object)
        .ok_or_else(|| Error::MalformedModelResponse {
            reason: "Ollama response has no message".to_owned(),
        })?;
    let text = optional_string(message.get("content"), "message content")?;
    let reasoning = parse_reasoning(message, &["thinking", "reasoning"])?;
    let tool_intents = parse_ollama_tool_calls(message.get("tool_calls"), 0)?;
    let finish_reason =
        parse_ollama_finish_reason(root.get("done_reason"), !tool_intents.is_empty())?;

    Ok(ModelTurn {
        text,
        reasoning,
        tool_intents,
        finish_reason,
        provider: LocalModelProvider::Ollama,
        model: optional_bounded_string(root.get("model"), "model identity", 256)?
            .unwrap_or_else(|| request.model.clone()),
        response_id: None,
        provider_request_id: None,
        usage: parse_ollama_usage(&root)?,
        timings: ollama_timings(&root),
    })
}

impl StreamDecoder {
    fn new(provider: LocalModelProvider, request: &ModelRequest) -> Self {
        let state = match provider {
            LocalModelProvider::LlamaServer => StreamState::OpenAi(OpenAiStreamState {
                requested_model: request.model.clone(),
                text: String::new(),
                reasoning: String::new(),
                calls: BTreeMap::new(),
                terminal: false,
                finish_reason: None,
                model: None,
                request_id: None,
                event_id: None,
                current_event: None,
                pending_data: String::new(),
                usage: None,
                timings: None,
            }),
            LocalModelProvider::Ollama => StreamState::Ollama(OllamaStreamState {
                requested_model: request.model.clone(),
                text: String::new(),
                reasoning: String::new(),
                tool_intents: Vec::new(),
                terminal: false,
                finish_reason: None,
                model: None,
                usage: None,
                timings: None,
                provider_ids: HashSet::new(),
            }),
        };
        Self {
            pending: Vec::new(),
            state,
        }
    }

    fn push(
        &mut self,
        bytes: &[u8],
        cancellation: &CancellationToken,
        deadline: Instant,
        on_event: &mut dyn FnMut(ModelStreamEvent) -> Result<()>,
    ) -> Result<bool> {
        self.pending.extend_from_slice(bytes);
        let mut consumed = 0_usize;
        let mut progress = false;
        loop {
            check_cancelled(cancellation)?;
            check_deadline(deadline)?;
            let Some(relative_newline) = self.pending[consumed..]
                .iter()
                .position(|byte| *byte == b'\n')
            else {
                if self.pending.len() - consumed > MAX_RECORD_BYTES {
                    return Err(Error::ModelResponseLimitExceeded {
                        max_bytes: MAX_RECORD_BYTES,
                    });
                }
                break;
            };
            if relative_newline > MAX_RECORD_BYTES {
                return Err(Error::ModelResponseLimitExceeded {
                    max_bytes: MAX_RECORD_BYTES,
                });
            }
            let newline = consumed + relative_newline;
            let mut line = self.pending[consumed..newline].to_vec();
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            progress |= self.process_line(&line, on_event)?;
            consumed = newline + 1;
        }
        if consumed > 0 {
            self.pending.copy_within(consumed.., 0);
            self.pending.truncate(self.pending.len() - consumed);
        }
        Ok(progress)
    }

    fn finish(
        mut self,
        on_event: &mut dyn FnMut(ModelStreamEvent) -> Result<()>,
    ) -> Result<ModelTurn> {
        if !self.pending.is_empty() {
            if self.pending.len() > MAX_RECORD_BYTES {
                return Err(Error::ModelResponseLimitExceeded {
                    max_bytes: MAX_RECORD_BYTES,
                });
            }
            let line = std::mem::take(&mut self.pending);
            self.process_line(&line, on_event)?;
        }
        match self.state {
            StreamState::OpenAi(state) => state.finish(on_event),
            StreamState::Ollama(state) => state.finish(on_event),
        }
    }

    fn process_line(
        &mut self,
        line: &[u8],
        on_event: &mut dyn FnMut(ModelStreamEvent) -> Result<()>,
    ) -> Result<bool> {
        let line = std::str::from_utf8(line).map_err(|_| Error::MalformedModelResponse {
            reason: "stream record is not UTF-8".to_owned(),
        })?;
        match &mut self.state {
            StreamState::OpenAi(state) => state.process_line(line, on_event),
            StreamState::Ollama(state) => state.process_line(line, on_event),
        }
    }
}

impl OpenAiStreamState {
    fn process_line(
        &mut self,
        line: &str,
        on_event: &mut dyn FnMut(ModelStreamEvent) -> Result<()>,
    ) -> Result<bool> {
        let line = line.strip_prefix('\u{feff}').unwrap_or(line);
        if line.is_empty() {
            let progress = if !self.pending_data.is_empty() {
                let data = std::mem::take(&mut self.pending_data);
                self.process_data_payload(&data, on_event)?
            } else {
                false
            };
            self.current_event = None;
            return Ok(progress);
        }
        if line.starts_with(':') {
            return Ok(false);
        }
        let (field, raw_value) = match line.split_once(':') {
            Some((field, value)) => (field, value.strip_prefix(' ').unwrap_or(value)),
            None => (line, ""),
        };
        match field {
            "data" => {
                if self.pending_data.is_empty() {
                    if raw_value == "[DONE]" {
                        self.terminal = true;
                        return Ok(false);
                    }
                    if self.terminal {
                        return malformed("SSE data followed terminal marker");
                    }
                    if raw_value.trim().is_empty() {
                        return Ok(false);
                    }
                    if serde_json::from_slice::<Value>(raw_value.as_bytes()).is_ok() {
                        return self.process_data_payload(raw_value, on_event);
                    }
                } else {
                    self.pending_data.push('\n');
                }
                if self.pending_data.len().saturating_add(raw_value.len()) > MAX_RECORD_BYTES {
                    return Err(Error::ModelResponseLimitExceeded {
                        max_bytes: MAX_RECORD_BYTES,
                    });
                }
                self.pending_data.push_str(raw_value);
                Ok(false)
            }
            "event" => {
                let event_name = raw_value.trim();
                if event_name.is_empty()
                    || event_name.len() > 128
                    || event_name.chars().any(char::is_control)
                {
                    let value = sanitize_sse_diagnostic(raw_value, 256);
                    tracing::warn!(
                        value = %value,
                        "ignoring malformed SSE event name in streaming model response"
                    );
                    eprintln!(
                        "Warning: ignoring malformed SSE `event` value `{value}` in streaming model response."
                    );
                    return Ok(false);
                }
                if !matches!(
                    event_name,
                    "message"
                        | "chat.completion.chunk"
                        | "completion"
                        | "ping"
                        | "done"
                        | "error"
                        | "content_block_delta"
                ) {
                    let value = sanitize_sse_diagnostic(event_name, 128);
                    tracing::warn!(
                        event = %value,
                        "observing non-standard SSE event type in streaming model response"
                    );
                }
                self.current_event = Some(event_name.to_owned());
                Ok(false)
            }
            "id" => {
                if !raw_value.contains('\0')
                    && !raw_value.trim().is_empty()
                    && raw_value.len() <= 256
                    && !raw_value.chars().any(char::is_control)
                {
                    self.event_id = Some(raw_value.to_owned());
                }
                Ok(false)
            }
            "retry" => {
                if raw_value.is_empty() || !raw_value.bytes().all(|byte| byte.is_ascii_digit()) {
                    let value = sanitize_sse_diagnostic(raw_value, 256);
                    tracing::warn!(
                        value = %value,
                        "ignoring non-numeric SSE retry field in streaming model response"
                    );
                    eprintln!(
                        "Warning: ignoring non-numeric SSE `retry` value `{value}` in streaming model response."
                    );
                }
                Ok(false)
            }
            _ => {
                let field = sanitize_sse_diagnostic(field, 64);
                let value = sanitize_sse_diagnostic(raw_value, 256);
                tracing::warn!(
                    field = %field,
                    value = %value,
                    "ignoring unsupported SSE field in streaming model response"
                );
                eprintln!(
                    "Warning: ignoring unsupported SSE field `{field}` with value `{value}` in streaming model response."
                );
                Ok(false)
            }
        }
    }

    fn process_data_payload(
        &mut self,
        data: &str,
        on_event: &mut dyn FnMut(ModelStreamEvent) -> Result<()>,
    ) -> Result<bool> {
        let data = data.trim();
        if data.is_empty() {
            return Ok(false);
        }
        if data == "[DONE]" {
            self.terminal = true;
            return Ok(false);
        }
        if self.terminal {
            return malformed("SSE data followed terminal marker");
        }
        if self.current_event.as_deref() == Some("ping") && (data == "{}" || data == "null") {
            return Ok(false);
        }

        let chunk = parse_json(data.as_bytes())?;
        if is_context_rejection(&chunk) {
            return Err(Error::ModelContextExceeded);
        }
        if let Some(error) = chunk
            .get("error")
            .or_else(|| (self.current_event.as_deref() == Some("error")).then_some(&chunk))
        {
            let message = stream_error_message(error)?;
            let message = message.strip_prefix("got exception: ").unwrap_or(message);
            return Err(
                if message.starts_with("Unexpected empty grammar stack after accepting piece: ") {
                    Error::ModelProviderGrammarError
                } else {
                    Error::ModelProviderStreamError
                },
            );
        }
        self.model = optional_bounded_string(chunk.get("model"), "model identity", 256)?
            .or(self.model.take());
        self.request_id = optional_bounded_string(chunk.get("id"), "request identity", 256)?
            .or(self.request_id.take());
        if let Some(usage) = parse_openai_usage(chunk.get("usage"))? {
            self.usage = Some(usage);
        }
        if let Some(timing) = llama_timings(&chunk) {
            let prior = self.timings.unwrap_or_default();
            self.timings = Some(ModelTimings {
                prompt_seconds: timing.prompt_seconds.or(prior.prompt_seconds),
                generation_seconds: timing.generation_seconds.or(prior.generation_seconds),
                cached_input_tokens: timing.cached_input_tokens.or(prior.cached_input_tokens),
                prompt_eval_tokens: timing.prompt_eval_tokens.or(prior.prompt_eval_tokens),
                generation_tokens: timing.generation_tokens.or(prior.generation_tokens),
            });
        }
        let choices = match chunk.get("choices") {
            Some(Value::Array(choices)) => choices.as_slice(),
            None | Some(Value::Null)
                if chunk.get("usage").is_some()
                    || chunk.get("timings").is_some()
                    || self.current_event.as_deref() == Some("ping") =>
            {
                &[]
            }
            _ => {
                return Err(Error::MalformedModelResponse {
                    reason: "streaming response has no choices array".to_owned(),
                });
            }
        };
        let mut progress = false;
        for choice in choices {
            if let Some(reason) = choice.get("finish_reason").filter(|value| !value.is_null()) {
                self.finish_reason = Some(parse_finish_reason(Some(reason))?);
            }
            let Some(delta) = choice.get("delta").and_then(Value::as_object) else {
                continue;
            };
            if let Some(fragment) = delta.get("content").and_then(Value::as_str) {
                self.text.push_str(fragment);
                progress |= !fragment.is_empty();
                on_event(ModelStreamEvent::TextDelta(fragment.to_owned()))?;
            }
            if let Some(fragment) =
                first_string(delta, &["reasoning_content", "reasoning", "thinking"])?
                && !fragment.is_empty()
            {
                self.reasoning.push_str(fragment);
                progress = true;
                on_event(ModelStreamEvent::ReasoningDelta(fragment.to_owned()))?;
            }
            progress |= merge_openai_tool_deltas(delta.get("tool_calls"), &mut self.calls)?;
        }
        Ok(progress)
    }

    fn finish(
        mut self,
        on_event: &mut dyn FnMut(ModelStreamEvent) -> Result<()>,
    ) -> Result<ModelTurn> {
        if !self.pending_data.is_empty() {
            let data = std::mem::take(&mut self.pending_data);
            self.process_data_payload(&data, on_event)?;
        }
        if !self.terminal {
            return malformed("stream ended without terminal record");
        }
        let tool_intents = finish_openai_tool_calls(self.calls)?;
        for intent in &tool_intents {
            on_event(ModelStreamEvent::ToolIntent(intent.clone()))?;
        }
        let response_id = self.request_id.or(self.event_id.clone());
        let provider_request_id = self
            .event_id
            .filter(|event_id| response_id.as_ref() != Some(event_id));
        Ok(ModelTurn {
            text: self.text,
            reasoning: (!self.reasoning.is_empty()).then_some(self.reasoning),
            finish_reason: self
                .finish_reason
                .unwrap_or_else(|| FinishReason::Other("unknown".to_owned())),
            tool_intents,
            provider: LocalModelProvider::LlamaServer,
            model: self.model.unwrap_or(self.requested_model),
            response_id,
            provider_request_id,
            usage: self.usage,
            timings: self.timings,
        })
    }
}

impl OllamaStreamState {
    fn process_line(
        &mut self,
        line: &str,
        on_event: &mut dyn FnMut(ModelStreamEvent) -> Result<()>,
    ) -> Result<bool> {
        let line = line.trim();
        if line.is_empty() {
            return Ok(false);
        }
        if self.terminal {
            return malformed("NDJSON record followed terminal record");
        }
        let chunk = parse_json(line.as_bytes())?;
        if is_context_rejection(&chunk) {
            return Err(Error::ModelContextExceeded);
        }
        if let Some(error) = chunk.get("error") {
            stream_error_message(error)?;
            return Err(Error::ModelProviderStreamError);
        }
        self.model = optional_bounded_string(chunk.get("model"), "model identity", 256)?
            .or(self.model.take());
        let mut progress = false;
        if let Some(message) = chunk.get("message").and_then(Value::as_object) {
            if let Some(fragment) = first_string(message, &["thinking", "reasoning"])?
                && !fragment.is_empty()
            {
                self.reasoning.push_str(fragment);
                progress = true;
                on_event(ModelStreamEvent::ReasoningDelta(fragment.to_owned()))?;
            }
            if let Some(fragment) = message.get("content").and_then(Value::as_str) {
                self.text.push_str(fragment);
                if !fragment.is_empty() {
                    progress = true;
                    on_event(ModelStreamEvent::TextDelta(fragment.to_owned()))?;
                }
            }
            let mut calls =
                parse_ollama_tool_calls(message.get("tool_calls"), self.tool_intents.len())?;
            for call in &calls {
                if let Some(provider_id) = &call.provider_id
                    && !self.provider_ids.insert(provider_id.clone())
                {
                    return Err(Error::DuplicateToolCall);
                }
            }
            progress |= !calls.is_empty();
            self.tool_intents.append(&mut calls);
        }
        if chunk.get("done").and_then(Value::as_bool) == Some(true) {
            self.terminal = true;
            self.finish_reason = Some(parse_ollama_finish_reason(
                chunk.get("done_reason"),
                !self.tool_intents.is_empty(),
            )?);
            self.usage = parse_ollama_usage(&chunk)?;
            self.timings = ollama_timings(&chunk);
        }
        Ok(progress)
    }

    fn finish(self, on_event: &mut dyn FnMut(ModelStreamEvent) -> Result<()>) -> Result<ModelTurn> {
        if !self.terminal {
            return malformed("stream ended without terminal record");
        }
        for intent in &self.tool_intents {
            on_event(ModelStreamEvent::ToolIntent(intent.clone()))?;
        }
        Ok(ModelTurn {
            text: self.text,
            reasoning: (!self.reasoning.is_empty()).then_some(self.reasoning),
            finish_reason: self
                .finish_reason
                .unwrap_or_else(|| infer_ollama_finish_reason(!self.tool_intents.is_empty())),
            tool_intents: self.tool_intents,
            provider: LocalModelProvider::Ollama,
            model: self.model.unwrap_or(self.requested_model),
            response_id: None,
            provider_request_id: None,
            usage: self.usage,
            timings: self.timings,
        })
    }
}

fn parse_json(body: &[u8]) -> Result<Value> {
    serde_json::from_slice(body).map_err(|_| Error::MalformedModelResponse {
        reason: "provider returned invalid JSON".to_owned(),
    })
}

fn stream_error_message(error: &Value) -> Result<&str> {
    error
        .as_str()
        .or_else(|| error.get("message").and_then(Value::as_str))
        .filter(|message| !message.trim().is_empty())
        .ok_or_else(|| Error::MalformedModelResponse {
            reason: "streaming response contained an invalid provider error record".into(),
        })
}

fn is_context_rejection(body: &Value) -> bool {
    let Some(error) = body.get("error") else {
        return false;
    };
    if ["code", "type"].iter().any(|field| {
        matches!(
            error.get(field).and_then(Value::as_str),
            Some("context_length_exceeded" | "exceed_context_size" | "exceed_context_size_error")
        )
    }) {
        return true;
    }
    error
        .as_str()
        .or_else(|| error.get("message").and_then(Value::as_str))
        .is_some_and(|message| {
            let message = message.to_ascii_lowercase();
            [
                "the request exceeds the available context size",
                "input length exceeds maximum context length",
                "prompt is too long for the context window",
                "the conversation does not fit in the context",
            ]
            .iter()
            .any(|prefix| message.starts_with(prefix))
                || message
                    .strip_prefix("request (")
                    .and_then(|tail| {
                        tail.split_once(" tokens) exceeds the available context size (")
                    })
                    .is_some_and(|(count, _)| {
                        !count.is_empty() && count.bytes().all(|byte| byte.is_ascii_digit())
                    })
        })
}

fn seconds(value: Option<&Value>, units: f64) -> Option<f64> {
    let seconds = value?.as_f64()? / units;
    (seconds.is_finite() && seconds > 0.0).then_some(seconds)
}

fn llama_timings(root: &Value) -> Option<ModelTimings> {
    let timings = ModelTimings {
        prompt_seconds: seconds(root.pointer("/timings/prompt_ms"), 1000.0),
        generation_seconds: seconds(root.pointer("/timings/predicted_ms"), 1000.0),
        cached_input_tokens: root
            .pointer("/usage/prompt_tokens_details/cached_tokens")
            .and_then(Value::as_u64)
            .or_else(|| root.pointer("/timings/cache_n").and_then(Value::as_u64)),
        prompt_eval_tokens: root.pointer("/timings/prompt_n").and_then(Value::as_u64),
        generation_tokens: root.pointer("/timings/predicted_n").and_then(Value::as_u64),
    };
    (timings != ModelTimings::default()).then_some(timings)
}

fn ollama_timings(root: &Value) -> Option<ModelTimings> {
    let timings = ModelTimings {
        prompt_seconds: seconds(root.get("prompt_eval_duration"), 1e9),
        generation_seconds: seconds(root.get("eval_duration"), 1e9),
        ..ModelTimings::default()
    };
    (timings != ModelTimings::default()).then_some(timings)
}
#[cfg(test)]
mod context_error_tests {
    use super::*;

    #[test]
    fn only_known_context_error_envelopes_are_classified() {
        for body in [
            json!({"error":{"type":"exceed_context_size","n_prompt_tokens":9000,"n_ctx":8192}}),
            json!({"error":{"code":"context_length_exceeded","message":"private prompt"}}),
            json!({"error":"input length exceeds maximum context length"}),
        ] {
            assert!(is_context_rejection(&body));
        }
        for body in [
            json!({"error":{"message":"unknown model"}}),
            json!({"error":{"message":"invalid request","code":400}}),
            json!({"message":"context_length_exceeded"}),
        ] {
            assert!(!is_context_rejection(&body));
        }
    }
}

fn sanitize_sse_diagnostic(input: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for (count, ch) in input.chars().enumerate() {
        if count >= max_chars {
            out.push_str("...");
            break;
        }
        if ch.is_control() {
            out.extend(ch.escape_default());
        } else {
            out.push(ch);
        }
    }
    out
}

fn optional_string(value: Option<&Value>, label: &str) -> Result<String> {
    match value {
        None | Some(Value::Null) => Ok(String::new()),
        Some(Value::String(value)) => Ok(value.clone()),
        Some(_) => malformed(&format!("{label} must be text or null")),
    }
}

fn parse_reasoning(object: &Map<String, Value>, keys: &[&str]) -> Result<Option<String>> {
    first_string(object, keys).map(|value| value.filter(|text| !text.is_empty()).cloned())
}

fn first_string<'a>(object: &'a Map<String, Value>, keys: &[&str]) -> Result<Option<&'a String>> {
    for key in keys {
        match object.get(*key) {
            None | Some(Value::Null) => {}
            Some(Value::String(value)) => return Ok(Some(value)),
            Some(_) => return malformed(&format!("message {key} must be text or null")),
        }
    }
    Ok(None)
}

fn optional_bounded_string(
    value: Option<&Value>,
    label: &str,
    max_bytes: usize,
) -> Result<Option<String>> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value))
            if !value.trim().is_empty()
                && value.len() <= max_bytes
                && !value.chars().any(char::is_control) =>
        {
            Ok(Some(value.clone()))
        }
        Some(Value::String(_)) => malformed(&format!("{label} is invalid")),
        Some(_) => malformed(&format!("{label} must be text")),
    }
}

fn parse_openai_tool_calls(value: Option<&Value>) -> Result<Vec<ToolIntent>> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    if value.is_null() {
        return Ok(Vec::new());
    }
    let calls = value
        .as_array()
        .ok_or_else(|| Error::MalformedModelResponse {
            reason: "tool calls must be an array".to_owned(),
        })?;
    let mut output = Vec::with_capacity(calls.len());
    let mut ids = HashSet::new();
    for call in calls {
        let id = required_bounded_string(call.get("id"), "tool call identity", 256)?;
        if !ids.insert(id.clone()) {
            return Err(Error::DuplicateToolCall);
        }
        let function = call
            .get("function")
            .and_then(Value::as_object)
            .ok_or_else(|| Error::MalformedModelResponse {
                reason: "tool call has no function".to_owned(),
            })?;
        let name = required_bounded_string(function.get("name"), "tool name", 128)?;
        validate_provider_tool_name(&name)?;
        warn_extra_json_fields(
            call.as_object(),
            &["id", "type", "index", "function"],
            "openai.tool_call",
        );
        warn_extra_json_fields(
            Some(function),
            &["name", "arguments"],
            "openai.tool_call.function",
        );
        let arguments = parse_openai_arguments_for_tool(&name, function.get("arguments"))?;
        output.push(ToolIntent {
            id: id.clone(),
            provider_id: Some(id),
            name,
            arguments,
        });
    }
    Ok(output)
}

fn merge_openai_tool_deltas(
    value: Option<&Value>,
    calls: &mut BTreeMap<usize, PartialToolCall>,
) -> Result<bool> {
    let Some(value) = value else {
        return Ok(false);
    };
    let deltas = value
        .as_array()
        .ok_or_else(|| Error::MalformedModelResponse {
            reason: "stream tool calls must be an array".to_owned(),
        })?;
    let mut progress = false;
    for delta in deltas {
        let index = delta
            .get("index")
            .and_then(Value::as_u64)
            .and_then(|value| usize::try_from(value).ok())
            .ok_or_else(|| Error::MalformedModelResponse {
                reason: "stream tool call has no valid index".to_owned(),
            })?;
        if index >= MAX_TOOLS {
            return malformed("stream tool call index exceeds limit");
        }
        let entry = calls.entry(index).or_default();
        if let Some(id) = optional_bounded_string(delta.get("id"), "tool call identity", 256)? {
            if entry
                .provider_id
                .as_ref()
                .is_some_and(|existing| existing != &id)
            {
                return malformed("stream tool call identity changed");
            }
            entry.provider_id = Some(id);
        }
        if let Some(function) = delta.get("function") {
            let function = function
                .as_object()
                .ok_or_else(|| Error::MalformedModelResponse {
                    reason: "stream tool call function must be an object".to_owned(),
                })?;
            warn_extra_json_fields(
                delta.as_object(),
                &["index", "id", "type", "function"],
                "openai.stream.tool_call_delta",
            );
            warn_extra_json_fields(
                Some(function),
                &["name", "arguments"],
                "openai.stream.tool_call_delta.function",
            );
            if let Some(name) = function.get("name") {
                let name = name.as_str().ok_or_else(|| Error::MalformedModelResponse {
                    reason: "stream tool name must be text".to_owned(),
                })?;
                entry.name.push_str(name);
                progress |= !name.is_empty();
                if entry.name.len() > 128 {
                    return malformed("stream tool name exceeds limit");
                }
            }
            if let Some(arguments) = function.get("arguments") {
                let arguments =
                    arguments
                        .as_str()
                        .ok_or_else(|| Error::MalformedModelResponse {
                            reason: "stream tool arguments must be JSON text".to_owned(),
                        })?;
                entry.arguments.push_str(arguments);
                progress |= !arguments.is_empty();
                if entry.arguments.len() > MAX_RECORD_BYTES {
                    return Err(Error::ModelResponseLimitExceeded {
                        max_bytes: MAX_RECORD_BYTES,
                    });
                }
            }
        }
    }
    Ok(progress)
}

fn finish_openai_tool_calls(calls: BTreeMap<usize, PartialToolCall>) -> Result<Vec<ToolIntent>> {
    let mut output = Vec::with_capacity(calls.len());
    let mut ids = HashSet::new();
    for (_, call) in calls {
        let id = call
            .provider_id
            .ok_or_else(|| Error::MalformedModelResponse {
                reason: "stream tool call has no identity".to_owned(),
            })?;
        if !ids.insert(id.clone()) {
            return Err(Error::DuplicateToolCall);
        }
        validate_provider_tool_name(&call.name)?;
        let arguments =
            parse_openai_arguments_for_tool(&call.name, Some(&Value::String(call.arguments)))?;
        output.push(ToolIntent {
            id: id.clone(),
            provider_id: Some(id),
            name: call.name,
            arguments,
        });
    }
    Ok(output)
}

fn warn_extra_json_fields(object: Option<&Map<String, Value>>, known_keys: &[&str], context: &str) {
    let Some(object) = object else {
        return;
    };
    for (key, value) in object {
        if !known_keys.contains(&key.as_str()) {
            let preview = sanitize_sse_diagnostic(&value.to_string(), 160);
            tracing::warn!(
                context,
                field = %key,
                value_preview = %preview,
                "model provider response contains an unrecognized field; ignoring and continuing"
            );
        }
    }
}

fn parse_openai_arguments_for_tool(name: &str, value: Option<&Value>) -> Result<Value> {
    let arguments = match value {
        Some(Value::String(raw)) => parse_lenient_tool_arguments(name, raw)?,
        Some(value @ Value::Object(_)) => value.clone(),
        None | Some(Value::Null) => {
            tracing::warn!(
                tool = name,
                "model provider omitted tool arguments; defaulting to empty JSON object `{{}}`"
            );
            Value::Object(Map::new())
        }
        _ => {
            return malformed("tool arguments must be JSON text or an object");
        }
    };
    if !arguments.is_object() {
        return malformed("tool arguments must be a JSON object");
    }
    Ok(arguments)
}

fn parse_lenient_tool_arguments(name: &str, raw: &str) -> Result<Value> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        tracing::warn!(
            tool = name,
            "model provider emitted empty tool arguments string; defaulting to empty JSON object `{{}}`"
        );
        return Ok(Value::Object(Map::new()));
    }
    match serde_json::from_str::<Value>(trimmed) {
        Ok(parsed) => {
            if !parsed.is_object() {
                return malformed("tool arguments must be a JSON object");
            }
            Ok(parsed)
        }
        Err(err) => {
            if let Some(repaired) = repair_tool_arguments_json(trimmed) {
                tracing::warn!(
                    tool = name,
                    original_error = %err,
                    raw_preview = %sanitize_sse_diagnostic(trimmed, 240),
                    "repaired malformed tool arguments JSON from model provider"
                );
                return Ok(repaired);
            }
            let preview = sanitize_sse_diagnostic(trimmed, 240);
            tracing::warn!(
                tool = name,
                parse_error = %err,
                raw_len = raw.len(),
                raw_preview = %preview,
                "tool arguments are invalid JSON and could not be repaired; recording synthetic error payload so the agent turn can recover"
            );
            Ok(serde_json::json!({
                "_malformed_arguments_error": err.to_string(),
                "_malformed_arguments_preview": preview,
            }))
        }
    }
}

fn repair_tool_arguments_json(raw: &str) -> Option<Value> {
    let mut candidate = raw.trim();
    if let Some(rest) = candidate.strip_prefix("```") {
        let rest = rest
            .strip_prefix("json")
            .or_else(|| rest.strip_prefix("JSON"))
            .unwrap_or(rest)
            .trim_start();
        candidate = rest.strip_suffix("```").unwrap_or(rest).trim();
    }
    if let (Some(start), Some(end)) = (candidate.find('{'), candidate.rfind('}'))
        && start < end
    {
        candidate = &candidate[start..=end];
    }
    let normalized = escape_raw_controls_and_trailing_commas(candidate);
    if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&normalized) {
        return Some(Value::Object(map));
    }
    let mut trimmed = normalized.as_str();
    while let Some(stripped) = trimmed.strip_suffix('}') {
        let with_one = format!("{stripped}}}");
        if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&with_one) {
            return Some(Value::Object(map));
        }
        trimmed = stripped.trim_end();
        if !trimmed.ends_with('}') {
            break;
        }
    }
    None
}

fn escape_raw_controls_and_trailing_commas(input: &str) -> String {
    let mut escaped = String::with_capacity(input.len() + 16);
    let mut in_string = false;
    let mut backslash = false;
    for ch in input.chars() {
        if in_string {
            if backslash {
                backslash = false;
                escaped.push(ch);
                continue;
            }
            match ch {
                '\\' => {
                    backslash = true;
                    escaped.push(ch);
                }
                '"' => {
                    in_string = false;
                    escaped.push(ch);
                }
                '\n' => escaped.push_str("\\n"),
                '\r' => escaped.push_str("\\r"),
                '\t' => escaped.push_str("\\t"),
                c if c.is_control() => {
                    for u in c.escape_unicode() {
                        escaped.push(u);
                    }
                }
                c => escaped.push(c),
            }
        } else {
            if ch == '"' {
                in_string = true;
            }
            escaped.push(ch);
        }
    }
    let mut out = String::with_capacity(escaped.len());
    let chars: Vec<char> = escaped.chars().collect();
    let mut i = 0;
    let mut str_mode = false;
    let mut esc = false;
    while i < chars.len() {
        let ch = chars[i];
        if str_mode {
            if esc {
                esc = false;
            } else if ch == '\\' {
                esc = true;
            } else if ch == '"' {
                str_mode = false;
            }
            out.push(ch);
            i += 1;
            continue;
        }
        if ch == '"' {
            str_mode = true;
            out.push(ch);
            i += 1;
            continue;
        }
        if ch == ',' {
            let mut j = i + 1;
            while j < chars.len() && chars[j].is_whitespace() {
                j += 1;
            }
            if j < chars.len() && (chars[j] == '}' || chars[j] == ']') {
                i += 1;
                continue;
            }
        }
        out.push(ch);
        i += 1;
    }
    out
}

fn parse_ollama_tool_calls(value: Option<&Value>, offset: usize) -> Result<Vec<ToolIntent>> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    if value.is_null() {
        return Ok(Vec::new());
    }
    let calls = value
        .as_array()
        .ok_or_else(|| Error::MalformedModelResponse {
            reason: "tool calls must be an array".to_owned(),
        })?;
    if offset.saturating_add(calls.len()) > MAX_TOOLS {
        return malformed("tool call count exceeds limit");
    }
    let mut output = Vec::with_capacity(calls.len());
    let mut provider_ids = HashSet::new();
    for (index, call) in calls.iter().enumerate() {
        let function = call
            .get("function")
            .and_then(Value::as_object)
            .ok_or_else(|| Error::MalformedModelResponse {
                reason: "tool call has no function".to_owned(),
            })?;
        let name = required_bounded_string(function.get("name"), "tool name", 128)?;
        validate_provider_tool_name(&name)?;
        let arguments = match function.get("arguments") {
            Some(value @ Value::Object(_)) => value.clone(),
            Some(Value::String(value)) => parse_lenient_tool_arguments(&name, value)?,
            None | Some(Value::Null) => {
                tracing::warn!(
                    tool = %name,
                    "ollama tool call omitted arguments; defaulting to empty JSON object `{{}}`"
                );
                Value::Object(Map::new())
            }
            _ => return malformed("tool arguments must be a JSON object"),
        };
        if !arguments.is_object() {
            return malformed("tool arguments must be a JSON object");
        }
        let provider_id = optional_bounded_string(call.get("id"), "tool call identity", 256)?;
        if provider_id
            .as_ref()
            .is_some_and(|id| !provider_ids.insert(id.clone()))
        {
            return Err(Error::DuplicateToolCall);
        }
        let id = provider_id
            .clone()
            .unwrap_or_else(|| format!("ollama-call-{}", offset + index));
        output.push(ToolIntent {
            id,
            provider_id,
            name,
            arguments,
        });
    }
    Ok(output)
}

fn required_bounded_string(value: Option<&Value>, label: &str, max_bytes: usize) -> Result<String> {
    optional_bounded_string(value, label, max_bytes)?.ok_or_else(|| Error::MalformedModelResponse {
        reason: format!("{label} is missing"),
    })
}

fn validate_provider_tool_name(value: &str) -> Result<()> {
    if value.is_empty()
        || value.len() > 128
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'))
    {
        return malformed("tool name is invalid");
    }
    Ok(())
}

fn parse_finish_reason(value: Option<&Value>) -> Result<FinishReason> {
    let Some(value) = value.filter(|value| !value.is_null()) else {
        return Ok(FinishReason::Other("unknown".to_owned()));
    };
    let value = value
        .as_str()
        .ok_or_else(|| Error::MalformedModelResponse {
            reason: "finish reason must be text".to_owned(),
        })?;
    if value.len() > 128 || value.chars().any(char::is_control) {
        return malformed("finish reason is invalid");
    }
    Ok(match value {
        "stop" => FinishReason::Stop,
        "length" => FinishReason::Length,
        "tool_calls" | "tool_call" => FinishReason::ToolCalls,
        "content_filter" => FinishReason::ContentFilter,
        other => FinishReason::Other(other.to_owned()),
    })
}

fn parse_ollama_finish_reason(value: Option<&Value>, has_tools: bool) -> Result<FinishReason> {
    if value.is_none_or(Value::is_null) {
        return Ok(infer_ollama_finish_reason(has_tools));
    }
    let reason = parse_finish_reason(value)?;
    Ok(match reason {
        FinishReason::Stop => infer_ollama_finish_reason(has_tools),
        reason => reason,
    })
}

fn infer_ollama_finish_reason(has_tools: bool) -> FinishReason {
    if has_tools {
        FinishReason::ToolCalls
    } else {
        FinishReason::Stop
    }
}

fn parse_openai_usage(value: Option<&Value>) -> Result<Option<ModelUsage>> {
    let Some(value) = value else {
        return Ok(None);
    };
    if value.is_null() {
        return Ok(None);
    }
    let input_tokens = required_u64(value.get("prompt_tokens"), "prompt token count")?;
    let output_tokens = required_u64(value.get("completion_tokens"), "completion token count")?;
    let total_tokens = value
        .get("total_tokens")
        .and_then(Value::as_u64)
        .unwrap_or_else(|| input_tokens.saturating_add(output_tokens));
    Ok(Some(ModelUsage {
        input_tokens,
        output_tokens,
        total_tokens,
    }))
}

fn parse_ollama_usage(root: &Value) -> Result<Option<ModelUsage>> {
    let Some(input_tokens) = root.get("prompt_eval_count").and_then(Value::as_u64) else {
        return Ok(None);
    };
    let output_tokens = required_u64(root.get("eval_count"), "Ollama output token count")?;
    let total_tokens =
        input_tokens
            .checked_add(output_tokens)
            .ok_or_else(|| Error::MalformedModelResponse {
                reason: "token count overflow".to_owned(),
            })?;
    Ok(Some(ModelUsage {
        input_tokens,
        output_tokens,
        total_tokens,
    }))
}

fn required_u64(value: Option<&Value>, label: &str) -> Result<u64> {
    value
        .and_then(Value::as_u64)
        .ok_or_else(|| Error::MalformedModelResponse {
            reason: format!("{label} is missing or invalid"),
        })
}

fn malformed<T>(reason: &str) -> Result<T> {
    Err(Error::MalformedModelResponse {
        reason: reason.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn test_request() -> ModelRequest {
        ModelRequest {
            model: "Tiel-Coder-35B-Test".to_owned(),
            messages: vec![ModelMessage::User("hi".to_owned())],
            tools: Vec::new(),
            tool_choice: ToolChoice::None,
            reasoning_effort: None,
            output_schema: None,
            max_output_tokens: None,
        }
    }

    #[test]
    fn reliability_streaming_requests_ask_for_usage() {
        let request = test_request();
        let wire: Value = serde_json::from_slice(
            &encode_request(LocalModelProvider::LlamaServer, &request, true).unwrap(),
        )
        .unwrap();
        assert_eq!(wire["stream_options"]["include_usage"], true);
        let unary: Value = serde_json::from_slice(
            &encode_request(LocalModelProvider::LlamaServer, &request, false).unwrap(),
        )
        .unwrap();
        assert!(unary.get("stream_options").is_none());
    }

    #[test]
    fn reliability_serving_capacity_is_positive_bounded_and_not_training_capacity() {
        assert_eq!(
            parse_context_limit(Some(&json!(262144))).unwrap(),
            Some(262144)
        );
        assert_eq!(parse_context_limit(None).unwrap(), None);
        assert_eq!(parse_context_limit(Some(&Value::Null)).unwrap(), None);
        for bad in [
            json!(0),
            json!(-1),
            json!(1048577),
            json!("8192"),
            json!(8192.5),
        ] {
            assert!(parse_context_limit(Some(&bad)).is_err(), "{bad}");
        }
    }

    // Regression: the native transport must tolerate a reasoning preamble that
    // precedes textual content (the exact pattern Rig closed on as
    // "unsupported non-text provider content").
    #[test]
    fn streaming_decoder_accumulates_reasoning_before_content() {
        let request = test_request();
        let mut decoder = StreamDecoder::new(LocalModelProvider::LlamaServer, &request);
        let cancellation = CancellationToken::new();
        let deadline = Instant::now() + Duration::from_secs(30);
        let mut events = 0usize;
        let records = [
            r#"{"choices":[{"delta":{"role":"assistant","content":null,"reasoning_content":"We "}}]}"#,
            r#"{"choices":[{"delta":{"role":"assistant","content":null,"reasoning_content":"reply"}}]}"#,
            r#"{"choices":[{"delta":{"role":"assistant","content":"hello"}}]}"#,
            r#"{"choices":[{"delta":{"role":"assistant","content":" world"},"finish_reason":"stop"}]}"#,
            "[DONE]",
        ];
        for record in records {
            let line = format!("data: {record}\n");
            decoder
                .push(line.as_bytes(), &cancellation, deadline, &mut |_event| {
                    events += 1;
                    Ok(())
                })
                .expect("push should succeed");
        }
        let turn = decoder
            .finish(&mut |_event| Ok(()))
            .expect("finish should succeed");
        assert_eq!(turn.text, "hello world");
        assert_eq!(turn.reasoning.as_deref(), Some("We reply"));
        assert_eq!(turn.finish_reason, FinishReason::Stop);
        assert!(events >= 2, "expected text/reasoning deltas to be emitted");
    }

    #[test]
    fn streaming_provider_failures_are_typed_without_exposing_partial_calls() {
        let request = test_request();
        let cancellation = CancellationToken::new();
        let deadline = Instant::now() + Duration::from_secs(30);
        for (frame, expected) in [
            (
                "event: error\ndata: {\"error\":{\"message\":\"got exception: Unexpected empty grammar stack after accepting piece: private-value\",\"type\":\"server_error\"}}\n\n",
                "grammar",
            ),
            (
                "data: {\"error\":{\"message\":\"Unexpected empty grammar stack after accepting piece: private-value\"}}\n\n",
                "grammar",
            ),
            (
                "event: error\ndata: {\"message\":\"router failed: private-value\"}\n\n",
                "provider",
            ),
            ("data: {\"error\":null}\n\n", "malformed"),
            ("data: {invalid json}\n\n", "malformed"),
        ] {
            let mut decoder = StreamDecoder::new(LocalModelProvider::LlamaServer, &request);
            let mut events = Vec::new();
            let mut emit = |event| {
                events.push(event);
                Ok(())
            };
            decoder
                .push(
                    b"data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"partial\",\
                    \"tool_calls\":[{\"index\":0,\"id\":\"call\",\"function\":{\"name\":\"write_file\",\"arguments\":\"{}\"}}]}}]}\n\n",
                    &cancellation,
                    deadline,
                    &mut emit,
                )
                .unwrap();
            let error = decoder
                .push(frame.as_bytes(), &cancellation, deadline, &mut emit)
                .unwrap_err();
            match expected {
                "grammar" => assert!(matches!(error, Error::ModelProviderGrammarError), "{error}"),
                "provider" => assert!(matches!(error, Error::ModelProviderStreamError), "{error}"),
                _ => assert!(
                    matches!(error, Error::MalformedModelResponse { .. }),
                    "{error}"
                ),
            }
            assert!(!error.is_retryable());
            assert!(!error.to_string().contains("private-value"));
            assert!(
                matches!(events.as_slice(), [ModelStreamEvent::TextDelta(text)] if text == "partial")
            );
        }

        let mut ollama = StreamDecoder::new(LocalModelProvider::Ollama, &request);
        assert!(matches!(
            ollama.push(
                b"{\"error\":\"private-value\"}\n",
                &cancellation,
                deadline,
                &mut |_| Ok(()),
            ),
            Err(Error::ModelProviderStreamError)
        ));
    }

    // Unary (non-streaming) responses must likewise carry reasoning alongside
    // text without failing.
    #[test]
    fn unary_openai_response_carries_reasoning_and_text() {
        let request = test_request();
        let body = json!({
            "model": "Tiel-Coder-35B",
            "choices": [{
                "finish_reason": "stop",
                "message": {
                    "role": "assistant",
                    "content": "hi",
                    "reasoning_content": "because"
                }
            }]
        });
        let turn =
            parse_openai_unary(body.to_string().as_bytes(), &request).expect("unary should parse");
        assert_eq!(turn.text, "hi");
        assert_eq!(turn.reasoning.as_deref(), Some("because"));
        assert_eq!(turn.finish_reason, FinishReason::Stop);
    }

    // A streaming response that never emits the terminal marker must fail.
    #[test]
    fn streaming_without_terminal_record_fails() {
        let request = test_request();
        let mut decoder = StreamDecoder::new(LocalModelProvider::LlamaServer, &request);
        let cancellation = CancellationToken::new();
        let deadline = Instant::now() + Duration::from_secs(30);
        let line = "data: {\"choices\":[{\"delta\":{\"content\":\"hi\"}}]}\n";
        decoder
            .push(line.as_bytes(), &cancellation, deadline, &mut |_| Ok(()))
            .expect("push should succeed");
        let err = decoder
            .finish(&mut |_| Ok(()))
            .expect_err("finish should fail without a terminal record");
        matches!(err, Error::MalformedModelResponse { .. });
    }
}
