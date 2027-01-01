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

## External session (`contract_external_session`)

`skott --setup --registry PATH` reads line-based answers from stdin via
`sav::run_registry_setup` and writes the shared registry. The provider
menu is numbered 1–6 (1 llama-cli, 2 llama-server, 3 Ollama, 4 Copilot,
5 Gemini, 6 custom executable). An empty line selects the bracketed
default (3, Ollama) for the menu, and the default for every
`prompt_with_default` question (URL, profile name, model selection).
A line containing only `q`, `cancel`, or ESC cancels setup.

For a **deterministic setup-created external-agent profile**, use a
stub executable as the provider and answer:

1. `4` — Copilot (external agent).
2. The stub executable path, only if `copilot --version` is not
   accessible on PATH: setup first probes `copilot --version` with a
   10-second bounded run; when the probe succeeds, no path prompt is
   asked and `copilot` is used verbatim.
3. The model selection: setup runs bounded no-prompt ACP model
   discovery against the executable. When discovery fails it offers
   only the fallback `auto` plus `Other model ID...`; answer `1` for
   the fallback, or the custom index and then the model ID. When
   discovery succeeds, answer the number of the wanted model, or an
   empty line for the catalog default.
4. An empty line for `Profile name` (default: `copilot`).

The profile is then qualified with the fixed prompt
`Reply with exactly: OK`. Without `--force`, a failed qualification
refuses to save the profile; with `--force`, an unqualified profile is
saved and the failure is reported. `--model` does **not** change the
setup prompt sequence: it selects a model for a run, and setup ignores
it. `--force` only changes the qualification gate, never the questions.

To select a setup-created profile in the interactive frontend, launch
`skott --config CONFIG --registry REGISTRY --model <profile-name> PROMPT`
on a real PTY (see Reasoning Markdown above). The prompt is staged and
auto-started at startup — no keystrokes are needed to submit it. When
the turn is idle, quit with Ctrl+Q (`0x11`): it quits immediately,
regardless of a running turn or staged prompt. Ctrl+C cancels a
running turn and only quits once idle; Ctrl+D quits only with an empty
prompt. Use Ctrl+Q for deterministic teardown.

The **mismatched-model** diagnostic is produced by the confined
inference relay when the provider response does not identify the
selected model: a non-streaming completion whose top-level `model`
field differs from the selected model is refused with
`provider response does not identify the selected model`. Trigger it
with a fixture that answers `POST /v1/chat/completions` with
`{"model": "<other>", "choices": [...]}` for the selected model.
External-agent host execution with `--headless` (or without a TTY)
refuses with `external-agent host execution requires an interactive
terminal; headless/protected execution is not supported` (exit 2).

## Exit codes and `--list-models` (`contract_skott_exit_codes_and_list_models`)

Exit codes come from `Error::exit_code` in `skott/src/error.rs` and
clap's `exit_code` for parse failures. Distinct documented failure
classes:

| Failure | Trigger | Exit |
|---|---|---|
| Usage / parse error | Unknown flag, conflicting flags, `--attach` control action (`--cancel-run` / `--guide`) without `--control` | 2 |
| Invalid effort | `--effort bogus` (parse via `skott::parse_effort`) | 2 |
| Unknown model | `--model <id>` not among `config.selection_ids()` (interactive and headless paths) | 2 |
| Non-interactive | Interactive run with piped stdin/stdout; external-agent host execution with `--headless` | 2 |
| Toolchain unavailable | A `[[toolchains]]`-required profile probe fails with the profile set to `on` | 2 |
| Tool policy denial | A shell/file-tool intent denied by policy (e.g. forbidden command, non-canonical path) | 3 |
| Generic failure | Any other error (bad config, provider transport, IO) | 1 |
| Interrupted | Ctrl-C / cancellation | 130 |
| Success | Normal completion | 0 |

### Deterministic fixtures for exit 3 and exit 130

Exit 3 and exit 130 cannot be produced by a flag alone: they are
only reachable through a live run, so each has a fixture provider
that makes the trigger deterministic. Both fixtures run the public
CLI headlessly against an isolated `skott.toml` (isolated `HOME`
and `XDG_CONFIG_HOME`), with no real provider involved.

**Exit 3 — tool policy denial.** Configure a deny rule and have the
fixture provider answer with a streaming tool call for the denied
tool:

```toml
[tool_policy]
shell_deny_prefixes = ["rm -rf"]
```

The provider answers `GET /models` with a capacity body
(`{"data":[{"id":"fixture","meta":{"n_ctx":4096}}]}`), then answers
`POST /v1/chat/completions` with a single `data:` frame whose
`choices[0].delta.tool_calls` contains one call:
`{"index":0,"id":"call-denied","type":"function","function":
{"name":"shell","arguments":"{\"command\": \"rm -rf /fixture\"}"}}`,
followed by a `finish_reason: "tool_calls"` frame and `[DONE]`.
Rendering that intent is refused by policy before any sandbox
execution, so the headless run exits **3**. A file-tool variant
uses a non-canonical path (for example `../escape`) as the
`write_file` argument instead.

**Exit 130 — interrupted.** The fixture provider answers the
capacity probe as above, then accepts the completion request and
holds it open without responding. The test waits until the child
is blocked on the provider, then delivers `SIGINT` to the child
process (`kill -INT <pid>`). The run's cancellation handler ends
the run and the process exits **130**. No real Ctrl-C is needed;
the signal is the documented trigger, and the test asserts the
child was still running when the signal was delivered.

`--list-models` prints a fenced `text` block (backtick fence, minimum
three backticks) starting with `configured models:`. Native models
print as:

```text
  *<id>          <provider>      <base_url>  <model>  (deadline <n>s)
```

where `<provider>` is the canonical kebab-case name `llama-server` or
`ollama`, and `*` marks the default model. External ACP entries print
as `  <id>          external-acp <executable>`. Shared external-agent
profiles print as `  <name>        external-agent <provider>  <executable>  <model> (<scope>)`
with `<provider>` in kebab-case (`copilot`, `gemini`, `llama-cli`,
`custom`). The block ends with:

```text
default provider: <default_provider>
fall-back model: <label>
```

`--list-models` never contacts a provider: it only loads the
configuration (with the registry, when `--registry` is given) and
prints. Assert the kebab-case provider names and the fenced shape
from this section, not from implementation internals.
