# Skott public contract test inputs

## Session rollover (`contract_context_rollover`)

Run `skott --headless --json --config CONFIG --log-dir LOG_DIR --cwd WORK
PROMPT` with separate temporary log and working directories. Headless
execution records by default and rejects `--no-logs`; no additional recording
flag is needed. Use an isolated `HOME` and XDG configuration. For this fixture
declare a native model in `CONFIG`:

```toml
schema_version = 1
default_provider = "llama-server"

[[models]]
id = "fixture"
provider = "llama-server"
base_url = "http://127.0.0.1:PORT"
model = "fixture"
context_limit = 4096
```

Use a bounded local HTTP fixture, not a real provider. For the initial
`GET /models` return `{"data":[{"id":"fixture","meta":{"n_ctx":16384}}]}`.
Reject the first `POST /v1/chat/completions` with status 400 and:

```json
{"error":{"type":"exceed_context_size","message":"fixture overflow","n_ctx":16384,"n_prompt_tokens":16400}}
```

For the next capacity probe return `n_ctx: 32768`. Inspect the replacement
completion request's `messages` for the original prompt and the line
`Previous session index: PATH`. Answer with `Content-Type: text/event-stream`
and blank-line-delimited frames:

```text
data: {"choices":[{"delta":{"content":"replacement answer"},"finish_reason":"stop"}]}

data: [DONE]

```

Decode version-one NDJSON stdout by line. Assert exactly one
`event.type == "finished"` and that `event.data.answer` is the replacement
answer. There should be two recorded session directories. The predecessor
identity is the exact `session.json` path in the replacement request (not a
separate `predecessor_session_id` field in stdout). Resolve that path to the
first session, verify `status == "completed"`, and use its `entries` array:
the entry with `kind == "user"` has a relative `path` to the original prompt
body. Assert the replacement directory is distinct. Bound socket reads,
accepts and the child lifetime; join the fixture even on a failed assertion.

## Read-only attachment (`contract_shared_runtime_attachment`)

Run `skott --attach JOURNAL` with piped stdout, isolated `HOME` and
`XDG_CONFIG_HOME`, and no provider configuration. Redirection selects plain
mode; do not add `--headless` or `--follow`. A bounded incomplete fixture:

```json
{"schema_version":1,"run_id":"fixture","sequence":1,"event":{"type":"run_start","data":{"host":"kvist"}}}
{"schema_version":1,"run_id":"fixture","sequence":2,"event":{"type":"note","data":"visible fixture event"}}
```

End both lines with LF; omit `run_end`. The invocation succeeds, prints the
fixture note and `[incomplete run; snapshot only, no terminal disposition
observed]` on stdout. Repeat with `--cancel-run` but no `--control SOCKET`.
The CLI rejects the request (usage exit status 2, stderr names `--control`).
`--guide TEXT` also requires that capability. Save the exact journal bytes
before both invocations and assert equality afterward.

## Reasoning Markdown (`contract_reasoning_markdown_display`)

Use a real PTY (at least 80 columns by 24 rows), not a pipe, and launch
`skott --config CONFIG --cwd WORK PROMPT` with the native model setup above
and private XDG directories. Use `nix::pty::openpty` and a controlling
terminal (for example `/usr/bin/setsid --ctty --wait` with the slave for
stdio). Use `TERM=xterm-256color`, a fresh temporary log directory, bounded
polling and a screen reconstruction such as `vte::Parser`; searching raw
terminal bytes would incorrectly count text erased by a later frame.

Respond to the capacity probe with the first `/models` reply above. For
`POST /v1/chat/completions`, send these `text/event-stream` frames in order:

````text
data: {"choices":[{"delta":{"reasoning_content":"Plan:\n- fixture list item\n\n```rust\nlet item = 7;\n```\n\n"},"finish_reason":null}]}

data: {"choices":[{"delta":{"content":"fixture answer"},"finish_reason":"stop"}]}

data: [DONE]

````

After the turn is idle, the visible frames should show the list item and
code as rendered rows (not the Markdown fences) and the answer. Send
Ctrl+T (`0x14`) and assert the reasoning rows disappear while the answer
remains; send Ctrl+T again and assert both rendered rows return, with the
answer still visible. This standalone Skott task uses collapse/reveal.
Krona's separate four-mode visibility task owns its own controls.
