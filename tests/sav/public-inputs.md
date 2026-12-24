# Sav public-contract test inputs

Keep fixtures in the external suite, use `sav` downstream imports, and keep
test state in temporary directories. Cases do not need a real model or external
agent, access to `sav/src`, or any internal Sav test files.

The contract-test broker exposes only the flat suite: use `tests/contract.rs`
and `tests/public-inputs.md` for reads and searches. Do not prefix either
path with `sav/` or `tests/sav/`, or pass an absolute path.

## Cancellation

The ACP, native runtime, and external-agent fixtures use the root-exported
token. Construct it before calling the public API and pass `&cancel`. Call
`cancel.cancel()` first when testing prior cancellation; construct a fresh
token for the non-cancelled case.

```rust
let cancel = sav::CancellationToken::new();
cancel.cancel();
```

## ACP session (`contract_acp_session`)

Import `sav::acp::{run_session, SessionRequest, AcpEvent, AcpStopReason}`.
Pass a `std::io::Cursor` of newline-terminated JSON-RPC responses, a
`&mut Vec<u8>` to capture requests, and a `SessionRequest` with `cwd: &Path`
(absolute), `prompts: &[&str]`, `expected_model: Option<&str>`, `deadline:
Instant`, and `cancellation: &sav::CancellationToken`. Pass a callback
`FnMut(AcpEvent) -> sav::Result<()>` and a cleanup `FnOnce() -> sav::Result<()>`.
The result is `sav::Result<AcpStopReason>`.

For one prompt the numeric request IDs are 1 (`initialize`), 2 (`session/new`),
and 3 (`session/prompt`). Example reply lines with a correlated startup
notification before `session/new` returns:

```jsonl
{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}
{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"fixture","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"startup"}}}}
{"jsonrpc":"2.0","id":2,"result":{"sessionId":"fixture"}}
{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"fixture","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"answer"}}}}
{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"fixture","update":{"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"reasoning"}}}}
{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"fixture","update":{"sessionUpdate":"usage_update","used":10,"size":512}}}
{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"fixture","update":{"sessionUpdate":"token_usage","usage":{"totalTokens":12,"inputTokens":10,"outputTokens":2}}}}
{"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn"}}
```

Call `run_session(reader, writer, request, record, cleanup)` in that order.
For this fixture, require the events below in order and a returned
`AcpStopReason::EndTurn`:

```text
Output { text: "answer" }
Reasoning { text: "reasoning" }
Context { used: 10, size: 512 }
Usage { input_tokens: Some(10), output_tokens: Some(2), total_tokens: 12, cached_input_tokens: None }
Stop { reason: AcpStopReason::EndTurn }
```

The text fields are `String`; the total is `u64` and the input, output, and
cached counters are `Option<u64>` because the protocol reports them optionally. Other stop reasons are `MaxTokens`,
`MaxTurnRequests`, `Refusal`, and `Cancelled`. Check outbound
`protocolVersion`, `cwd`, empty `mcpServers`, and the absence of granted
client capabilities.

## Native runtime (`contract_sa_10`)

Use `sav::runtime::{AgentSession, ContextManager, Event, EventSink, ModelIdentity,
NativeRuntime, ToolExecutor, ToolOutcome, redact_event}` and the root exports
`sav::{CancellationToken, FinishReason, LocalModelProvider, ModelRequest,
ModelTransport, ModelTurn, ReasoningEffort, ToolDefinition, ToolIntent}`.
Construct a session and add a user message as follows:

```rust
use sav::runtime::{AgentSession, ModelIdentity};
use sav::{ReasoningEffort, ToolDefinition};

let definitions: Vec<ToolDefinition> = vec![ToolDefinition {
    name: String::from("fixture_lookup"),
    description: String::from("Read a fixture value"),
    parameters: serde_json::json!({"type": "object"}),
}];
let mut session: AgentSession = AgentSession::new(
    ModelIdentity {
        id: String::from("fixture"),
        model: String::from("from-explicit"),
    },
    ReasoningEffort::None,
    definitions,
    String::from("You are a test fixture."),
);
session.push_user("Look up the fixture value.");
```

`ModelTransport::complete(&self, &ModelRequest, &CancellationToken) ->
sav::Result<ModelTurn>` can return a scripted tool-intent turn followed by
a normal terminal turn; both must report the selected model. The trait also
requires `stream(&self, &ModelRequest, &CancellationToken, &mut dyn
FnMut(sav::ModelStreamEvent) -> sav::Result<()>) -> sav::Result<ModelTurn>`.
A no-I/O fixture can use a queue with interior mutability and emit fixture
events through that callback.

