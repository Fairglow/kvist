<!-- kvist-design-version: 1 -->

# Skott — Design

`skott` realizes the interactive conversational workspace engine for Krona (`kvist`), the
execution runner for Bark (`kvist shell`), an autonomous CLI agent shell, and the embedded
Blad presentation layer.

## Architectural Component Overview

```text
┌────────────────────────────────────────────────────────────────────────┐
│                        KRONA WORKSPACE / TUI                           │
│  ┌───────────────────────┬──────────────────────────────────────────┐  │
│  │ Slot F1 (Navigator)   │ Slots F2–F11 (Blad Viewers / Observers)  │  │
│  └───────────────────────┴──────────────────────────────────────────┘  │
│  ┌──────────────────────────────────────────────────────────────────┐  │
│  │ Non-Blocking Prompt Composer & Thinking Display Modes            │  │
│  └──────────────────────────────────────────────────────────────────┘  │
└───────────────────────────────────┬────────────────────────────────────┘
                                    │
                                    v
┌────────────────────────────────────────────────────────────────────────┐
│                          SKOTT CORE ENGINE                             │
│  ┌───────────────────────┬──────────────────────────────────────────┐  │
│  │ 5-File XDG Config     │ Scope-Aware Runtime State Router         │  │
│  │ Resolution Hierarchy  │ (Project .kvist/ vs Standalone XDG Dirs) │  │
│  ├───────────────────────┼──────────────────────────────────────────┤  │
│  │ Steering Mailbox &    │ Role Engine (navigator, developer,       │  │
│  │ Non-Destructive Queue │ architect, security-reviewer)            │  │
│  ├───────────────────────┼──────────────────────────────────────────┤  │
│  │ Sovra Decision Bridge │ Forma Proposal Delivery Bridge           │  │
│  └───────────────────────┴──────────────────────────────────────────┘  │
└───────────────────┬───────────────────────────────┬────────────────────┘
                    │                               │
                    v                               v
┌───────────────────────────────────────┐ ┌──────────────────────────────┐
│        SAV RUNTIME & PROVIDERS        │ │      GALLA RUNNER & BWRAP    │
│  - Endpoint multiplexing              │ │  - Bubblewrap namespace jail │
│  - Streaming inference parser         │ │  - Live native Cargo mounts  │
│  - ACP external agent relay           │ │  - Writable /workspace bound │
│  - Resilience & compaction loops      │ │  - Network isolation        │
└───────────────────────────────────────┘ └──────────────────────────────┘
```

## Krona Multi-Tab Workspace Realization

Krona operates a concurrent, slot-based UI model spanning slots `F1` through `F11`:

- **Slot Orchestration:**
  - `F1` maintains an active, unclosable session bound to `<project>/.kvist/sessions/session.json`.
    It executes under the `navigator` role, presenting repository-wide status, managing
    open blockers, and preparing decision contexts.
  - Slots `F2`–`F11` instantiate dynamic tabs backed by independent state machines:
    embedded Blad document viewers, active task execution observers, live reproduction
    sandboxes, or isolated sub-agent sessions.
- **Concurrent Event Loop:**
  The TUI event loop decouples terminal keyboard input from agent execution. User input in
  the prompt composer is captured non-blockingly while background model streaming or Galla
  sandboxed execution continues.
- **Thinking Visibility Modes:**
  The thinking presenter tracks `<think>` blocks emitted by reasoning models. Depending on
  the active configuration (`auto-compact`, `collapsed`, `expanded`, or `hidden`), the widget
  calculates layout geometry dynamically without redrawing unchanged transcript lines.
- **Confirmation Panel Realization:**
  When Sovra stages an `ActionDescriptor` or Forma presents a delivery slice, the composer
  transitions to an explicit modal confirmation panel displaying structured diffs and task
  queues, requiring interactive confirmation before tool execution resumes.

## Bark Integration & Headless Automation Realization

For automated pipelines and scripted dispatches via Bark (`kvist shell`):

- **Headless Runtime:** Bypasses Ratatui initialization and terminal raw mode. Subscribes
  directly to Sav's event bus.
