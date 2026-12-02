# `sav`

`sav` is a standalone, bounded, Linux-first Rust library and CLI for the
provider-neutral mechanics of running AI agents and language models under
supervision. Within the Kvist platform, it serves as the foundational execution
and model transport engine powering Krona (`kvist`), the primary multi-tab
conversational workspace TUI, and Bark (`kvist shell`), the deterministic
CLI shell.

`sav` owns prompt acquisition, shell-free command rendering, named provider
profile resolution, process supervision, local model transport, and the
provider-neutral native agent runtime. It interfaces directly with Sovra, the
decision engine subsystem handling paused tasks, choices, and deterministic
scheduling, and executes role-scoped tasks across the four core Kvist roles:
`navigator` (front-end guide), `developer`, `architect`, and
`security-reviewer`. Architectural evolution is coordinated through Forma,
the proposal lifecycle subsystem managing changes in `.kvist/proposals/`, with
model and tool outputs inspected through Blad, the polyglot terminal viewer
(rendering markdown, syntect code syntax highlighting, diffs, and tool
inspections without a vertical scrollbar).

`sav` is a workspace peer component. It is consumed by Krona and Bark as the
`sav` Rust library, and is equally usable on its own through the `sav` binary.
It does not require the higher-level TUI or CLI layers and is not a sandbox:
it supervises host processes and local model transports within strict resource
and signal boundaries, leaving sandbox enforcement to embedding hosts.

## What it provides

- **Prompt acquisition** from positional arguments, standard input, an interactive
  terminal, or a private editor buffer. Existing artifacts are referenced by name,
  not embedded directly into prompts.
- **Shell-free command rendering** with documented placeholders
  (`{prompt}`, `{prompt_json}`, `{context_files}`, `{target_directory}`,
  `{reasoning_effort}`); no intermediate shell is ever spawned.
- **Named provider profiles** that allow multiple providers, models, and command
  templates to coexist and be selected per prompt or role.
- **Process supervision** with bounded streaming I/O, idle and loop detection,
  wall-clock and output limits, live cancellation, and full Linux process-group cleanup.
- **Local model transport** against loopback `llama-server` and `Ollama` endpoints,
  supporting token-by-token streaming, usage accounting, active loaded-model discovery,
  and bounded reasoning-text exposure.
- **Provider-model discovery (`models`)** against loopback HTTP catalogs and
  account-aware ACP catalogs, without running inference.
- **Shared native agent runtime** with host-injected tool brokering, context fitting,
  automated compaction, retries, bounded steering, and live cancellation.
- **ACP v1 session backend** driving external agents via Agent Client Protocol v1
  over bounded newline-delimited JSON-RPC 2.0.
- **Independent observation** through private versioned live journals (rotating at
  64 MiB segments) and separately authorized local Unix control sockets.
- **Offline Rust runtime scripts** for host-approved native registry and Git data
  mounts with private writable Cargo administration, providing locked protected
  and unlocked workspace wrapper variants.

## Subsystem Integration

- **Krona (`kvist`)**: Embeds `sav`'s native agent runtime loop, feeding live streaming
  events, turn metrics, and diagnostic journal logs directly into Krona's multi-tab
  conversational workspace TUI.
- **Bark (`kvist shell`)**: Uses `sav` for deterministic, scriptable CLI execution,
  running non-interactive agent tasks, batch runs, and tool pipelines.
- **Sovra**: When agent tasks pause, require human steering, or present choices,
  `sav` yields control to Sovra's deterministic scheduling engine.
- **Forma**: Executes prompts and agent evaluations for proposals authored and
  tracked within `.kvist/proposals/`.
- **Blad**: Model outputs, markdown responses, source diffs, and tool traces
  are formatted for Blad's scrollbar-free polyglot terminal viewport.
- **Roles**: Translates execution policies for `navigator` (front-end guide),
  `developer`, `architect`, and `security-reviewer` into concrete prompt
  templates, model limits, and tool-dispatch constraints.

## Configuration: The 5-File Hierarchy

Provider profiles are decoupled from individual projects and resolved across the
5-file XDG configuration hierarchy:

