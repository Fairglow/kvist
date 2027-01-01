# Kvist

[![Rust](https://github.com/Fairglow/kvist/actions/workflows/rust.yml/badge.svg)](https://github.com/Fairglow/kvist/actions/workflows/rust.yml)
[![License: AGPL v3+](https://img.shields.io/badge/license-AGPL--3.0--or--later-blue.svg)](LICENSE)

Kvist is a filesystem-native, architecture-driven workspace for human-directed
AI development. Its durable hierarchy is `VISION.md` -> `ARCHITECTURE.md` ->
per-component `REQUIREMENTS.md` + `CONTRACT.md` + `DESIGN.md` -> `TODOS.yaml`
-> `IMPL.md`.

Kvist provides two native operator interfaces:

- **Krona (`kvist`)**: The primary multi-tab conversational workspace TUI.
  The operator steers the project in natural language with the `navigator`
  guide, reviews proposals, compares decisions, monitors background task
  execution across tabs, and inspects project artifacts.
- **Bark (`kvist bark`)**: The deterministic CLI shell. It provides
  model-independent command execution, command completion, sticky component
  scoping, execution history, and direct headless scriptability.

Architectural changes are governed by **Forma** through `.kvist/proposals/`,
and workflow pauses and trade-offs are arbitrated deterministically by
**Sovra**. All terminal viewing—Markdown, source code with syntect highlighting,
unified diffs, logs, and structured tool parameter/result inspections—is
powered by **Blad** with no vertical scrollbar.

Kvist builds and runs on Linux. The product vision is defined in
[`VISION.md`](VISION.md), the system structure in
[`ARCHITECTURE.md`](ARCHITECTURE.md), detailed strategy in
[`KVIST_Architectural_Specification_Full.md`](KVIST_Architectural_Specification_Full.md),
and the standards posture in [`docs/standards.md`](docs/standards.md).

## Why Kvist

AI coding tools are capable of producing code, but maintaining product intent,
architectural boundaries, authority, and verification evidence across iterations
is difficult without structure. Uncontrolled context drifts across component
boundaries, and execution success is often mistaken for correctness.

Kvist establishes a durable control layer around AI-assisted development. It
does not replace coding models or toolchains; it bounds them with explicit,
version-controlled specifications, limits their context and mutation
authority, and keeps intended behavior strictly separate from independently
observed implementation evidence.

The human operator remains the architect and final arbiter:

- Agents propose, implement, document, and review within bounded roles.
- Agents never approve product intent or certify their own work.
- Discrepancies between evidence and intent are preserved for human decision
  rather than silently resolved.

See [Why Kvist](docs/why-kvist.md) for a detailed comparison with coding
agents, specification kits, agent frameworks, sandboxes, and governance tools.
The [security-first runner guide](docs/runner-hardening.md) documents
the Linux isolation boundary, native-helper installation, local model
integration, authority limits, and qualification records.

## Core Architecture and Subsystems

### Krona (`kvist`)

Run bare `kvist` in a terminal. Krona checks a configured native model
before opening: it prefers the navigator binding, then a configured fallback,
then a sole profile or a uniquely matched already-loaded model before
prompting. If no agent is ready, use `kvist agent setup`, `kvist bark`, or
direct CLI commands.
The check sends no project information.

Type a request and press Enter. Ask Krona to inspect files or to run Kvist
operations, such as accepting changes for stale components. A clear request
authorizes the necessary Kvist actions; Krona handles generated approval
hashes without asking you to copy them. Native safeguards still apply.
The navigator hands off to Bark and stops; Bark runs the commands and Krona
explains the observed result at the next boundary. `F1` is the conversation,
`Ctrl+B` opens Bark for native commands and results, and Skott tabs show
agent detail. `F12` finds tabs or opens local documents in Blad. The
[quick start](GUIDE.md#12-krona-the-default-workspace) covers setup and controls.

### Bark (`kvist bark`)

Bark is the deterministic CLI shell for operator control. Open it with
`kvist bark` (`kvist shell` is an alias) and type `exit` to return to your
terminal. Direct `kvist` subcommands provide the same operations for
headless use:

- Fast, model-independent execution of all Kvist operations.
- Shell completions, persistent history, and sticky component navigation.
- Scriptable automation and headless CI workflows.

### Sovra: Decision Engine

Sovra is the decision engine subsystem handling paused tasks (`awaiting-decision`).
When execution reaches a branching choice, conflicting requirement, or human
gate:

- Discovers open questions across the project without mutating state.
- Formulates comparable choices with concrete, revision-bound consequences.
- Emits typed action descriptors to Krona and Bark.
- Applies choices deterministically upon human confirmation to schedule
  dependent tasks.

### Forma: Proposal Lifecycle

Forma is the proposal lifecycle subsystem governing architectural and contract
evolution. Material changes—such as altering public interfaces, system
topology, or authority boundaries—flow through `.kvist/proposals/`:

- **Draft & Review**: Captures proposals with frozen revisions and advisory
  AI review.
- **Human Acceptance**: Explicit operator disposition approving direction before
  implementation work is admitted.
- **Delivery Planning**: Generates exact intent edits and traceable TODO queue
  tasks.

### Blad: Extended Polyglot Terminal Viewer

Blad is Kvist's extended terminal viewer and streaming pager, available as a
standalone binary (`blad`) and embedded directly into Krona and Bark:

- **Polyglot Syntax Highlighting**: Uses a vendored `syntect` engine for Rust,
  Python, Go, TypeScript, TOML, JSON, and common formats. `--input-format`
  trusts an explicit format (markdown, plain, diff, log, or any bundled syntax)
  instead of detecting it — useful for streaming input whose format cannot be
  identified from its content.
- **Unified Diff and Patch Rendering**: Color-coded line additions, deletions,
  and hunk navigation.
- **Tool Inspection**: Formatted display of structured tool inputs, execution
  payloads, and standard streams.
- **Clean Presentation**: Word wrapping, non-blocking search, clean copy-paste,
  and no vertical scrollbar.

## Agent Roles

Kvist structures model interactions into four bounded, explicit roles:

| Role                    | Scope and Responsibility                                                                                                            |
| ----------------------- | ----------------------------------------------------------------------------------------------------------------------------------- |
| **`navigator`**         | Front-end guide in Krona; handles project discovery, status queries, proposal drafting, and decision exploration with the operator. |
| **`developer`**         | Implementation and white-box test generation within isolated, directory-scoped component sandboxes.                                 |
| **`architect`**         | System-wide structural analysis, contract definition, cross-component interface validation, and proposal authoring.                 |
| **`security-reviewer`** | Specialist security audits, permission analysis, isolation boundary verification, and credential protection.                        |

## Workspace Components

Kvist is organized as a Cargo workspace of focused components:

| Component   | Directory  | Package         | Binary      | Role                                                                                         |
| ----------- | ---------- | --------------- | ----------- | -------------------------------------------------------------------------------------------- |
| **maerg**   | `maerg/`   | `kvist-maerg`   | `kvist`     | Workflow engine, host of Sovra and Forma subsystems, task queues, policy, and evidence.      |
| **skott**   | `skott/`   | `kvist-skott`   | `skott`     | Interactive conversational engine powering Krona tabs and agent execution.                   |
| **blad**    | `blad/`    | `kvist-blad`    | `blad`      | Extended polyglot terminal viewer and streaming pager with syntect syntax highlighting.      |
| **sav**     | `sav/`     | `kvist-sav`     | `sav`       | Provider-neutral prompt acquisition, process supervision, profiles, and model transport.     |
| **galla**   | `galla/`   | `kvist-galla`   | `galla`     | Independent Linux enforcement boundary with Bubblewrap isolation and brokered inference IPC. |
| **roetter** | `roetter/` | `kvist-roetter` | _(library)_ | Shared locked dependency acquisition and offline readiness caching.                          |

Component details and developer contracts are documented in their respective
directories:
[`maerg/README.md`](maerg/README.md),
[`skott/README.md`](skott/README.md),
[`blad/README.md`](blad/README.md),
[`sav/README.md`](sav/README.md), and
[`galla/README.md`](galla/README.md).

## Configuration Architecture

Kvist consolidates configuration into an XDG-compliant 5-file hierarchy:

| File                     | Scope                                                                    | VCS Status       | Purpose                                                                                                               |
| ------------------------ | ------------------------------------------------------------------------ | ---------------- | --------------------------------------------------------------------------------------------------------------------- |
| **`providers.toml`**     | System (`/etc/kvist/`) or User (`$XDG_CONFIG_HOME/kvist/`)               | Never committed  | Providers, endpoints, credential references, context bounds, and profiles. Decoupled from projects. |
| **`config.toml`**        | System (`/etc/kvist/`) or User (`$XDG_CONFIG_HOME/kvist/`)               | Never committed  | Operator preferences, themes, scrollbar behavior, thinking mode, and default role bindings.                           |
| **`kvist.toml`**         | Project root (`<project>/kvist.toml`)                                    | Committed to Git | Team contract: component roots, test policies, sandbox mounts, and role-to-profile bindings.                          |
| **`.kvist/config.toml`** | Project private (`<project>/.kvist/config.toml`)                         | Gitignored       | Developer-private local project overrides (temporary model or profile choices).                                       |
| **`themes/<name>.toml`** | System (`/etc/kvist/themes/`) or User (`$XDG_CONFIG_HOME/kvist/themes/`) | Never committed  | Custom theme definitions shared identically across Krona, Blad, and Bark.                                             |

## Runtime State and Storage Routing

The [runtime consolidation proposal](docs/proposals/runtime-state-and-session-consolidation.md)
describes the target layout for project and standalone data:

- **Managed Project Bounds (`<project_root>/.kvist/`)**:
  - `logs/`: Rotating diagnostic logs (`kvist.log`, `sav.log`, `galla.log`).
  - `sessions/`: Active session descriptors, tab metadata, and observer PIDs.
  - `transcripts/`: Human-readable CommonMark transcripts and segment files.
- **Standalone Execution (XDG Base Directories)**:
  - `$XDG_STATE_HOME/kvist/`: Runtime logs and ephemeral socket locks.
  - `$XDG_DATA_HOME/kvist/`: Command history and standalone session transcripts.
  - `$XDG_CACHE_HOME/kvist/`: Toolchain distributions and syntax highlighting caches.

Krona keeps its tabs in memory and retains bounded conversation and handoff
outcomes in a private scope-keyed journal. An explicit bookmark writes
only a checkout-scoped locator under private
XDG state. The embedded Bark session uses native history and transcript storage.

## Development Lifecycle

Kvist follows a disciplined lifecycle: structure precedes syntax.

1. **Intent**: The operator approves `VISION.md`, `ARCHITECTURE.md`, and
   component `REQUIREMENTS.md`, `CONTRACT.md`, and `DESIGN.md`.
2. **Proposals**: Material changes flow through Forma in `.kvist/proposals/`
   for explicit review and acceptance before queue entry.
3. **Queue**: [`TODOS.yaml` task authoring](docs/task-authoring.md) defines
   ordered implementation with white-box tests, public-contract tests, code
   quality review, security audit, and independent compliance review.
4. **Decisions**: Paused tasks are resolved through Sovra with deterministic
   action plans.
5. **Independent Evidence**: A clean-slate documenter derives `IMPL.md` from
   code and tests without reading intent documents; a separate reviewer
   verifies compliance against requirements and contracts.

## License

Kvist is copyright (C) 2026 Stefan Lindblad and licensed under the
[GNU Affero General Public License, version 3 or later](LICENSE).

Commercial licensing terms for organizations requiring distribution or
integration without AGPL obligations are described in
[`COMMERCIAL-LICENSE.md`](COMMERCIAL-LICENSE.md).
