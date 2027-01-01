# maerg — Kvist Core Engine, Krona TUI, and Bark Shell

`maerg` is the root component and core workflow engine of Kvist. It builds the
`kvist` executable (`kvist-maerg` package) — the unified entry point containing
the **Krona** conversational workspace TUI, the **Bark** deterministic CLI
shell, the **Sovra** decision engine, and the **Forma** proposal lifecycle
subsystem.

`maerg` orchestrates project initialization, component intent validation,
bounded discovery, durable task queues, sandbox enforcement via `galla`,
context selection, and execution evidence. It integrates **Blad** for polyglot
terminal viewing and manages the 5-file XDG configuration hierarchy and
scope-aware runtime state routing.

The authoritative command specifications live in [`CONTRACT.md`](CONTRACT.md);
component requirements, architecture realization, and internal design are in
[`REQUIREMENTS.md`](REQUIREMENTS.md) and [`DESIGN.md`](DESIGN.md).

---

## Architectural Systems

```
+--------------------------------------------------------------------------+
|                                kvist                                     |
|                                                                          |
|  +----------------------------------+  +-------------------------------+  |
|  |       Krona (`kvist`)            |  |      Bark (`kvist bark`)      |  |
|  | Multi-tab Conversational TUI     |  | Deterministic CLI Shell       |  |
|  | - Navigator role interaction     |  | - Direct non-conversational   |  |
|  | - Multi-tab task supervision     |  | - Dynamic Tab completion      |  |
|  | - Blad embedded inspection       |  | - Stable text / JSON output   |  |
|  +----------------------------------+  +-------------------------------+  |
|                     |                                 |                  |
|                     +----------------+----------------+                  |
|                                      |                                   |
|  +--------------------------------------------------------------------+  |
|  |                        Core Subsystems                             |  |
|  |                                                                    |  |
|  |  +-----------------------------+  +-----------------------------+  |  |
|  |  |            Sovra            |  |            Forma            |  |  |
|  |  | Decision Engine Subsystem   |  | Proposal Lifecycle Subsystem|  |  |
|  |  | - Paused tasks (`awaiting`) |  | - RFC proposals in          |  |  |
|  |  | - Revision-locked choices   |  |   `.kvist/proposals/`       |  |  |
|  |  | - Deterministic scheduling  |  | - Architectural changes     |  |  |
|  |  +-----------------------------+  +-----------------------------+  |  |
|  |                                                                    |  |
|  |  +--------------------------------------------------------------+  |  |
|  |  |                            Blad                              |  |  |
|  |  | Polyglot Terminal Viewer (Markdown, Code Syntect, Diffs,     |  |  |
|  |  | Tool Inspection, No Vertical Scrollbar)                     |  |  |
|  |  +--------------------------------------------------------------+  |  |
|  +--------------------------------------------------------------------+  |
|                                      |                                   |
|  +-----------------------------------+--------------------------------+  |
|  | Configuration & State Management                                   |  |
|  | - 5-File XDG Hierarchy (providers, config, kvist, local, themes)   |  |
|  | - Scope-Aware Runtime Routing (Project bounds vs XDG Base Dirs)    |  |
|  | - Bounded Roles (navigator, developer, architect, security-reviewer)|  |
|  +--------------------------------------------------------------------+  |
+--------------------------------------------------------------------------+
```

### 1. Krona (`kvist`)

Bare interactive `kvist` opens Krona after verifying a configured local
agent, reusing a uniquely matched loaded model when no binding takes
precedence. Ask Krona to inspect files or to perform a Kvist operation.
An explicit request authorizes the needed Kvist actions, without repeated
approval, manually copying hashes, or bypassing Maerg's safeguards. A
navigator invocation ends before Bark runs the admitted commands. `Ctrl+B`
shows command origin, scope, native prompts and exact results (YAML by
default); Skott shows agent detail and `F1` shows the request and outcome.
`F12` finds views or opens a scoped document. Tab changes do not run work.

### 2. Bark (`kvist bark`)