1. **System Providers**: `/etc/kvist/providers.toml` (system-wide provider pool)
2. **User Configuration**: `$XDG_CONFIG_HOME/kvist/config.toml` (global user settings)
3. **User Providers**: `$XDG_CONFIG_HOME/kvist/providers.toml` (or `$XDG_CONFIG_HOME/sav/registry.toml`)
4. **Project Configuration**: `<project>/kvist.toml` (project-level settings)
5. **Project Local Override**: `<project>/.kvist/config.toml` (and `.kvist/providers.toml`)

Visual themes are shared centrally in `themes/`. Provider resolution follows a strict
deterministic order without merging fields:
`Explicit CLI flag > Project Local (.kvist/) > Project Root (kvist.toml) > User XDG > System (/etc/kvist/)`.

## Runtime State Routing

All diagnostic journals, sessions, and transcripts use scope-aware state routing:

- **Project Scope**: When running within an identified project root:
  - Logs: `<project>/.kvist/logs/`
  - Sessions: `<project>/.kvist/sessions/`
  - Transcripts: `<project>/.kvist/transcripts/`
- **Standalone Scope**: When executing outside any project root, state routes to
  XDG Base Directories:
  - Logs: `$XDG_STATE_HOME/kvist/logs/` (fallback: `$HOME/.local/state/kvist/logs/`)
  - Sessions: `$XDG_DATA_HOME/kvist/sessions/` (fallback: `$HOME/.local/share/kvist/sessions/`)
  - Transcripts: `$XDG_DATA_HOME/kvist/transcripts/` (fallback: `$HOME/.local/share/kvist/transcripts/`)

## Building

`sav` is a Rust 2024 package with MSRV Rust **1.95**. It builds as both a
library crate (`sav`) and a standalone CLI binary (`sav`):

```bash
# Build the library and the CLI
cargo build -p sav

# Release build of the CLI
cargo build --release -p sav

# Run the test suite
cargo test -p sav
```

No external network services are required to build or test `sav`; model transport
and provider discovery are exercised against loopback endpoints only.

## Running `sav`

`sav` is the standalone CLI interface:

```bash
# Create a reusable provider profile interactively (probes, qualifies, saves)
sav setup

# List provider-advertised model IDs without running inference
sav models --provider ollama
sav models --provider llama-server --endpoint http://127.0.0.1:9931

# Run a supervised provider command from a prompt source
sav run --allow-host-execution --command "local-agent --prompt '{prompt}'" 'Inspect prompt.md if relevant'

# Inspect shared configuration without probing a provider
sav registry

# Resolve native and external profiles without copying provider facts
sav model --profile local-coder "Review this change"
sav run --allow-host-execution --profile copilot-coder "Review this change"
sav models --profile local-coder

# Send a text-only request through the local model transport
sav model --provider ollama --endpoint http://127.0.0.1:11434 --model qwen2.5-coder --stream 'Explain how to split a large task'
sav model --provider llama-server --endpoint http://127.0.0.1:9931 --model Qwen3.8-9B-Q4_K_M "Summarize the supplied prompt"
```

`run` requires exactly one command template or stored profile and an explicit
`--allow-host-execution`. `model` exposes no tools and performs no host process
execution. Standalone user profiles are stored at `$XDG_CONFIG_HOME/kvist/providers.toml`
(falling back to `$XDG_CONFIG_HOME/sav/registry.toml`), while project definitions
live in `.kvist/providers.toml`.

```toml
schema_version = 1
[profiles.local-coder.backend]
kind = "native"
provider = "ollama"
base_url = "http://127.0.0.1:11434"
model = "qwen2.5-coder"
context_limit = 32768

[profiles.copilot-coder.backend]
kind = "external-agent"
provider = "copilot"
executable = "copilot"
arguments = ["--prompt", "{prompt}", "--silent", "--model", "auto"]
model = "auto"
```

Native profiles execute via the direct HTTP transport, and external profiles
execute as supervised subprocesses or ACP sessions. External argument vectors
are literal and never parsed through a shell. Typed external profiles never
restart automatically. Setup discloses inherited host authority and potential
billing. Advertised catalog models and configured capability lists never grant
unauthorized tool permissions.

## Documentation

- [`REQUIREMENTS.md`](REQUIREMENTS.md): Functional and architectural requirements.
- [`CONTRACT.md`](CONTRACT.md): Public programmatic and CLI interface specifications.
- [`DESIGN.md`](DESIGN.md): Subsystem architecture, algorithms, and state machines.