- **NDJSON Event Pipeline:**
  Translates agent turns, tool dispatches, execution outputs, and Sovra decision pauses
  into version-one NDJSON lines written to stdout.
- **Exit Code Routing:**
  Maps internal termination states directly to deterministic process exit codes:
  `0` for completed runs, `1` for configuration/operational errors, `2` for policy failures,
  and `3` for decision pauses yielded to Sovra.

## Sovra Decision & Forma Proposal Bridges

- **Sovra Decision Engine Realization:**
  When an agent hits an ambiguity or execution conflict, the task loop suspends:
  1. Serializes current execution state and context.
  2. Dispatches a decision pause to Sovra (`sovra.engine/v1`).
  3. Sovra evaluates options and stages a frozen `ActionDescriptor`.
  4. Upon operator confirmation via Krona or Bark, the descriptor is applied to project
     queues, and the task resumes inside the sandbox without discarding previous mutations.
- **Forma Proposal Delivery Realization:**
  When executing architectural modifications governed by `.kvist/proposals/`:
  1. Ingests delivery slices materialized by `forma.lifecycle/v1`.
  2. Confines agent mutations to the explicit requirement diffs and task operations
     specified in the slice.

## Blad Polyglot Terminal Presentation Pipeline

All visual rendering is handled by Blad (`kvist-blad`):

- **Markdown Parser & Terminal Styler:**
  Uses `pulldown-cmark` event streams mapped into styled terminal spans. Code blocks,
  blockquotes, tables, and lists are formatted with exact line wrapping based on active
  terminal width.
- **Syntax Highlighting:**
  Syntax parsing is executed by `syntect` using cached binary syntax sets located in
  `$XDG_CACHE_HOME/kvist/syntax/`.
- **Diff Presentation:**
  Unified diffs are parsed into structured hunk models, rendering added, removed, and
  context lines with syntax-aware palette highlights.
- **Tool Inspection Views:**
  Tool calls are presented with formatted JSON parameters, separated stdout and stderr
  panels, and deterministic CLI equivalency headers (`kvist.*`, `sovra.*`, `forma.*`)
  displaying the exact command-line invocation.
- **No-Scrollbar Realization:**
  Transcripts and document views strictly avoid vertical scrollbar columns. Viewport
  offsets and scroll percentages are communicated via minimal header or footer indicators,
  ensuring clean terminal text selection buffers.

## 5-File XDG Configuration Hierarchy Realization

Configuration is evaluated through a layered cascade engine:

```text
/etc/kvist/providers.toml  ──┐
                             ├──> System Providers & Profiles
$XDG_CONFIG_DIRS/kvist/    ──┘
                             │
$XDG_CONFIG_HOME/kvist/providers.toml ──> User Providers & Profiles (Overrides system)
                             │
/etc/kvist/config.toml     ──┐
                             ├──> System UI & Role Preferences
$XDG_CONFIG_DIRS/kvist/    ──┘
                             │
$XDG_CONFIG_HOME/kvist/config.toml ──> User UI & Role Preferences
                             │
<project>/kvist.toml       ──> Project Team Contract
                             │
<project>/.kvist/config.toml ──> Developer Private Overrides (Gitignored)
                             │
CLI Arguments & Env Vars   ──> Highest Precedence
```

- **Provider Decoupling:** Model endpoints, API keys, context limits, and profiles are
  defined in `providers.toml`, completely separated from repository contracts.
- **Multi-User Sharing:** Systems with shared inference servers host `/etc/kvist/providers.toml`,
  allowing zero-configuration usage for all local users.
- **Theme Engine:** Themes located in `/etc/kvist/themes/` or `$XDG_CONFIG_HOME/kvist/themes/`
  are parsed using CSS Color Module Level 4 specifications and applied uniformly across
  Krona, Blad, and Bark.

## Scope-Aware Runtime State Realization

The runtime state engine inspects the current execution path to enforce zero pollution:

```text
               Path Lookup: Ancestor containing kvist.toml?
                                    │
                    ┌───────────────┴───────────────┐
                   YES                              NO
                    │                               │
                    v                               v
         Project Workspace Scope             Standalone Scope
        (<project_root>/.kvist/)             (XDG Directories)
```

