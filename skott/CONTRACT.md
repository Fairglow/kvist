<!-- kvist-contract-version: 1 -->

# Skott — Contract

`skott` exposes the interactive conversational workspace engine for Krona (`kvist`), the
deterministic execution runner for Bark (`kvist shell`), an autonomous CLI agent shell, and
an embeddable terminal rendering component.

## Krona Workspace Surface Contract

When operating in Krona workspace mode (`kvist` or `skott --krona`), the runner manages a
multi-tab workspace across function keys `F1` through `F11`:

- **Tab Slots:**
  - `F1` (**Project Workspace**): Permanent conversation slot driven by the `navigator`
    role. Unclosable and bound to `<project>/.kvist/sessions/session.json`.
  - `F2`–`F11` (**Dynamic Contextual Slots**): Ephemeral tabs allocated for Blad document
    viewing, background Galla execution observers, reproduction sandboxes, or sub-agent runs.
- **Embeddable Viewport Contract:** The interactive renderer accepts an external viewport
  and cursor ownership flag. Embedders can host the standalone transcript, status line,
  menus, and multiline prompt without acquiring full terminal ownership or running a
  secondary event loop.
- **Thinking Visibility:** Supports four view modes: `auto-compact` (collapses completed
  reasoning blocks), `collapsed` (hides reasoning bodies behind a toggle header),
  `expanded` (displays full reasoning traces), and `hidden` (suppresses reasoning output).
- **Confirmation Panel:** Staged action descriptors from Sovra and delivery slices from
  Forma display typed descriptors with diff previews, requiring human approval before dispatch.

## Bark Integration Contract

For headless automation and model-independent execution via Bark (`kvist shell`):

- **CLI Grammar:**
  ```text
  skott --headless "<prompt>" [--json] [--role <role>] [--cwd <path>]
  ```
- **Exit Codes:**
  - `0`: Task completed successfully.
  - `1`: Operational error (configuration, provider unreachable, sandbox preflight failure).
  - `2`: Task failed or aborted by policy.
  - `3`: Decision paused (handed off to Sovra).
- **NDJSON Stream Schema (`--json`):**
  Emits line-delimited JSON events tagged with monotonic integer `seq` and ISO-8601 timestamps:
  - `{"type": "run_started", "seq": 1, "run_id": "...", "role": "developer"}`
  - `{"type": "turn_started", "seq": 2, "turn": 1}`
  - `{"type": "tool_call", "seq": 3, "tool": "read_file", "params": {...}}`
  - `{"type": "tool_result", "seq": 4, "tool": "read_file", "output": "...", "is_error": false}`
  - `{"type": "decision_paused", "seq": 5, "decision_id": "...", "descriptor": {...}}`
  - `{"type": "run_completed", "seq": 6, "status": "completed", "final_answer": "..."}`

## Sovra and Forma Interaction Contract

- **Decision Engine Interface (Sovra):**
  When execution pauses on ambiguity, the runner yields control to `sovra.engine/v1`:
  - Serializes current execution checkpoint, tool observations, and pending options.
  - Waits for a confirmed `ActionDescriptor`.
  - Applies descriptor mutations deterministically, updating project queues and resuming
    task execution in the sandbox.
- **Proposal Lifecycle Interface (Forma):**
  When applying changes governed by `.kvist/proposals/` (`forma.lifecycle/v1`):
  - Ingests delivery slices specifying targeted artifact modifications (`REQUIREMENTS.md`,
    `CONTRACT.md`, `DESIGN.md`) and task updates in `TODOS.yaml`.
  - Executes task steps strictly within the approved slice boundaries.

## Blad Polyglot Terminal Presentation Contract

All terminal viewing and document presentation is mediated through Blad (`kvist-blad`):

- **Markdown Rendering:** Full CommonMark compliance, formatted tables, styled blockquotes,
  and task lists.
- **Syntax Highlighting:** Performed by `syntect` using syntaxes cached under
  `$XDG_CACHE_HOME/kvist/syntax/`.
