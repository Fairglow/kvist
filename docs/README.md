# Kvist documentation

This directory holds the authoritative architecture specifications, subsystem
contracts, guides, standards, and decision records for Kvist.

The primary human entry point is **Krona** (`kvist`), the multi-tab
conversational workspace TUI, complemented by **Bark** (`kvist shell`), the
deterministic CLI shell. Detailed component-specific contracts, requirements,
and implementations are located within each component root:
[`maerg/`](../maerg/README.md), [`skott/`](../skott/README.md),
[`blad/`](../blad/README.md), [`sav/`](../sav/README.md), and
[`galla/`](../galla/README.md).

For current operation start with the [Krona quick start](../GUIDE.md#12-krona-the-default-workspace)
and [private wire contract](krona-mcp.md). The
[command and feature coverage](proposals/skott-kvist-mcp.md#command-and-feature-coverage)
design applies to the proposals below: ship a model-independent operator route
alongside each feature, preserve standalone use, and distinguish read-only
model tools from guarded operator actions.

## Subsystems and Features

Specifications for Kvist's core subsystems and active proposals (each document
states its implementation status at the top):

| Document                                                                           | Subsystem / Feature | What it covers                                                                                                                                                     |
| ---------------------------------------------------------------------------------- | ------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| [Krona: Conversational Workspace](proposals/skott-kvist-mcp.md)                    | **Krona**           | Primary multi-tab interactive TUI: `navigator` guidance, embedded Blad viewer tabs, task monitors, and operator approval controls.                                 |
| [Command-Set Design](command-set.md)                                               | **Bark & CLI**      | Authoritative design for the `kvist` command-line surface, interactive shell (`kvist shell`), completion, and headless scriptability.                              |
| [Sovra: Decision Engine](proposals/decision-engine.md)                             | **Sovra**           | Decision engine subsystem: intake of paused tasks (`awaiting-decision`), trade-off analysis, action descriptors, and deterministic scheduling.                     |
| [Forma: Proposal Lifecycle & Orchestration](proposals/forma.md)                    | **Forma**           | Canonical proposal lifecycle, user-edit drift reconciliation, multi-role review, human acceptance, and typed delivery orchestration via `.kvist/proposals/RFC-XXXX/`. |
| [Greenfield Onboarding & Project Acceptance](proposals/greenfield-onboarding-and-project-acceptance.md) | **Onboarding** | Pre-initialization entry, vision-to-component Rust bootstrap via Forma, and project-level root acceptance (`kvist project accept`).                                 |
| [Internal Task Ledger](proposals/internal-task-ledger.md)                          | **Task Ledger**     | Maerg-owned opaque compressed bookkeeping (`.kvist/ledger/*.kvq` & `project.kvstate`), replacing user-editable `TODOS.yaml`, with semantic Git diff/merge tooling. |
| [Blad: Extended Terminal Viewer](proposals/blad-extended-viewer.md)                | **Blad**            | Extended polyglot terminal viewer: syntect syntax highlighting, unified diffs, logs, tool inspection, and no vertical scrollbar.                                   |
| [Unified Configuration Hierarchy](proposals/unified-configuration-hierarchy.md)    | **Configuration**   | XDG-compliant 5-file hierarchy (`providers.toml`, `config.toml`, `kvist.toml`, `.kvist/config.toml`, `themes/`) and system-wide provider sharing in `/etc/kvist/`. |
| [Consolidated Runtime State](proposals/runtime-state-and-session-consolidation.md) | **Runtime State**   | Scope-aware routing: project runtime bounds (`<project>/.kvist/logs`, `sessions`, `transcripts`) and standalone XDG paths (`$XDG_STATE_HOME`, `$XDG_DATA_HOME`, `$XDG_CACHE_HOME`). |
| [Markdown Transcripts](proposals/skott-markdown-transcripts.md)                    | **Transcripts**     | Structured Skott/Krona conversation envelopes (`session.yaml` + CommonMark bodies), Blad rendering, folding, and safe continuation.                                |
| [Prompt Steering & History](proposals/prompt-steering-and-history-plan.md)         | **Supervision**     | Runtime prompt steering, input history persistence, and multi-session queue management.                                                                            |
| [Sandboxed External Agents](proposals/sandboxed-external-agents.md)                | **Sandbox Agents**  | Sandboxed external agent isolation inside Galla with brokered inference IPC.                                                                                       |

## Deferred Proposals

| Document | What it proposes |
| --- | --- |
| [Persistent Memory Infrastructure](proposals/persistent-memory.md) | Pure-Rust, Git-native, strictly advisory workspace memory (`.kvist/memory/`), in-process BM25 search, and host-confirmed `memory.*` tools. Draft; not approved or scheduled. |
| [Public Reference Imports](proposals/public-reference-import.md) | Local reference import and optional operator-approved HTTPS retrieval outside Galla. Draft; not approved or scheduled. |
| [Blad: Remaining Mermaid Families](proposals/blad-remaining-mermaid-families.md) | Evidence-based plan for the Mermaid families still unadmitted in Blad text mode after the Merman 0.12 upgrade. Draft; not approved or scheduled. |
| [Sandboxed ACP Feasibility Review](proposals/sandboxed-acp-feasibility-review.md) | Feasibility findings and qualification decision gate for provider-owned Copilot inference over the Galla/Skott relay. |

## Guides

| Document                                                                | What it covers                                                                                             |
| ----------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------- |
| [Component Naming](component-naming.md)                                 | Rationale and source of truth for component names mirroring botanical counterparts.                        |
| [Standards and Interoperability Profile](standards.md)                  | External standards, POSIX/Linux compliance, and native interoperability baselines.                         |
| [Why Kvist](why-kvist.md)                                               | Grounded architectural comparison with coding agents, specification kits, sandboxes, and governance tools. |
| [Writing and Scheduling Tasks](task-authoring.md)                       | `TODOS.yaml` field guidance, input and output examples, and a preflight checklist.                          |
| [Logging and Observability Guide](logging.md)                           | Dual-audience structured logging, tracing infrastructure, and rotating diagnostic log policies.            |
| [Sandbox Toolchains and Vendoring](sandbox-toolchains-and-vendoring.md) | Toolchain mounting, discovery, and dependency vendoring inside the Galla Bubblewrap sandbox.               |
| [Offline Dependencies](offline-dependencies.md)                         | Native package manager caches, incremental acquisition, and offline verification topology.                 |

## Agent Runtime

Reusable agent runtime analysis, engine layers, and runner security provided by
`sav` and consumed by `skott` and `maerg`:

| Document                                  | What it covers                                                                                                                           |
| ----------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------- |
| [Architecture](architecture.md)           | Layered agent architecture organized by authority and stable backend roles (`navigator`, `developer`, `architect`, `security-reviewer`). |
| [Runtime Selection](runtime-selection.md) | Runtime backend selection across native, containerized, and external driver boundaries.                                                  |
| [Runner Hardening](runner-hardening.md)   | Linux Bubblewrap isolation, headless llama-server integration, authority limits, and qualification records.                              |
| [User Guide](user-guide.md)               | Standalone agent runtime guide for building, configuring, and operating `sav`.                                                           |

## Architecture Decisions (`decisions/`)

Immutable, numbered Architecture Decision Records (ADRs) recording accepted
structural, security, and compatibility decisions:

| ADR                                                                     | Decision                                                                     |
| ----------------------------------------------------------------------- | ---------------------------------------------------------------------------- |
| [0001](decisions/0001-separate-component-intent.md)                     | Separate component requirements, contract, and design                        |
| [0002](decisions/0002-advisory-document-review.md)                      | Advisory document review before acceptance                                   |
| [0003](decisions/0003-align-rust-workspace-with-components.md)          | Align the Rust workspace with component ownership                            |
| [0004](decisions/0004-bubblewrap-runner-and-sandbox-v1.md)              | Bubblewrap runner and redefined sandbox protocol version 1                   |
| [0005](decisions/0005-mediated-dependency-and-model-networking.md)      | Mediate dependency and model networking                                      |
| [0006](decisions/0006-supervised-attempts-and-promotion.md)             | Supervised attempts, recovery, and promotion                                 |
| [0007](decisions/0007-interactive-shell-and-library-relegation.md)      | Interactive shell and engine library relegation                              |
| [0008](decisions/0008-top-level-workspace-peer-components.md)           | Top-level peer components for workspace dogfooding                           |
| [0009](decisions/0009-brokered-model-transport-and-isolated-effects.md) | Brokered model transport with isolated effects                               |
| [0010](decisions/0010-llama-server-integration.md)                      | First-class llama-server integration via the direct transport                |
| [0011](decisions/0011-vendored-offline-builds.md)                       | Vendored offline builds for sandbox verification                             |
| [0012](decisions/0012-pinned-rust-toolchains.md)                        | Pinned Rust toolchains provisioned on the host                               |
| [0013](decisions/0013-per-language-offline-verification.md)             | Per-language offline verification topology                                   |
| [0014](decisions/0014-readonly-rust-authoring-build-context.md)         | Read-only Rust authoring build context                                       |
| [0015](decisions/0015-shared-runtime-and-run-inspection.md)    | Shared runtime and run inspection                                           |
| [0016](decisions/0016-markdown-first-tui-and-blad-integration.md) | Markdown-first terminal output and shared Blad presentation              |
| [0020](decisions/0020-native-offline-dependency-caches.md)              | Native offline dependency caches instead of routine dependency-source copies |
| [0023](decisions/0023-krona-default-workspace.md)             | Krona as the terminal default; Bark remains explicit                         |
