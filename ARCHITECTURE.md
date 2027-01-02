<!-- kvist-architecture-version: 1 -->

# Project Architecture

## Scope, Stakeholders, and Concerns

The Kvist system encompasses the primary conversational workspace **Krona**
(`kvist`), the deterministic shell **Bark** (`kvist bark`), the decision engine
subsystem **Sovra**, the proposal lifecycle subsystem **Forma**, the polyglot
terminal viewer **Blad**, the core engine **Maerg**, the shared model and runtime
broker **Sav**, the Linux sandbox runner **Galla**, the offline dependency
catalogue **Dependencies**, and the durable project artifacts maintained under
version control.

The human architect is the principal authority for system structure, intent,
and acceptance. AI assistance is structured across four bounded roles:

- `navigator`: Front-end guide driving Krona's primary conversational workspace,
  triaging open blockers, and guiding decision resolution.
- `developer`: Implementation agent authoring source code and white-box unit tests.
- `architect`: Structural designer defining component boundaries, authoring
  Forma proposals, and specifying requirements and contracts.
- `security-reviewer`: Independent specialist auditing code diffs, verifying
  tool constraints, checking public contracts, and verifying sandbox isolation.

External models, providers, version-control tools, editors, and operating-system
facilities are untrusted adjacent systems. Kvist enforces explicit, inspectable
boundaries between human intent, agent execution, and system state.

## Architectural Drivers and Constraints

- **Human Authority:** Product intent, architectural changes, and component
  deliveries require explicit human confirmation. Advisory reviews inform the
  architect but never unilaterally determine acceptance or compliance.
- **Dual Interface Model:** Krona (`kvist`) provides a multi-tab conversational
  TUI for project navigation, while Bark (`kvist bark`) provides a
  model-independent, deterministic command shell with completion, help, and
  scripting capabilities.
- **Distinct Artifact Authority:** Every component boundary maps to a filesystem
  directory containing adjacent durable artifacts: `REQUIREMENTS.md` (outcomes),
  `CONTRACT.md` (consumer interface), `DESIGN.md` (internal realization),
  `TODOS.yaml` (task queues), and `IMPL.md` (independently observed behavior).
- **Decision and Proposal Governance:** Sovra manages paused tasks and deterministic
  scheduling; Forma manages architectural proposals under `.kvist/proposals/`
  through structured, staged delivery slices.
- **Polyglot Presentation:** Blad renders Markdown, code syntax highlighting
  via `syntect`, unified diffs, and MCP tool inspections with deterministic CLI
  equivalency headers and no vertical scrollbar.
- **Decoupled XDG Configuration:** A 5-file configuration hierarchy decouples
  model endpoints and credentials from project repositories, enabling system-wide
  provider sharing in `/etc/kvist/` and zero-setup standalone execution.
- **Scope-Aware Runtime State:** Project workspace state is strictly confined to
  `<project>/.kvist/logs|sessions|transcripts`. Standalone invocations strictly
  route to XDG Base Directories (`$XDG_STATE_HOME`, `$XDG_DATA_HOME`,
  `$XDG_CACHE_HOME`), preserving a zero-pollution guarantee.
- **Hermetic Sandbox Execution:** Linux Bubblewrap (`galla`) isolates task
  execution from the host network and file system. Builds and test suites resolve
  offline from approved, read-only native dependency caches.

## Component Model