- **Diff Presentation:** Unified diffs rendered with addition, deletion, and hunk context styling.
- **Tool Call Inspections:** Tool invocations display highlighted JSON parameter blocks,
  isolated stdout and stderr streams, and deterministic CLI equivalency headers
  (`kvist.*`, `sovra.*`, `forma.*`) indicating exact terminal command equivalents.
- **No-Scrollbar Policy:** Terminal transcripts and document views omit vertical
  scrollbars, ensuring clean copy-paste buffers and terminal selection regions.

## Configuration Contract: 5-File XDG Hierarchy

Configuration is partitioned across five strict tiers:

```text
/etc/kvist/providers.toml OR $XDG_CONFIG_HOME/kvist/providers.toml  (Providers & Profiles)
/etc/kvist/config.toml    OR $XDG_CONFIG_HOME/kvist/config.toml     (Global UI & Roles)
<project>/kvist.toml                                                (Committed Contract)
<project>/.kvist/config.toml                                        (Private Overrides)
/etc/kvist/themes/*.toml  OR $XDG_CONFIG_HOME/kvist/themes/*.toml   (Color Themes)
```

### Precedence Resolution

```text
CLI Flags > Environment Variables > .kvist/config.toml > kvist.toml > User XDG > System /etc > Built-in
```

### File Schemas

#### 1. `providers.toml`

```toml
[providers.local]
type = "llama-server"
base_url = "http://127.0.0.1:8080/v1"
api_key = "not-required"

[profiles.developer]
provider = "local"
model = "deepseek-coder"
context_limit = 32768
temperature = 0.0

[profiles.navigator]
provider = "local"
model = "deepseek-coder"
context_limit = 16384
temperature = 0.2
```

#### 2. `config.toml`

```toml
theme = "nord"
thinking_mode = "auto-compact"
no_scrollbar = true

[roles]
default_workspace_role = "navigator"
default_task_role = "developer"
```

#### 3. `kvist.toml`

```toml
[project]
name = "kvist"
version = "0.3.0"
component_root = "."

[roles]
navigator = "navigator"
developer = "developer"
architect = "architect"
security_reviewer = "security-reviewer"

[sandbox]
allow_network = false
additional_read_mounts = []
```

#### 4. `.kvist/config.toml`

```toml
# Private developer overrides; not committed
default_profile = "developer"
```

#### 5. `themes/<name>.toml`

```toml
[meta]
name = "nord"

[palette]
background = "oklch(0.18 0.02 240)"
foreground = "oklch(0.92 0.01 240)"
accent = "oklch(0.75 0.14 220)"
error = "oklch(0.65 0.20 25)"
warning = "oklch(0.80 0.16 85)"
success = "oklch(0.78 0.15 145)"
```

## Runtime State Routing Contract

Execution state routes strictly by context:

- **Managed Project Scope:** Active when execution begins within a path containing a
  discoverable `kvist.toml`:
  - Logs: `<project>/.kvist/logs/<component>.log`
  - Sessions: `<project>/.kvist/sessions/session.json`
  - Transcripts: `<project>/.kvist/transcripts/segment-*.md`
  - Locks: `<project>/.kvist/sessions/locks/run.lock`
- **Standalone Scope:** Active when no project contract is discovered.
  `.kvist/` is **never** created. State routes to:
  - Logs & Ephemeral State: `$XDG_STATE_HOME/kvist/`
  - History & Transcripts: `$XDG_DATA_HOME/kvist/`
  - Syntax & Toolchain Caches: `$XDG_CACHE_HOME/kvist/`

## Roles Contract

Execution authority is partitioned across four discrete roles:

| Role                | Primary Surface                  | Permissions & Constraints                                                                                                                             |
| :------------------ | :------------------------------- | :---------------------------------------------------------------------------------------------------------------------------------------------------- |
| `navigator`         | Krona Workspace (`F1`)           | Read-only inspection of project structure, task queues, and blocker triaging; prepares decision contexts for Sovra. No direct filesystem mutations.   |
| `developer`         | Sandbox Runner (`F2`–`F11`, CLI) | Sandboxed implementation inside Galla Bubblewrap. Network denied, write access confined to `/workspace`, offline native dependency caches.            |
| `architect`         | Forma Engine & Docs              | Authoring and updating `.kvist/proposals/`, specifying component contracts, requirements, and design documents.                                       |
| `security-reviewer` | Independent Reviewer             | Sandboxed verification running post-implementation in fresh sessions. Read-only code audits, sandboxed test execution, structured advisory reporting. |

## Native Cargo Cache & Offline Dependencies Contract

Rust execution within Galla sandboxes mounts host dependencies:

- Host Cargo cache (`$CARGO_HOME` or `~/.cargo`) registry and Git data are mounted read-only at:
  - `/rust/cargo-registry`
  - `/rust/cargo-git`
- Private Cargo administration (`config.toml`, `.crates.toml`, lock files) is placed in
  sandbox scratch `/tmp/cargo-home`.
- Compiler outputs are written to `/workspace/target`.
- Host configuration, credentials, and cache administration are never mounted.
- `--vendor` provisions dependencies on the host:
  - `--check`: Verifies catalogue presence without network access or compilation.
  - `--offline`: Constrains Cargo to cached material only.

## Agent Tool Interface Contract

Native tools exposed to the agent model:

```json
[
  {
    "name": "shell",
    "description": "Execute a shell command inside the sandbox bash environment",
    "parameters": {
      "type": "object",
      "properties": {
        "command": { "type": "string" }
      },
      "required": ["command"]
    }
  },
  {
    "name": "read_file",
    "description": "Read bounded byte range from a file",
    "parameters": {
      "type": "object",
      "properties": {
        "path": { "type": "string" },
        "offset": { "type": "integer", "default": 0 },
        "limit": { "type": "integer", "default": 65536 }
      },
      "required": ["path"]
    }
  },
  {
    "name": "write_file",
    "description": "Atomically write entire content to a file in /workspace",
    "parameters": {
      "type": "object",
      "properties": {
        "path": { "type": "string" },
        "content": { "type": "string" }
      },
      "required": ["path", "content"]
    }
  },
  {
    "name": "list_dir",
    "description": "List directory entries with sorting and pagination",
    "parameters": {
      "type": "object",
      "properties": {
        "path": { "type": "string" },
        "offset": { "type": "integer", "default": 0 },
        "limit": { "type": "integer", "default": 100 }
      },
      "required": ["path"]
    }
  },
  {
    "name": "edit_file",
    "description": "Replace a unique text block with optional preimage verification",
    "parameters": {
      "type": "object",
      "properties": {
        "path": { "type": "string" },
        "old_string": { "type": "string" },
        "new_string": { "type": "string" },
        "expected_sha256": { "type": "string" }
      },
      "required": ["path", "old_string", "new_string"]
    }
  },
  {
    "name": "apply_patch",
    "description": "Apply a unified diff patch to a workspace file",
    "parameters": {
      "type": "object",
      "properties": {
        "path": { "type": "string" },
        "patch": { "type": "string" }
      },
      "required": ["path", "patch"]
    }
  }
]
```

## External Agent (ACP) Session Contract

When running an external agent engine (e.g. Copilot CLI or Gemini):

- The agent process runs entirely inside a Galla Bubblewrap container.
- An ephemeral loopback-bound HTTP relay is bound to a unix domain socket or high port.
- The relay enforces:
  - Whitelisted endpoint: `POST /v1/chat/completions` only.
  - No passthrough of host auth headers, tokens, or environment credentials.
  - Tool invocations by external agents are routed through the sandbox tool runner.

## Independent Review Contract

When `--review` is requested on headless runs:

- Executes after the implementation run finishes with `completed`.
- Runs under the `security-reviewer` role in a fresh, isolated session context.
- System prompt enforces assessment against correctness, test quality, contract
  adherence, and security rubrics.
- Produces a structured JSON review summary accompanied by Markdown assessment.
