# skott

A first-class, sandbox-integrated interactive agent runner and conversational workspace
engine for Kvist. `skott` powers **Krona** (`kvist`), the primary multi-tab conversational
workspace TUI, and functions as an autonomous standalone agent runner shell (`skott`) and
headless automation runner.

Every tool the agent executes runs inside the Linux Bubblewrap sandbox via `galla`,
guaranteeing hermetic execution without per-action operator prompts: tools, working
directories, and authority boundaries are declared up front. Terminal transcripts,
source code syntax highlighting via `syntect`, unified diffs, and tool call inspections
are rendered natively by **Blad** (`kvist-blad`), with deterministic CLI equivalency headers
and no vertical scrollbar.

## System Architecture

`skott` operates as the interactive execution and workspace engine within the unified
Kvist architecture:

- **Krona (`kvist`):** The primary multi-tab conversational workspace TUI. `skott` drives
  the tab-orchestration runtime across slots `F1`–`F11`. Slot `F1` hosts the persistent
  project conversation driven by the `navigator` role, `F2` hosts Bark, and dynamic slots `F3`–`F11`
  host embedded Blad viewers, active run observers, live reproduction sandboxes, and
  isolated sub-agent sessions.
- **Bark (`kvist shell`):** The deterministic CLI shell for model-independent command
  completion, batch execution, queue manipulation, and offline workflow inspection.
- **Sovra:** The decision engine subsystem. When an agent pauses execution due to design
  conflicts or missing choices, Sovra evaluates options, prepares frozen action
  descriptors, and stages deterministic resolutions confirmed via Krona or Bark.
- **Forma:** The proposal lifecycle subsystem governing architectural modifications
  via versioned proposals under `.kvist/proposals/` and executing staged delivery slices.
- **Blad:** The polyglot terminal viewer embedded within Krona and standalone as `blad`.
  Blad renders Markdown, syntect-highlighted code blocks, diffs, and tool inspections
  without vertical scrollbars to maintain clean terminal selection buffers.
- **5-File XDG Configuration Hierarchy:** Providers and credentials are fully decoupled
  from project repositories and can be shared system-wide in `/etc/kvist/`.
- **Scope-Aware Runtime State:** Execution state is strictly partitioned: managed
  workspaces route to `<project>/.kvist/logs|sessions|transcripts`, whereas standalone
  runs strictly route to XDG Base Directories (`$XDG_STATE_HOME`, `$XDG_DATA_HOME`).
- **Four Operational Roles:**
  - `navigator`: Front-end guide driving Krona's primary project workspace (`F1`).
  - `developer`: Implementation agent writing source code and tests in Galla sandboxes.
  - `architect`: System designer defining component contracts and authoring Forma proposals.
  - `security-reviewer`: Verification specialist performing post-implementation audits.

## Prerequisites

**Building.** Rust **1.95** (MSRV) on Linux. `skott` is a workspace member built with
`cargo build -p kvist-skott` together with `kvist-roetter`, `kvist-sav`, `kvist-galla`,
and `kvist-blad`.

**Running.** An interactive terminal and valid configuration in the 5-file XDG hierarchy.
At least one reachable model provider (e.g. `llama-server`, `vLLM`, or `Ollama`) declared in
`/etc/kvist/providers.toml` or `$XDG_CONFIG_HOME/kvist/providers.toml`. Sandboxed execution
requires an installed `galla` runner and Bubblewrap backend; `skott` fails closed if sandbox
isolation cannot be established.

## Quick Start

```bash
# Launch Krona primary multi-tab conversational workspace (navigator on F1)
kvist

# Launch standalone interactive agent shell in current directory
skott

# Launch with specific model and prompt
skott -m local-coder "Inspect project dependencies and run tests"

# Headless batch execution with version-one NDJSON output
skott --headless "Implement validation suite" --json

# Interactive provider and profile discovery wizard
skott --setup

# Inspect configured models across system and user providers
skott --list-models

# Provision offline native Cargo dependency cache
skott --vendor --cwd /path/to/project
skott --vendor --check
skott --vendor --offline
```

## Configuration: 5-File XDG Hierarchy

Configuration decouples model infrastructure from project repositories across five
standard tiers:

| File                     | Scope                                                    | VCS Status       | Purpose                                                                           |
| :----------------------- | :------------------------------------------------------- | :--------------- | :-------------------------------------------------------------------------------- |
| **`providers.toml`**     | `/etc/kvist/` or `$XDG_CONFIG_HOME/kvist/`               | Never committed  | Providers, endpoints, credential references, context limits, and profile catalog. |
| **`config.toml`**        | `/etc/kvist/` or `$XDG_CONFIG_HOME/kvist/`               | Never committed  | Global UI settings (theme, scrollbar, thinking mode), keybindings, default roles. |
| **`kvist.toml`**         | `<project>/kvist.toml`                                   | Committed to Git | Team contract: component paths, sandbox mounts, test policy, role bindings.       |
| **`.kvist/config.toml`** | `<project>/.kvist/config.toml`                           | Gitignored       | Developer-private local project overrides.                                        |
| **`themes/<name>.toml`** | `/etc/kvist/themes/` or `$XDG_CONFIG_HOME/kvist/themes/` | Never committed  | CSS Color Module Level 4 theme definitions.                                       |

### Cascading Precedence

Configuration values resolve in strict order:

1. CLI Arguments (`--theme`, `--profile`, `--model`, `--role`)
2. Environment Variables (`KVIST_THEME`, `KVIST_PROVIDER`, `XDG_*`)
3. Project Private Overrides (`<project>/.kvist/config.toml`)
4. Project Contract (`<project>/kvist.toml`)
5. User Global Configuration (`$XDG_CONFIG_HOME/kvist/`)
6. System-Wide Configuration (`/etc/kvist/` or `$XDG_CONFIG_DIRS/kvist/`)
7. Built-in Defaults

On multi-user servers, system administrators configure shared endpoints (such as local
`llama-server` clusters) in `/etc/kvist/providers.toml`. All local operators and projects
inherit these models without manual setup.

## Scope-Aware Runtime State

`skott` enforces a zero-pollution guarantee through scope-aware path routing:

- **Project Workspace Scope:** When launched inside a recognized Kvist project root, all
  runtime artifacts are contained within `<project>/.kvist/`:
  - Logs: `.kvist/logs/skott.log`, `.kvist/logs/galla.log`
  - Session and transcript paths depend on the host; Krona keeps tab layout in memory.
  - Transcripts: `.kvist/transcripts/segment-*.md` (Blad-formatted Markdown records)
- **Standalone Scope:** When launched outside a managed project root, `skott` strictly
  routes state to XDG Base Directories and never creates a `.kvist/` folder:
  - Logs & Ephemeral State: `$XDG_STATE_HOME/kvist/logs/` and `$XDG_STATE_HOME/kvist/sessions/`
  - Command History & Transcripts: `$XDG_DATA_HOME/kvist/history.json` and `$XDG_DATA_HOME/kvist/transcripts/`
  - Syntax & Toolchain Caches: `$XDG_CACHE_HOME/kvist/`

## Krona Workspace Mode

Bare interactive `kvist` embeds Skott's restricted Krona mode. Standalone
`skott` remains an independent agent workspace and headless runner.

- **`F1` (Project Workspace):** Permanent project conversation guided by the `navigator`
  role. Inspects project files and state, runs requested public Kvist
  commands via Maerg, and explains their observed outcomes.
- **`F2` (Bark):** Permanent command shell. `kvist bark` starts here
  without a model; choose `F1` and press Enter to activate the navigator.
- **`F3`–`F11` (Dynamic Embedded Tabs):** Skott sessions and Blad
  documents share a frame and activity row. Use `F12` to find any tab or
  open a local document without inference. Retained views control no worker.
- **Non-Blocking Composer:** Krona's composer requires a verified native agent.
  The composer sends free text; keyboard controls remain available while
  the navigator is working.
- **Agent detail:** The navigator trace and Bark-supervised runs have
  separate Skott views. Inspect reasoning, tools, and metrics there.
  In a read-only Skott view, `v` and `o` cycle thinking and tool visibility.
  Native policy governs interaction; use `Ctrl+K` for a separate free-form
  session. Bark shows exact command results, not agent internals.