| Stable ID      | Path                                 | Responsibility                                                                                                                                                      | Provides                                | Requires                                                                            |
| -------------- | ------------------------------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------------------------------------- | ----------------------------------------------------------------------------------- |
| `krona`        | `skott/` (mode `krona`), bin `kvist` | Primary multi-tab conversational workspace TUI; tab orchestration (`F1`–`F11`), navigator conversation, run observers, repro tabs                                   | `krona.workspace/v1`                    | `sav.library/v1`, `blad.library/v1`, `maerg.engine/v1`                              |
| `bark`         | `maerg/src/bark/`, `kvist bark`      | Deterministic CLI shell; command completion, settings overlays, offline inspection, and script execution                                                            | `bark.shell/v1`, `kvist.cli/v1`         | `maerg.engine/v1`, `blad.library/v1`                                                |
| `sovra`        | `maerg/src/sovra/`                   | Decision engine subsystem; paused task triaging, choice evaluation, structured option comparison, and deterministic resolution staging                              | `sovra.engine/v1`, `sovra.tools/v1`     | `maerg.engine/v1`, `sav.library/v1`                                                 |
| `forma`        | `maerg/src/forma/`                   | Proposal lifecycle subsystem; architectural change governance via `.kvist/proposals/`, staged delivery slices, requirements diffs                                   | `forma.lifecycle/v1`, `forma.tools/v1`  | `maerg.engine/v1`                                                                   |
| `blad`         | `blad/`                              | Polyglot terminal viewer; Markdown rendering, `syntect` code highlighting, diffs, tool inspection with deterministic CLI equivalency headers, no vertical scrollbar | `blad.viewer/v1`, `blad.cli/v1`         | Terminal and operating system services                                              |
| `maerg`        | `maerg/`                             | Core project engine; component discovery, artifact validation, status, task queues, context selection, canonical evidence, and CLI dispatch                         | `maerg.engine/v1`, `kvist.artifacts/v1` | `dependencies.library/v1`, `sav.library/v1`, `blad.library/v1`, `galla.protocol/v1` |
| `sav`          | `sav/`                               | Shared agent runtime; provider-neutral model transport, profile resolution, process supervision, streaming framing, and tool brokering                              | `sav.library/v1`, `sav.cli/v1`          | Host process, filesystem, and network services, `blad.library/v1`                   |
| `galla`        | `galla/`                             | Strict request validation and Linux Bubblewrap isolation runner for approved task execution grants                                                                  | `galla.protocol/v1`, `galla.runner/v1`  | Linux Bubblewrap and kernel namespaces                                              |
| `dependencies` | `dependencies/`                      | Shared locked dependency catalogue, explicit provisioning, and offline readiness with read-only native caches                                                       | `dependencies.library/v1`               | Host package managers and filesystem services                                       |

The root workspace manifest (`/Cargo.toml`) integrates all components as
top-level peers. The engine and workspace interfaces consume `sav` as a library
for model interaction and runtime mechanisms, while `galla` acts as an
isolated process boundary via a versioned protocol.

## Interactive Surfaces: Krona and Bark

Kvist provides two operational surfaces suited to distinct workflows:

```text
┌────────────────────────────────────────────────────────────────────────┐
│                        KVIST INTERACTIVE SURFACES                      │
├───────────────────────────────────┬────────────────────────────────────┤
│ Krona (`kvist`)                   │ Bark (`kvist bark`)                │
│ - Primary conversational TUI      │ - Deterministic CLI shell          │
│ - Multi-tab workspace (`F1`–`F11`)│ - Command completion & help        │
│ - Navigator-guided interaction    │ - Settings & offline inspection    │
│ - Non-blocking input composer     │ - Scripting & direct subcommands   │
│ - Embedded Blad viewer tabs       │ - Direct queue & task management   │
└───────────────────────────────────┴────────────────────────────────────┘
```

### Krona: Primary Multi-Tab Conversational Workspace

Krona (`kvist`) is the default interactive workspace. It operates a slot-based
tab model (`F1`–`F11`). The target includes independent background workers;
see the [Krona rollout](docs/proposals/skott-kvist-mcp.md) for shipped scope:

- **`F1` (Project Workspace):** The fixed project conversation driven by the
  `navigator` role. It cannot be closed or unbound. It maintains project
  context and explains observed outcomes. It proposes work and stops
  before Bark dispatches; results are interpreted in a fresh invocation.
- **`F2` (Bark):** The fixed, reusable command shell. `kvist bark` (or
  `kvist shell`) starts here without requiring a model; bare `kvist`
  starts at `F1`. Switching entry points does not reassign either slot.