Bark is the deterministic shell started by `kvist bark` (alias `kvist shell`)
or by `Ctrl+B` from Krona.
Direct subcommands such as `kvist status` share Maerg's command implementation
without opening a shell. Together these interfaces provide:

- Scriptable, non-conversational command execution with zero model dependencies.
- Reedline-based interactive shell with dynamic Tab completion for commands,
  components, task IDs, and Sovra decision numbers.
- Structured output modes: compact single-line JSON by default
  (NDJSON-shaped), `--format yaml` (indented, lossless, still
  machine-parseable), or `--format markdown`/`md` (tables and
  Mermaid, for humans) — one canonical value per command, rendered
  in exactly one format.
- High-throughput headless automation for CI/CD pipelines.

### 3. Sovra (Decision Engine Subsystem)

Sovra manages tasks paused in `awaiting-decision`. When an agent encounters an
ambiguity or blocker:

- Sovra detects the paused task and generates structured, comparative action
  options (`kvist decision <DIR> options`).
- Follow-up deliberation is captured via `kvist decision <DIR> discuss <MSG>`.
- Revision-locked action plans are staged via `kvist decision <DIR> plan`.
- Deterministic, numbered choices (`kvist decision <DIR> do <N>`) allow the
  human operator to authorize exact changes without manual hash copying.
- Enforces strict deterministic scheduling across dependent tasks.

### 4. Forma (Proposal Lifecycle Subsystem)

Forma governs architectural and public-contract modifications via
`.kvist/proposals/`. Under Forma:

- Any material change to system topology, public interfaces, or component
  boundaries requires an RFC proposal (`RFC-XXXX-<slug>.md`).
- Proposals transition through strict lifecycle states: `draft` -> `review`
  -> `accepted` (or `rejected` / `superseded`).
- Multi-role advisory reviews (`architect`, `security-reviewer`) are recorded
  directly in proposal frontmatter.
- Human acceptance is mandatory before any corresponding component intent
  document or TODO queue can be modified.

### 5. Blad (Polyglot Terminal Viewer)

Blad is the extended terminal viewer embedded throughout Krona and Bark, also
callable standalone via `kvist view` or `blad`. Blad renders:

- Markdown documents with inline styling, tables, blockquotes, and headings.
- Source code with Syntect-powered syntax highlighting across dozens of languages.
- Colorized unified diffs with added/removed line annotations.
- Structured tool parameter and result payloads.
- Clean terminal presentation with no vertical scrollbar, utilizing responsive
  soft-wrapping and clean proportional pagination.

---

## Configuration Hierarchy (5 Files)

Kvist enforces a strict, 5-file XDG-compliant configuration hierarchy:

| File                     | Location                                                               | Scope & Purpose                                                                                              | Tracked in VCS             |
| :----------------------- | :--------------------------------------------------------------------- | :----------------------------------------------------------------------------------------------------------- | :------------------------- |
| **`providers.toml`**     | `/etc/kvist/providers.toml` or `$XDG_CONFIG_HOME/kvist/providers.toml` | Provider endpoints, credentials, model definitions, and backend profiles. Decoupled from projects.           | **No** (Never commit)      |
| **`config.toml`**        | `/etc/kvist/config.toml` or `$XDG_CONFIG_HOME/kvist/config.toml`       | User-level preferences, editor choices, keybindings, and default fallback roles.                             | **No** (Per-user/system)   |
| **`kvist.toml`**         | `<project>/kvist.toml`                                                 | Project-root configuration binding abstract roles to provider profiles, sandbox settings, and test policies. | **Yes** (Committed)        |
| **`.kvist/config.toml`** | `<project>/.kvist/config.toml`                                         | Project-local developer overrides for roles or local endpoints.                                              | **No** (Gitignored)        |
| **`themes/<name>.toml`** | `/etc/kvist/themes/` or `$XDG_CONFIG_HOME/kvist/themes/`               | Color palettes and UI styling tokens shared across Krona, Bark, and Blad.                                    | **Optional** (User/system) |