`ToolExecutor::execute(&self, &ToolIntent, &CancellationToken) ->
runtime::Result<ToolOutcome>` is the host authorization boundary. Return
`ToolOutcome::rejected()` for the denied intent without applying the effect.
Use `EventSink::send(&self, Event) -> runtime::Result<()>` to record
`redact_event(&event)` and assert dispatch/result and redaction independently.
Run with `NativeRuntime::default().run(&mut session, &transport, &executor,
&sink, &cancel, &mut context, None)`, and use
`ContextManager::for_model(8192)`. This test does not need a real sandbox
backend or a filesystem effect.

`ToolDefinition` has `name: String`, `description: String`, and
`parameters: serde_json::Value` (an object schema). `ToolIntent` has
`id: String`, `provider_id: Option<String>`, `name: String`, and `arguments:
serde_json::Value` (an object). Use a unique, nonempty call ID. Construct
`ModelTurn` with `text: String`, `reasoning: Option<String>`,
`tool_intents: Vec<ToolIntent>`, `finish_reason: FinishReason`, `provider:
LocalModelProvider`, `model: String`, `response_id: Option<String>`,
`provider_request_id: Option<String>`, `usage: Option<ModelUsage>`, and
`timings: Option<ModelTimings>`. Optional metadata can be `None`. Use
`FinishReason::ToolCalls` on the first turn and `FinishReason::Stop` on the
last. In the fake host, refuse an effect by returning `ToolOutcome::rejected()`
and assert the intended effect never happens. Classify the typed events
`TurnStart { model }`, `ToolCall { name, .. }`,
`ToolResult { name, failed, .. }`, and `Finished { message }` in the sink.
`redact_event(&Event)` returns `RedactedEvent`, which can be serialized
with `serde_json` to verify what the sink may publish.

## External agent admission (`contract_sa_11`)

Read this fixture via `tests/public-inputs.md`; read and edit the downstream
test via `tests/contract.rs`. For a scoped search in that file, pass the
literal `tests/contract.rs` path to `search_files`.

`sav::runtime::{ExternalAgentLaunch, ExternalAgentTier}` exposes launch
admission without spawning a process. Construct with
`ExternalAgentLaunch::new(tier, executable: String, version: Option<String>,
arguments: Vec<String>, workspace: String,
capabilities: Option<sav::runtime::Capabilities>, artifacts: Vec<String>,
vcs_diff: Option<String>)`, then call `launch(&sav::CancellationToken) ->
Result<LaunchEvidence, String>`. Exclusions are never host attestations:
`capabilities` is a verified backend probe result (`None` when no probe
ran). `ExternalAgentTier::Sandboxed` requires a complete probe
(`Capabilities::complete`); every tier requires a probe confirming
credential and network exclusion. A missing or incomplete probe is a
refusal. Also check prior cancellation and a successful fixture with a
small literal argv and matching evidence fields. Probe values describe
verified backend capabilities, not a request to execute anything.

`LaunchEvidence` echoes `executable: String`, `version: Option<String>`,
`arguments: Vec<String>`, `tier: ExternalAgentTier`, `workspace: String`,
`credentials_excluded: bool`, `network_excluded: bool`, `capabilities:
Option<sav::runtime::Capabilities>`, `artifacts: Vec<String>`, and
`vcs_diff: Option<String>`. It also exposes `policy: String`; for the
default sandboxed tier this is `"kvist-external-sandboxed"`.

## Isolated turn stream (`contract_sa_15`)

After the implementation prerequisite provides the pull API, construct
`sav::StreamDecoder::new(sav::LocalModelProvider::LlamaServer, &request)` and
call `sav::StreamHandle::start(decoder, deadline: Duration, source)`. The
scripted source is a `Send + 'static` closure
`FnOnce(&sav::StreamDecoderFeed) -> sav::Result<()>`. The retained producer
record describes this public API, but it is not published in the current tree
or retained task snapshot. Restore the producer delivery before writing the
pull-contract cases:

```rust
StreamDecoder::new(provider: LocalModelProvider, request: &ModelRequest) -> StreamDecoder
StreamHandle::start<F>(decoder: StreamDecoder, deadline: Duration, source: F) -> StreamHandle
StreamDecoderFeed::push(&self, bytes: &[u8]) -> sav::Result<bool>
StreamHandle::poll(&self, timeout: Duration) -> StreamPull
StreamHandle::abort(&self)
StreamHandle::finish(&self) -> sav::Result<ModelTurn>
MAX_BUFFERED_STREAM_EVENTS: usize // 64 in that implementation
```