- **`F3`–`F11` (Dynamic Embedded Tabs):** Contextual tabs hosting embedded
  Blad viewers and native Skott sessions, as
  well as observers and reproduction views. F12 searches all tabs,
  including overflow. All views share navigation, scoped activity and theme.
- **Non-Blocking Composer:** The prompt input area remains responsive while
  background tasks or model calls execute.
- **Thinking Visibility Modes:** Skott-only display of model reasoning:
  `auto-compact`, `collapsed`, `expanded`, or `hidden`.
- **Action Confirmation Panel:** Staged resolutions from Sovra or delivery slices
  from Forma present typed descriptors in Krona for explicit human confirmation.

Krona requires a verified native agent before showing its free-text prompt
([ADR 0024](docs/decisions/0024-krona-agent-readiness.md)). With no working
explicit binding, a unique configured match for an already-loaded model
avoids the profile chooser. `Ctrl+B` focuses the Bark tab. Only native
operations requiring exclusive terminal ownership suspend the frame.
Maerg admits ordered, pinned public commands and journals their outcomes;
Bark uses the same guarded session lane for these actions as for manual
commands. No navigator waits during execution, and scope-aware restoration
never restores approval or dispatch authority. Read-only MCP is separate from
handoff admission and the local Blad document resolver. Clear current requests
authorize named effects; supported typed bindings can carry generated references.
See [ADR 0025](docs/decisions/0025-krona-reactive-workspace.md) and the
[Maerg contract](maerg/CONTRACT.md).

### Bark: Deterministic Command Shell

Bark (`kvist bark`, alias `kvist shell`) is the deterministic, model-independent
shell interface. Closing it when launched standalone exits to the caller.
It operates without an LLM dependency and provides:

- Interactive tab-completion for all Kvist subcommands, component locators, and
  task identifiers.
- Integrated help overlays and settings management.
- Batch task execution and offline queue manipulation.
- Direct invocation of inspection and recovery commands for automated pipelines
  and headless terminal environments.

## Subsystem Architecture: Sovra and Forma

```text
                          ┌────────────────────────┐
                          │    HUMAN ARCHITECT     │
                          └───────────┬────────────┘
                                      │
                ┌─────────────────────┴─────────────────────┐
                │                                           │
                v                                           v
   ┌─────────────────────────┐                 ┌─────────────────────────┐
   │          SOVRA          │                 │          FORMA          │
   │     Decision Engine     │                 │   Proposal Lifecycle    │
   ├─────────────────────────┤                 ├─────────────────────────┤
   │ - Handles paused tasks  │                 │ - Architectural changes │
   │ - Choice evaluation     │                 │ - .kvist/proposals/     │
   │ - Option comparisons    │                 │ - Delivery slices       │
   │ - Staged resolutions    │                 │ - Intent diffs & tasks  │
   │ - Deterministic dispatch│                 │ - Phased gating         │
   └────────────┬────────────┘                 └────────────┬────────────┘
                │                                           │
                v                                           v
   ┌─────────────────────────────────────────────────────────────────────┐
   │                     MAERG / TASK EXECUTION ENGINE                   │
   └─────────────────────────────────────────────────────────────────────┘
```

### Sovra: Decision Engine Subsystem

Sovra handles non-trivial decisions arising during task execution. When an agent
pauses a task due to an ambiguity, missing prerequisite, or design conflict:

1. **Triaging:** Sovra registers the pause in the project decision queue.
2. **Options Evaluation:** Sovra extracts or requests structured choices
   (`sovra.get`, `sovra.compare`).
3. **Resolution Staging:** Through the host's explicit preparation path,
   Sovra binds an exact, frozen `ActionDescriptor` to queue and artifact edits.
4. **Deterministic Confirmation:** The operator reviews and confirms the staged
   descriptor through Krona or Bark. Sovra applies the edits deterministically
   and unblocks execution.

### Forma: Proposal Lifecycle Subsystem

Forma governs architectural changes and major work intake via versioned
proposals stored in `.kvist/proposals/RFC-XXXX/` (`proposal.md` +
`metadata.json`). It enforces a rigorous lifecycle:

1. **Draft:** Authoring of problem statement, scope, alternatives, and non-goals
   (including direct human edits reconciled via hash-drift detection and `sync`).
2. **In Review:** Freezing of proposal revisions for multi-role advisory review
   (`architect`, `security-reviewer`, or `operator`).
3. **Accepted / Rejected:** Disposition recorded with explicit human rationale
   bound to `(revision, digest)`. Acceptance validates direction without
   mutating active components.
4. **Delivery Slices (Staged & Applied):** Forma materializes typed, ordered
   delivery slices (`root_documents`, `adr`, `component_bootstrap`,
   `component_delivery`, `sovra_link`), each validated and applied through
   separate host-confirmed Maerg transactions.
5. **Delivered / Withdrawn / Superseded:** Immutable archival closure with
   verification evidence; historical proposal references are preserved.

## Polyglot Terminal Presentation: Blad

Blad is the shared renderer at operator-facing output boundaries: direct
commands, Bark, Krona, Skott, and standalone tools. Engine libraries, sandbox
and provider protocols, and stored evidence supply native data; hosts select
the presentation without changing those channels. Explicit script formats
and opaque live terminal/byte relays bypass the human projection.

- **Document Viewing:** Renders Markdown documents with full fidelity, including
  tables, blockquotes, and supported Mermaid diagrams. Markdown is the default
  for prose unless the host knows the source format.
- **Syntax Highlighting:** High-performance polyglot code highlighting powered by
  `syntect`, leveraging local XDG-cached syntax databases.
- **Diff Rendering:** Structured visual presentation of unified diffs with clear
  additions, deletions, and hunk context.
- **Tool Inspection:** Krona interprets canonical JSON command results and
  summarizes what matters. Exact results stay in Bark, which uses Blad and
  defaults to YAML. Agent tool activity stays in Skott. Stderr stays diagnostic
  data, not a source of authority. Tool results may identify a deterministic
  CLI equivalent only if its scope and effects match.
- **Scrollbar Policy:** Blad omits vertical scrollbars by default, ensuring that
  terminal selections and copy-paste buffers remain free of trailing column
  artifacts.

```mermaid
flowchart TD
    A[Component output] --> B{Presentation channel}
    B -->|Machine contract| C[Native bytes]
    B -->|Structured data| D[Host-selected Markdown or YAML]
    B -->|Diagnostics or stderr| E[Logs]
    B -->|Known format or Markdown default| F[Document]
    D --> G[Blad]
    E --> G
    F --> G
```

## Configuration Architecture: 5-File XDG Hierarchy

Configuration is organized into a strict 5-file hierarchy that decouples provider
infrastructure from versioned project repositories:

| File                     | Scope                                                                    | VCS Status       | Purpose                                                                               |
| ------------------------ | ------------------------------------------------------------------------ | ---------------- | ------------------------------------------------------------------------------------- |
| **`providers.toml`**     | System (`/etc/kvist/`) or User (`$XDG_CONFIG_HOME/kvist/`)               | Never committed  | Provider definitions, endpoints, credential references, and profile settings.          |
| **`config.toml`**        | System (`/etc/kvist/`) or User (`$XDG_CONFIG_HOME/kvist/`)               | Never committed  | UI settings (theme, scrollbar, thinking mode, tool view), keybindings, default roles. |
| **`kvist.toml`**         | Project root (`<project>/kvist.toml`)                                    | Committed to Git | Team contract: component root, sandbox mounts, test policy, role-to-profile bindings. |
| **`.kvist/config.toml`** | Project private (`<project>/.kvist/config.toml`)                         | Gitignored       | Developer-private local project overrides (e.g. temporary profile or role bindings).  |
| **`themes/<name>.toml`** | System (`/etc/kvist/themes/`) or User (`$XDG_CONFIG_HOME/kvist/themes/`) | Never committed  | Custom theme definitions shared identically across Krona, Blad, and Bark.             |

### Multi-User System Sharing in `/etc/kvist/`

