<!-- kvist-vision-version: 1 -->

# Project Vision

## Purpose

Kvist restores engineering discipline and human authority to AI-assisted
software development. Instead of treating an ephemeral agent conversation as
the durable source of truth, Kvist makes product intent, architecture, component
requirements, consumer contracts, internal designs, execution plans, and
independent implementation evidence explicit version-controlled artifacts.

The human remains the principal architect and final approver. AI assistance is
structured through bounded roles (`navigator`, `developer`, `architect`,
`security-reviewer`) operating within inspectable, deterministic environments.

Kvist delivers this discipline through two complementary interfaces:
**Krona** (`kvist`), the primary multi-tab conversational workspace TUI, and
**Bark** (`kvist bark`, alias `kvist shell`), the deterministic command-line
shell. Work execution is governed by **Sovra**, the decision engine subsystem
handling paused tasks and deterministic scheduling, and **Forma**, the
proposal lifecycle subsystem handling architectural changes via
`.kvist/proposals/`. All terminal output,
code, diffs, and tool inspection are presented through **Blad**, an extended
polyglot terminal viewer designed without a vertical scrollbar for clean
terminal copy-paste operations.

## Outcomes and Stakeholders

Kvist is built for developers, architects, and security reviewers who require
AI assistance without accepting architectural drift, hidden context, unreviewed
product decisions, or self-certified implementations.

Successful use produces:

- **Human-Approved Architecture:** Product vision and system architecture
  approved by the human architect before component design or implementation.
- **Krona Conversational Workspace (`kvist`):** A multi-tab terminal workspace
  providing one conversation for intent and results, Bark for commands and
  task progress, Skott for agent interaction, and Blad for scoped document
  inspection. The navigator hands work to Bark and stops; a fresh invocation
  interprets results. Reopening the workspace restores history, not authority.
- **Bark Deterministic Shell (`kvist bark`):** A model-independent command
  shell providing command completion, offline inspection, settings management,
  and batch execution.
- **Sovra Decision Engine:** Structured triaging, comparative analysis, and
  deterministic resolution for paused tasks, keeping execution predictable and
  operator-supervised.
- **Forma Proposal Lifecycle:** Rigorous lifecycle tracking for architectural
  changes via `.kvist/proposals/`, turning design concepts into reviewed,
  staged delivery plans without destabilizing the main line.
- **Blad Polyglot Viewer:** High-fidelity terminal rendering for Markdown,
  code syntax highlighting via `syntect`, unified diffs, and agent tool
  inspection with deterministic CLI equivalency headers and no vertical
  scrollbar.
- **Decoupled XDG Configuration:** A 5-file configuration hierarchy separating
  provider endpoints and credentials from project repositories, supporting
  system-wide model sharing via `/etc/kvist/` and zero-setup standalone tools.
- **Scope-Aware Runtime State:** Strict separation of project runtime state
  (`<project>/.kvist/logs|sessions|transcripts`) from standalone user runs
  governed by XDG Base Directories (`$XDG_STATE_HOME`, `$XDG_DATA_HOME`,
  `$XDG_CACHE_HOME`).
- **Bounded Roles:** Clear operational boundaries for `navigator` (front-end
  guidance), `developer` (code and white-box test implementation), `architect`
  (system structure and Forma proposals), and `security-reviewer` (specialist
  audits and sandbox verification).
- **Hermetic Sandbox Execution:** Linux Bubblewrap (`galla`) isolation
  denying network access during task execution and resolving dependencies
  offline from approved, read-only native caches.
- **Independent Compliance Evidence:** Clean-slate implementation records
  (`IMPL.md`) derived independently from source code and verified against
  contracts by separate evaluators.

The primary stakeholders are the human architect, component designers,
implementers, security reviewers, compliance reviewers, and operators.

## Scope and Non-Goals

Kvist is a filesystem-native Rust workspace toolchain. Core project
inspection, artifact validation, and workflow state run entirely locally
without external daemons or telemetry. Model providers handle inference and
authentication; selecting a provider never grants ambient host or network
authority to an agent.

Every component maps to a dedicated filesystem directory containing adjacent
durable artifacts: `REQUIREMENTS.md`, `CONTRACT.md`, `DESIGN.md`, `TODOS.yaml`,
and `IMPL.md`.

Kvist is not intended to:

- autonomously choose product direction or silently resolve ambiguity;
- allow AI review findings or scores to unilaterally decide acceptance;
- leak private component internals to peer components or across boundaries;
- treat conversational agent transcripts as durable architectural authority;
- substitute Markdown descriptions for executable tests and formal schemas;
- grant network access to task execution environments; or
- clutter directories during standalone runs outside managed projects.

Linux is the native execution platform, leveraging kernel namespaces and
Bubblewrap for strict process and filesystem isolation.

## Principles and Priorities

1. **Human authority before autonomy.** Product and architecture decisions
   require explicit human confirmation. Agents propose; humans decide.
2. **Structure before syntax.** Vision and architecture precede component
   requirements, contracts, designs, and code. Implementation includes
   white-box tests followed by independent public-contract tests.
3. **One authoritative home per fact.** Requirements define what must hold,
   contracts define what consumers rely on, designs specify private
   implementation strategy, task queues record execution state, and
   implementation records capture observed behavior.
4. **Decoupled configuration and multi-user efficiency.** System and user
   provider configurations (`providers.toml`) are decoupled from project
   repositories (`kvist.toml`), allowing local GPU endpoints to be shared
   across all users via `/etc/kvist/`.
5. **Strict context and effect boundaries.** Execution environments receive
   only the immediate contracts and read-only caches necessary for the active
   task. Network access is denied by default.
6. **Durable, inspectable state.** Workflow state lives in version-controlled
   files and structured directories, never in ephemeral chat contexts.
7. **Scope-aware runtime hygiene.** Project runs write runtime state to
   `<project>/.kvist/`. Standalone invocations route cleanly to XDG Base
   Directories, preserving a zero-pollution guarantee.
8. **Deterministic decision and proposal lifecycles.** Task pauses are triaged
   and resolved through Sovra without uncontrolled branching. Architectural
   shifts proceed through Forma proposals under `.kvist/proposals/`.
9. **Independent compliance evidence.** Implementers cannot certify their own
   output; clean-slate observation and independent testing precede promotion.
10. **Polyglot terminal presentation.** Every command, document, and tool
    interaction uses Blad wherever Kvist owns human presentation. Structured
    command results go to Krona as JSON for interpretation, not automatic
    display. Inspect exact commands and structured results in Bark using its
    selected format (YAML by default); inspect agent details in Skott.
    Prose defaults to Markdown, and stderr is shown
    as logs, and supported Mermaid diagrams render inline. Syntax
    highlighting, CLI equivalency headers, and scrollbar-free viewports aid
    inspection. Explicit machine output and stored artifacts retain their
    native formats.
11. **Complete operator access without model dependence.** Krona requires an
    agent for conversation and offers the deterministic command surface through
    Bark. Bark, headless commands, and standalone tools
    remain usable without Krona. A clear request authorizes the Kvist work
    needed to carry it out, without repeated approval or copying generated
    hashes. Clarify consequential ambiguity rather than deciding on the
    user's behalf. This is not authority for unrelated work or arbitrary
    system access.
12. **Safeguards preserve progress.** Kvist allows valid work even when it is
    unusually large, slow, or uncommon. Limits protect reliable operation;
    they do not enforce what is typical or stop work that can safely continue.
    See the [global safeguard requirements](ROOT_CONTRACT.md#safeguards-and-operational-limits).