Use `feed.push(bytes)?` with in-memory, blank-line-delimited SSE frames as
below. Distinct reasoning and answer fragments let the test check
`ModelStreamEvent::ReasoningDelta(String)`, `TextDelta(String)`,
and `ToolIntent(ToolIntent)` in provider order without assuming one event per
wire frame. Use a complete, valid tool call for a declared request tool.

```rust
use sav::{ModelMessage, ModelRequest, ToolChoice, ToolDefinition};

let request = ModelRequest {
    model: String::from("from-explicit"),
    messages: vec![ModelMessage::User(String::from("Look up the fixture value."))],
    tools: vec![ToolDefinition {
        name: String::from("fixture_lookup"),
        description: String::from("Read a fixture value"),
        parameters: serde_json::json!({
            "type": "object",
            "properties": {"key": {"type": "string"}},
            "required": ["key"]
        }),
    }],
    tool_choice: ToolChoice::Auto,
    reasoning_effort: None,
    output_schema: None,
    max_output_tokens: None,
};
let frames: &[u8] = br#"data: {"model":"from-explicit","choices":[{"index":0,"delta":{"reasoning_content":"think"},"finish_reason":null}]}

data: {"model":"from-explicit","choices":[{"index":0,"delta":{"content":"look up"},"finish_reason":null}]}

data: {"model":"from-explicit","choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"id":"call_fixture","type":"function","function":{"name":"fixture_lookup","arguments":"{\"key\":\"demo\"}"}}]},"finish_reason":null}]}

data: {"model":"from-explicit","choices":[{"index":0,"delta":{},"finish_reason":"tool_calls"}]}

data: [DONE]

"#;
assert_eq!(request.tools[0].name, "fixture_lookup");
assert!(frames.ends_with(b"data: [DONE]\n\n"));
```

The callback-based `ModelTransport::stream` is not a substitute for this
case. The completed tool intent names `fixture_lookup`, carries provider ID
`call_fixture`, and has object arguments `{"key":"demo"}`; compare the
canonical `id` to the corresponding terminal-turn call instead of assuming
it equals the wire ID.

`handle.poll(timeout)` returns `sav::StreamPull::Event(event)`, `Empty`, or
`Finished(Option<ModelTurn>)`. Drain to `Finished` and verify the terminal
turn via `finish()`. To test backpressure, produce more than
`sav::MAX_BUFFERED_STREAM_EVENTS` one-character answer deltas; while the
consumer holds the queue full, the producer cannot return from `push`.
Coordinate the producer and consumer with bounded channels and poll
deadlines, not a real provider or unbounded sleeps. Call `abort()` while the
producer is backpressured, check the terminal cancellation with `finish()`
after `Finished`, and use a source-exit signal to verify that dropping the
handle joins the worker. A cancelled stream must not claim a successful
terminal turn.

## CLI registry, discovery and host consent

Use `Command::new(env!("CARGO_BIN_EXE_sav"))`. `sav registry [--registry PATH]
[--profile NAME]` prints a JSON array of resolved profiles. Explicit `PATH`
overrides `<cwd>/.kvist/providers.toml`, which overrides the user registry.
Use an isolated `XDG_CONFIG_HOME`; `sav/registry.toml` is the legacy fallback
location. To exercise a whole-profile replacement, change the `model` field
in each source and inspect `profile.backend.model` in the selected result.
A missing explicit file must fail, not fall back to the project or user file.
Minimal registry:

```toml
schema_version = 1
[profiles.fixture.backend]
kind = "native"
provider = "llama-server"
model = "from-explicit"
base_url = "http://127.0.0.1:12345"
```

The same TOML can be supplied to `sav::registry::Registry::parse(&Path,
&str)?.resolve("fixture")?`; call `native()?.model` on the resolved
profile. Registry inspection does not connect to the base URL.

For `test_sav_decoupled_xdg_providers_loading`, the implementation handoff
declares `sav::registry::RegistryPaths` with public `system`, `user`,
`project_root`, `project`, and `explicit` fields of type `Option<PathBuf>`.
The current tree and retained task snapshot lack `system`; restore the
producer delivery before writing the system-layer case.
Construct a value with paths pointing into the test directory (and `None`
for unused layers). Call `paths.load() -> sav::Result<Registry>` and
`registry.resolve("fixture") -> sav::Result<ResolvedProfile>`, then compare
`profile.native()?.model`. Give `fixture` a distinct model in the system and
user files. Put `response_reserve = 1024` under `[profiles.fixture.backend]`
only in the lower layer; the selected user definition must not inherit it.
Remove the optional user file to expose the system profile. An existing
malformed user file instead makes `load()`
return `sav::Error::InvalidProfileConfiguration { path, reason }` naming
the user path without echoing the malformed value. Do not write to `/etc`.
The CLI user store is
`$XDG_CONFIG_HOME/kvist/providers.toml`; the older `sav/registry.toml` is
the fallback. The project root can combine `[profiles]` with ordinary
Kvist settings; the standalone provider files are strictly registry documents.