Providers are decoupled from projects. Shared provider profiles in
`/etc/kvist/providers.toml` serve multi-user workstations, while personal
profiles reside in `$XDG_CONFIG_HOME/kvist/providers.toml`. Projects bind to
abstract profile names without embedding API secrets or host-specific URLs.

### Install the sandbox runner

Build `galla` with `cargo build --locked --release -p kvist-galla --bin galla`.
Install the binary outside the checkout at the absolute path configured in
`kvist.toml`, for example:

```toml
[sandbox]
# Operator-selected absolute path outside the checkout; never a system-wide
# /usr/local/bin location. The user-specific Kvist installation is the default.
runner = "/home/stefan/.kvist/bin/galla"
```

Maerg validates the installed runner's identity and uses descriptor-bound Linux
execution to prevent a path substitution between validation and launch.

---

## Runtime State Routing

Runtime state uses scope-aware storage routing:

- **Project Bounds**: When operating within a project workspace (resolved by the
  nearest `kvist.toml`), all runtime artifacts route strictly to:
  - `<project>/.kvist/logs/`: Redacted execution and agent interaction logs.
  - `<project>/.kvist/sessions/`: Active Krona and Bark session state files.
  - `<project>/.kvist/transcripts/`: Block-aligned Markdown session transcripts.
- **Standalone Runs**: When `kvist` or `blad` runs outside any project boundary
  (e.g., ad-hoc prompt execution, global viewing, or isolated tool checks), state
  routes strictly to standard XDG Base Directories:
  - `$XDG_STATE_HOME/kvist/` (fallback `~/.local/state/kvist/`): Runtime logs and lockfiles.
  - `$XDG_DATA_HOME/kvist/` (fallback `~/.local/share/kvist/`): Session metadata and shell history.
  - `$XDG_CACHE_HOME/kvist/` (fallback `~/.cache/kvist/`): Toolchain manifests and Syntect syntax caches.

Standalone commands never create `.kvist/` directories in arbitrary working directories.

---

## Bounded Roles

Model interactions are strictly governed by four explicit, bounded roles:

1. **`navigator`**: The front-end conversational guide within Krona. Assists the
   operator in navigating the project, exploring Sovra decision options, and
   shaping Forma proposals. Operates without write access to component source code.
2. **`developer`**: The implementation specialist. Operates inside network-denied
   Bubblewrap sandboxes via `galla`. Confined to writing within component `src/`
   and `tests/` directories, implementing tasks defined in `TODOS.yaml`.
3. **`architect`**: The system design analyst. Authors and critiques Forma
   proposals, evaluates cross-component contracts, decomposes features into
   component intent documents, and verifies architectural alignment.
4. **`security-reviewer`**: The security audit specialist. Conducts adversarial
   reviews of contracts, verifies isolation and dependency boundaries, inspects
   credentials handling, and audits policy approval manifests.

Each role is assigned a provider profile and optional reasoning effort in
`kvist.toml` (or overridden in `.kvist/config.toml`):

```toml
[agent.roles.navigator]
profile = "claude-sonnet"
thinking_effort = "medium"

[agent.roles.developer]
profile = "local-qwen-coder"
timeout_seconds = 7200
max_output_bytes = 16777216

[agent.roles.architect]
profile = "claude-opus"
thinking_effort = "high"

[agent.roles.security-reviewer]
profile = "claude-opus"
thinking_effort = "high"
```

---

## Building and Verification

`maerg` is a Rust 2024 package with MSRV **1.95**.

```bash
# Build the unified kvist executable
cargo build -p kvist-maerg --bin kvist

# Release build
cargo build --release -p kvist-maerg --bin kvist

# Run the test suite
cargo test -p kvist-maerg

# Run contract tests
cargo test --test kvist-contract
```

---

## Command Surface

Commands resolve their context from the working directory by walking upward to
the nearest `kvist.toml`.