On shared development servers or local GPU workstations, system administrators
define shared endpoints and profiles in `/etc/kvist/providers.toml` (e.g. local
`llama-server` or `vLLM` clusters). All local users and projects inherit these
profiles automatically with zero manual setup. Users can selectively extend or
override profiles in `$XDG_CONFIG_HOME/kvist/providers.toml`.

### Cascading Resolution Order

Configuration values resolve in strict descending order of precedence:

1. CLI Arguments (`--theme`, `--profile`, `--model`)
2. Environment Variables (`KVIST_THEME`, `KVIST_PROVIDER`, `XDG_*`)
3. Project Private Overrides (`<project>/.kvist/config.toml`)
4. Project Contract (`<project>/kvist.toml`)
5. User Global Configuration (`$XDG_CONFIG_HOME/kvist/`)
6. System-Wide Configuration (`/etc/kvist/` or `$XDG_CONFIG_DIRS/kvist/`)
7. Built-in Compiled Defaults

## Runtime State and Scope-Aware Routing

The [consolidation design](docs/proposals/runtime-state-and-session-consolidation.md)
separates project execution data from standalone state. Krona keeps tabs and
conversation in memory. Its explicit per-checkout bookmark belongs to the
operator's private XDG state, not to project runtime or verification evidence:

```text
┌────────────────────────────────────────────────────────────────────────┐
│                        RUNTIME STATE ROUTING                           │
└────────────────────────────────────┬───────────────────────────────────┘
                                     │
                     Is launch directory inside a
                     managed Kvist project root?
                                     │
                    ┌────────────────┴────────────────┐
                    │                                 │
                   YES                                NO
                    │                                 │
                    v                                 v
      ┌───────────────────────────┐     ┌───────────────────────────┐
      │   Project Workspace Scope │     │     User Standalone Scope │
      │   (<project_root>/.kvist/)│     │        (XDG Directories)  │
      └─────────────┬─────────────┘     └─────────────┬─────────────┘
                    │                                 │
    ┌───────────────┼───────────────┐ ┌───────────────┼───────────────┐
    │               │               │ │               │               │
    v               v               v v               v               v
.kvist/logs/  .kvist/sessions/ .kvist/ $XDG_STATE_   $XDG_DATA_   $XDG_CACHE_
- kvist.log   - session.json   transcripts/ HOME/kvist/ HOME/kvist/ HOME/kvist/
- sav.log     - locks/        - seg-01.md   - logs/     - history/  - toolchains/
- galla.log   - observer.json  - history.json- sessions/- transcripts/- syntax/
```

### Managed Project Scope (`<project>/.kvist/`)

When executing inside a recognized project workspace:

- **Logs (`.kvist/logs/<component>.log`):** Bounded rolling diagnostic logs for
  `kvist`, `sav`, `galla`, and `skott`.
- **Sessions (`.kvist/sessions/`):**
  - Per-session records without authority to adopt a task run.
  - `locks/`: Non-blocking file locks (`run.lock`, `component.lock`).
- **Transcripts (`.kvist/transcripts/`):**
  - Segmented Markdown transcripts (`segment-001.md`).
  - Separate command and conversation history; no import from Bark into chat.

Runtime state under `.kvist/` (`config.toml`, `logs/`, `sessions/`,
`transcripts/`, caches, scratch, and vendored artifacts) is gitignored;
repository-authored proposals (`.kvist/proposals/`) and shared vendor policy
(`.kvist/vendor.toml`) are explicitly VCS-tracked.

### Standalone User Scope (XDG Base Directories)

When tools are invoked outside a managed project (e.g. `blad /tmp/diff.patch` or
`kvist --version`):

- **Zero-Pollution Invariant:** Standalone tools **never create a `.kvist/`
  directory** in arbitrary paths.
- **State (`$XDG_STATE_HOME/kvist/`):** Standalone logs, ephemeral session state,
  and global bookmarks.
- **Data (`$XDG_DATA_HOME/kvist/`):** Line-oriented command history and standalone
  transcripts.
- **Cache (`$XDG_CACHE_HOME/kvist/`):** Pre-compiled `syntect` syntax caches and
  downloaded toolchains.