`sav models --provider llama-server --endpoint http://127.0.0.1:PORT --json`
fetches `/v1/models` and returns a catalog with a `models` array of objects
containing `id`. Use a bound local listener and reply with HTTP 200 and a
`Content-Length` for `{"data":[{"id":"z"},{"id":"a"},{"id":"z"}]}`.
Assert first occurrence order `z`, `a`. An empty `data` array yields a
nonzero exit with `catalog must contain at least one model`. Join the
fixture deterministically; use bounded socket waits, not sleeps or a real
provider.

`sav run --command TEMPLATE [--allow-host-execution] PROMPT` is the
process-backed route. Pass `TEMPLATE` as one CLI argument; Sav splits it
into literal argv with no shell interpretation. For example, use
`/usr/bin/touch '<absolute temporary sentinel>'` and prompt `fixture`. Without
the flag, expect exit 1, a diagnostic containing
`explicit --allow-host-execution acknowledgement`, and no sentinel. With the
flag, the same local command must create it.

## Journal routing (`test_sav_standalone_journal_routing`)

The direct model CLI is `sav model --profile fixture --registry PATH --json
PROMPT`, not process-backed `sav run`. Use the registry example above
and a temporary numeric-loopback llama-server responding to
`POST /v1/chat/completions` with `Content-Type: application/json` and
`{"model":"from-explicit","choices":[{"index":0,"message":{"role":"assistant","content":"fixture reply"},"finish_reason":"stop"}]}`.
For the streaming transport cases below, use
`Content-Type: text/event-stream` and these SSE data frames separated by
blank lines:

```text
data: {"model":"from-explicit","choices":[{"index":0,"delta":{"content":"fixture reply"},"finish_reason":null}]}

data: {"model":"from-explicit","choices":[{"index":0,"delta":{},"finish_reason":"stop"}]}

data: [DONE]
```

Set private absolute `XDG_STATE_HOME`, `XDG_DATA_HOME`, and `HOME` for the
child. Require a journal with `run_start` and `run_end` in
`$XDG_STATE_HOME/kvist/logs/` outside a project, no `.kvist` under the
standalone working directory, and a journal under `<project>/.kvist/logs/`
for a project marked by `kvist.toml`. The CLI journal wiring is a prerequisite;
successful stdout alone does not establish routing.

## Provider timings and FIFO admission

Use the loopback SSE fixture above with
`sav::DirectModelTransport::new(sav::LocalModelProvider::LlamaServer,
endpoint: &str, deadline: Duration, max_response_bytes: usize)`.
Call `sav::ModelTransport::stream(&transport, &request, &cancel, &mut callback)`.
Send a `sav::ModelRequest` with the fixture model, a user message, empty
tools, `sav::ToolChoice::None`, and optional fields unset. For the timings
case, add distinct values for `usage.prompt_tokens` and
`timings.prompt_n`, plus `timings.predicted_n` and their millisecond
fields `prompt_ms` and `predicted_ms`. Compare `ModelTurn.usage` with
`ModelTurn.timings` (`prompt_eval_tokens`, `generation_tokens`,
`prompt_seconds`, `generation_seconds`) rather than using one in place
of the other.

For FIFO, first confirm the concurrency producer's public surface is present
in the selected snapshot's Rustdoc. A completed queue entry is not proof of
delivery. If the transport cannot be configured with a one-request limit or
there is no way to observe queue admission, report the missing producer
output rather than inventing a builder or adding sleep-based synchronization.
Hold the first HTTP response, confirm admission of two later requests, then
assert the order of the actual requests using bounded waits.

## Navigator role parameters

Use two valid profiles from the registry fixture. Once the producer phase
provides `[roles.navigator]` and `[roles.developer]` profile bindings, call
`Registry::resolve_role("navigator")` and `"developer"` and inspect their
native profiles. Pass those profiles to
`sav::resolve_role_execution(role: sav::runtime::Role, native:
&sav::registry::NativeModel, effort: Option<sav::ReasoningEffort>,
response_reserve: u32)`. Assert the returned `model`, `reasoning_effort`,
and `response_reserve`: the implicit navigator effort is `Low`, its default
reserve is 512, and developer keeps its caller-provided settings.