| Command                                                                   | Subsystem | Description                                                                                                         |
| :------------------------------------------------------------------------ | :-------- | :------------------------------------------------------------------------------------------------------------------ |
| `kvist`                                                                   | **Krona** | Launch the multi-tab conversational workspace TUI.                                                                  |
| `kvist bark [DIR]`                                                        | **Bark**  | Launch the deterministic, interactive CLI shell.                                                                    |
| `kvist status [DIR]`                                                      | **Core**  | Display project and component lifecycle status (`text`, `json`, `overview`).                                        |
| `kvist init [DIR]`                                                        | **Core**  | Initialize deterministic project root artifacts (`VISION.md`, `ARCHITECTURE.md`, `ROOT_CONTRACT.md`, `kvist.toml`). |
| `kvist tree [DIR]`                                                        | **Core**  | Render the hierarchical component tree.                                                                             |
| `kvist doctor [DIR]`                                                      | **Core**  | Read-only inspection of repository artifacts and recovery guidance.                                                 |
| `kvist repair [DIR]`                                                      | **Core**  | Apply bounded, canonical deduplication and sorting to `TODOS.yaml`.                                                 |
| `kvist component new <DIR>`                                               | **Core**  | Scaffold compliant `REQUIREMENTS.md`, `CONTRACT.md`, and `DESIGN.md`.                                               |
| `kvist component validate [DIR]`                                          | **Core**  | Structurally validate component intent documents.                                                                   |
| `kvist component accept [DIR]`                                            | **Core**  | Record verified intent and parent contract revisions as the new baseline.                                           |
| `kvist task next [DIR]`                                                   | **Core**  | Select the next ready task according to dependency order.                                                           |
| `kvist task transition <DIR> <ID> <STATUS>`                               | **Core**  | Persist a verified task state transition with append-only attempt evidence.                                         |
| `kvist task run [DIR [TASK_ID\|N]]`                                       | **Core**  | Execute selected or continuous ready work under sandboxed supervision.                                             |
| `kvist task approve-policy [DIR]`                                         | **Core**  | Cryptographically bind and approve the effective sandbox and model policy.                                          |
| `kvist decision <DIR> [show\|options\|discuss\|plan\|apply\|actions\|do]` | **Sovra** | Discover, deliberate, stage, and execute deterministic decision action plans.                                       |
| `kvist proposal [new\|list\|show\|review\|accept] <ID>`                   | **Forma** | Author, inspect, review, and accept architectural RFC proposals.                                                    |
| `kvist view <PATH>`                                                       | **Blad**  | Polyglot viewer for Markdown, source code, diffs, and tool outputs.                                                 |
| `kvist prompt [PROMPT]`                                                   | **Core**  | Execute single or multi-turn prompt interactions under supervised isolation.                                        |
| `kvist agent setup`                                                       | **Core**  | Discover and configure provider endpoints in `providers.toml`.                                                      |
| `kvist agent role [list\|set\|clear]`                                     | **Core**  | Manage bindings for `navigator`, `developer`, `architect`, and `security-reviewer`.                                 |

---

## Sandbox and Policy Enforcement

`kvist task run` executes all agent-directed implementation and verification
inside a strictly confined Bubblewrap sandbox enforced by `galla`.
If authoring cannot prepare the Cargo source projection before any task write,
the task stays pending. A project-wide run reports the affected component and
checks the other components rather than treating the refusal as a failed task.

- **Network Isolation**: Network access is completely denied (`network = "deny"`).
- **Filesystem Confinement**: The host system (`/usr`, `/lib`, `/bin`) is
  mounted read-only. For authoring, the component's `src/` and `tests/` are
  mounted read-write; the component root and project root are strictly read-only.
- **Cryptographic Policy Approval**: Before running any sandboxed task, the
  operator must approve its execution policy. An interactive run offers
  approval once if it is missing or stale, then continues on consent.
  Use `kvist task approve-policy` to prepare a non-interactive run. Approval
  produces an HMAC-SHA256 attestation over the effective runner digest, backend
  digest, root contract, test policy, and role commands, stored securely in
  `$XDG_STATE_HOME/kvist/`.
  Any tampering with files, scripts, or binaries invalidates the signature and
  fails closed.