## Agent Roles and Component Lifecycle

Kvist defines four distinct operational roles bound to specific tasks in
`kvist.toml`:

- **`navigator`:** Front-end conversational agent driving Krona (`F1`). Inspects
  project status, guides users through available commands, and prepares decision
  contexts for Sovra.
- **`developer`:** Implementation specialist assigned to component tasks. Operates
  within Galla sandboxes to write source code and white-box test suites.
- **`architect`:** Systems design specialist. Authors Forma proposals, defines
  component boundaries, and authors initial `REQUIREMENTS.md`, `CONTRACT.md`,
  and `DESIGN.md` documents.
- **`security-reviewer`:** Independent verification specialist. Performs
  read-only security audits, verifies tool call constraints, and validates
  external contract tests prior to compliance sign-off.

### End-to-End Component Lifecycle

```text
 1. System Intent     Human architect approves VISION.md, ARCHITECTURE.md,
                      ROOT_CONTRACT.md, and Forma proposals in .kvist/proposals/
          │
          v
 2. Boundary Init     `kvist component new` creates REQUIREMENTS.md, CONTRACT.md,
                      and DESIGN.md templates adjacent in component directory
          │
          v
 3. Advisory Review   Advisory review evaluates intent bundle; architect acknowledges
                      feedback or records an exact exception before acceptance
          │
          v
 4. Task Authoring    Designer populates TODOS.yaml with tasks linking to stable
                      requirement identifiers (SOURCE#LOCATOR)
          │
          v
 5. Implementation    `developer` executes tasks in Galla Bubblewrap sandbox;
                      resolves dependencies offline from read-only native caches
          │
          v
 6. Decision Pause    If blocked, Sovra evaluates choices, stages an ActionDescriptor,
                      and resumes upon human confirmation
          │
          v
 7. Verification      Five-phase gate: white-box tests, independent public-contract
                      tests, source quality review, security review, compliance
          │
          v
 8. Evidence Derive   Clean-slate observer derives IMPL.md from code and tests
                      without access to intended design
          │
          v
 9. Arbitration       Human architect arbitrates any discrepancies between
                      intended contract and observed IMPL.md
```

## Cross-Cutting Policies and Security

- **Artifact Authority:** Requirements govern required outcomes; contracts
  govern external consumer guarantees; designs govern internal realization;
  task queues govern execution state; implementation records capture observed
  reality.
- **One-Way Workspace Isolation:** Sandboxes protect the host system and
  unrelated workspace areas from unapproved agent effects. Payloads cannot alter
  host configuration, network state, or external repositories.
- **Strict Network Denial:** Galla disables networking for task execution. Model
  inference is mediated exclusively through Sav's bounded model transport,
  ensuring credentials and API keys remain unexposed to the payload.
- **Atomic Persistence:** All durable state updates use atomic file replacements
  with non-blocking lock validation (`run.lock`). Interrupted writes leave the
  previous valid state intact.
- **Traceability:** Every task in `TODOS.yaml` links directly to a verifiable
  clause in `REQUIREMENTS.md` or `CONTRACT.md` using stable `SOURCE#LOCATOR`
  references.
- **Verification ownership:** A component task verifies its own component:
  lint, build, and its whitebox unit tests (`#[cfg(test)]` modules in its
  `src/`), plus public-contract tests for that component. Build dependencies
  are inputs, not additional suites to run. Integration targets — the
  component's `tests/` and the external blackbox `tests/<member>/` suites —
  gate integration, not individual component tasks: the deferred
  whole-workspace integration pass after a drain runs them once. Failures
  are classified before any repair round is spent (introduced, pre-existing,
  external, integration-only, environment, intent), so a task is never
  blocked by breakage it did not cause. Cross-component repair
  (`kvist verify --fix`, and the automatic post-drain pass) can read
  project inputs, edit source and test code in a private candidate and
  rerun approved offline checks. Intent and workflow state stay untouched;
  a fix that needs intent, a public API, or a dependency is reported for
  separate task planning. See ADR-0013 and ADR-0014.