1. **Project Workspace Scope:**
   - Logs: `<project>/.kvist/logs/<component>.log`
   - Sessions: `<project>/.kvist/sessions/session.json` (tab state, active slots, observer PIDs)
   - Transcripts: `<project>/.kvist/transcripts/segment-*.md`
2. **Standalone Scope:**
   - `.kvist/` directory creation is strictly prohibited.
   - Logs: `$XDG_STATE_HOME/kvist/logs/`
   - Sessions: `$XDG_STATE_HOME/kvist/sessions/`
   - Transcripts & History: `$XDG_DATA_HOME/kvist/`
   - Toolchains & Syntaxes: `$XDG_CACHE_HOME/kvist/`

## Role Enforcement Realization

`skott` constrains model contexts and tool execution based on the active role:

- `navigator`: Context includes repository topology, open blocker summaries, and task
  queues. Tool grants are restricted to read-only inspection and decision preparation.
- `developer`: Context includes implementation requirements and target source trees.
  Executes inside Galla Bubblewrap sandboxes with native dependency caches and writable
  workspace permissions.
- `architect`: Context includes Forma proposals, design specifications, and architecture
  rules. Focuses on contract specifications and structural design.
- `security-reviewer`: Instantiated in a fresh, independent session. Context includes
  only the task prompt, final implementation changes, and security rubrics. Analyzes
  diffs and executes sandboxed test suites without write authority over project artifacts.

## Galla Bubblewrap Sandbox & Native Cargo Cache Realization

The sandbox runner enforces hermetic isolation for task execution:

- **Host Cache Mounting:**
  The host Cargo cache (`$CARGO_HOME` or `~/.cargo`) is located via `dependencies::rust::cache`.
  The registry and Git roots are mounted read-only at `/rust/cargo-registry` and
  `/rust/cargo-git`. Host administrative files and credentials are never exposed.
- **Private Administrative Scratch:**
  A private, sandbox-confined Cargo home is instantiated in temporary memory at
  `/tmp/cargo-home`. Links point to the read-only registry and Git data mounts.
- **Compilation Workspace:**
  Compiler output is directed to `/workspace/target`, preserving build artifacts between
  tool steps within the task.
- **Network Isolation:**
  The sandbox creates a private network namespace with only a loopback device, preventing
  unauthorized network egress during implementation runs.

## Live Workspace Realization

Native file operations operate with bounded working memory:

- File reads and searches use paginated byte buffers without buffering entire files in memory.
- File mutations write through temporary files created in the same filesystem directory as the
  target file, performing atomic rename operations to prevent partial file writes.
- Exact pre-image validation and optional `expected_sha256` digest checks ensure concurrent
  modifications are detected and rejected cleanly.

## Prompt Steering Realization

The prompt composer connects to an asynchronous steering mailbox:

- Submitting a prompt while a task is running does not cancel the task.
- The input is queued as a non-destructive steering message.
- At the next safe interruption point (e.g. during reasoning emission or between tool calls),
  the runner injects the steering message into the active conversation context.
- Pending or queued tool calls that were superseded receive paired cancellation markers,
  ensuring execution remains strictly aligned with user guidance.

## Context Compaction and Resilience Realization

- **Sliding Compaction:**
  When token utilization reaches 75% of configured context capacity, older tool call and
  response pairs are summarized into structured milestone records. Human instructions,
  active goals, and system instructions are preserved intact.
- **Repetition Recovery:**
  Monitors tool execution loops and cyclic responses, applying heuristic intervention
  and backoff before resource exhaustion occurs.

## Sandboxed ACP External Agent Session Realization

For external coding agents (Copilot CLI, Gemini):

- The external binary is executed inside a Galla Bubblewrap container.
- An internal loopback relay intercepts model traffic on a private unix socket or loopback
  port, validating requests and enforcing `POST /v1/chat/completions` routing.
- Host credentials, environment secrets, and raw network sockets are completely withheld
  from the child process.