- **Operator control:** The host can apply an existing exact decision plan.
  `Ctrl+B` focuses the native Bark shell without cancelling a navigator
  turn. An admitted batch runs after the proposing invocation exits, and a
  fresh invocation interprets the bound result. Native prompts belong to the
  operator, including any exclusive terminal operation.

Krona's private XDG bookmark retains only a document or observer selector.
Owned reproduction sessions, native live run controls and Forma effect
panels are [planned](../docs/proposals/skott-kvist-mcp.md).

## Offline Dependencies and Sandboxing

In sandboxed tasks (assigned to the `developer` role), Galla denies host network access.
All builds, tests, and tool commands resolve against read-only mounts:

- Host Cargo cache (`$CARGO_HOME` or `~/.cargo`) data roots are mounted read-only at
  `/rust/cargo-registry` and `/rust/cargo-git`.
- Private Cargo administration and lock files reside in sandbox scratch `/tmp/cargo-home`.
- Compiler build artifacts target `/workspace/target`, surviving across task steps.
- `skott --vendor` provisions missing dependencies on the host prior to sandboxed runs:
  `--check` verifies catalogue presence without network access; `--offline` restricts
  resolution strictly to existing cache entries.

## Prompt Steering and Task Control

Submitting a prompt while a task is running delivers non-destructive **steering guidance**
rather than aborting or replacing the task:

- The running objective, conversation context, completed filesystem mutations, and
  tool observations are preserved.
- Guidance is delivered to the agent at the next safe boundary (interrupting reasoning or
  retry waits, but allowing active tool execution to finish cleanly).
- Completed effects are never rolled back; stale pending tool calls receive paired
  cancellation markers before the new guidance is ingested.

## Headless Execution and Independent Review

`skott --headless "..."` executes unattended tasks for scripts, CI pipelines, and Bark
dispatches:

- Emits NDJSON stream (`--json`) containing sequence-tagged lifecycle, tool execution,
  and progress events.
- An optional automated post-run review phase runs under the `security-reviewer` role:
  after an implementation finishes, a completely fresh session assesses code correctness,
  test coverage, contract adherence, and safety using the sandbox, returning an advisory
  structured report without mutating the implementation transcript.

## Live Inspection and Private Controls

Tasks record live journals (`*.events.jsonl`) that can be monitored without owning the run:

```bash
# Attach read-only Blad viewer to a live run
skott --attach /path/to/run.events.jsonl --follow

# Attach with private local control socket
skott --attach /path/to/run.events.jsonl --control /path/to/control.sock --guide "Run clippy first"
skott --attach /path/to/run.events.jsonl --control /path/to/control.sock --cancel-run
```

Closing the inspection viewer detaches cleanly without aborting the executing task.

## Sandboxed External Agents (ACP)

`skott` runs external agent engines (including GitHub Copilot CLI and Gemini) within
Galla Bubblewrap sandboxes via the Agent Client Protocol (ACP):

- The agent CLI, local subprocesses, and built-in tools execute inside the sandbox.
- Inference passes through a run-private, loopback-bound relay broker allowing only
  `POST /v1/chat/completions` to the approved provider endpoint or local socket.
- Workspace write authority is strictly bounded to the configured workspace root;
  credential stores, Docker sockets, and host tokens are never exposed.

## Theming

UI styling is powered by CSS Color Module Level 4 TOML themes located in `/etc/kvist/themes/`
or `$XDG_CONFIG_HOME/kvist/themes/`. Themes provide consistent palette styling across
Krona, Blad, and Bark. Active themes can be changed on the fly (`Ctrl+S` or `--theme`)
without restarting the workspace.

## Agent Tools

Native tools execute deterministically inside the sandbox:

- `shell`: Executes commands in bash, advertising only verified toolchains (`python`, `rust`, `javascript`, `go`, `c`).
- `read_file`: Bounded, paginated byte-offset reads.
- `write_file`: Atomic, whole-file writes confined to `/workspace`.
- `list_dir`, `find_files`, `search_files`: Bounded, deterministically sorted directory and text search.
- `edit_file`, `append_file`, `apply_patch`: Precise preimage-checked file mutations with optional SHA-256 validation.

All mutations preserve unrelated bytes, file permissions, and newline conventions, failing
cleanly if preimage content does not match.
