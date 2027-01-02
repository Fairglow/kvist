<!-- kvist-requirements-version: 1 -->

# Kvist Maerg Requirements

Requirements define what `maerg` must accomplish and how completion is judged.
They specify the behavioral and structural obligations of the root Kvist
component without prescribing private implementation details unless required by
external constraints.

The key words MUST, MUST NOT, REQUIRED, SHALL, SHALL NOT, SHOULD, SHOULD NOT,
RECOMMENDED, MAY, and OPTIONAL in this document are to be interpreted as
described in BCP 14 (RFC 2119 and RFC 8174) when, and only when, they appear in
all capitals.

## Purpose and scope

`maerg` is the root component and core engine of Kvist. It builds the primary
`kvist` binary, encompassing:

1. **Krona (`kvist`)**: The primary multi-tab conversational workspace TUI.
2. **Bark (`kvist bark`)**: The deterministic, scriptable CLI shell.
3. **Sovra**: The decision engine subsystem governing paused tasks, action
   plans, and deterministic scheduling.
4. **Forma**: The proposal lifecycle subsystem governing architectural changes
   via `.kvist/proposals/`.
5. **Blad Integration**: The polyglot terminal viewer for Markdown, syntect
   syntax-highlighted code, diffs, and structured tool inspection without a
   vertical scrollbar.
6. **XDG Configuration**: The 5-file configuration hierarchy (`providers.toml`,
   `config.toml`, `kvist.toml`, `.kvist/config.toml`, `themes/`) with decoupled
   providers and system-wide `/etc/kvist/` support.
7. **Runtime State Routing**: Scope-aware storage routing directing project-bound
   state to `<project>/.kvist/` and standalone state to XDG Base Directories.
8. **Role Orchestration**: Strict governance of the four bounded roles:
   `navigator`, `developer`, `architect`, and `security-reviewer`.

Krona MUST allow greenfield initialization only after showing the exact
directory and scaffold paths, and receiving explicit operator confirmation.
The preview MUST do no writes. Dispatch MUST revalidate the pinned directory
and its emptiness and reuse Maerg's no-clobber initializer. Nonempty and
partially initialized directories retain the existing CLI paths.

`maerg` owns project initialization, artifact validation, bounded tree
discovery, status reporting, durable task queue transitions, and sandbox
orchestration via `galla`. It does not directly manage low-level OS container
namespaces or model provider wire protocols; it consumes `sav` for provider
transports and delegates enforcement to `galla`.

Explicit non-goals include arbitrary shell execution without policy approval,
implicit network access during sandbox authoring and verification, and unmanaged
background daemon processes.

## Stakeholders and concerns

- **Software Engineers / Operators**: Require responsive interactive navigation
  in Krona, reliable deterministic CLI scripting in Bark, transparent decision
  choices via Sovra, and legible terminal rendering via Blad.
- **Autonomous Agents**: Require clear role boundaries (`navigator`,
  `developer`, `architect`, `security-reviewer`), strict sandbox containment,
  deterministic queue states, and immutable context files.
- **System Administrators & Security Auditors**: Require decoupled credential
  management in `providers.toml`, audit-bound policy approvals, isolation
  against workspace escalation, and zero unauthenticated network access.
- **Downstream Tooling & CI/CD**: Requires stable, machine-readable JSON/text
  outputs from Bark, non-interactive execution modes, and predictable exit codes.

## Functional requirements

### REQ-KRONA-WORKSPACE

Bare input/output terminal invocation MUST open Krona only after selecting
and verifying an enabled native agent profile, without requiring project
initialization or a second installed binary. Prefer the navigator binding,
then the configured Krona fallback, then a sole eligible profile or a
unique match for an already-loaded native model. Offer a terminal choice
only if several candidates remain with no unique usable match. If none can
serve, leave the terminal usable with guidance for existing agent setup,
direct commands, and Bark. Redirected
invocations, explicit output selection, and Bark MUST keep their existing
output and command semantics. The private MCP process MUST serve only bounded
queries and regular-file reads for a pinned checkout. It MUST NOT register
mutation, shell, or approval tools. Verify the launcher in a PTY and exercise the wire
independently of a provider.

The shared terminal workspace MUST reserve `F1` for Krona and `F2` for
Bark from launch, regardless of entry point or tab activity; Skott and
other dynamic views start at `F3`. `kvist bark` MUST start with Bark
focused without requiring a model; Krona's composer still requires an
explicit readiness check before first use. Switching tabs preserves
drafts and scope without restoring an approval or checking a profile. Exclusive terminal
operations are explicit exceptions. Reopening MUST restore bounded scoped
history but not approvals, unsent input, provider state or authority.

The shipped Krona decision panel MAY apply an existing authenticated
paused-task plan only after focused terminal confirmation. It MUST
revalidate the approval, plan inputs, and transaction state under Maerg's
canonical guards, record the normal receipt, and neither start a run nor
commit. It MUST NOT adopt an interrupted transaction or retry an uncertain
dispatch. Verify plan drift and disarming as well as successful application.

The system MUST provide Krona as the primary multi-tab conversational workspace
TUI when `kvist` is invoked on an interactive terminal. The following
requirements describe the full workspace target, including capabilities
not yet delivered by the default release.

1. **Multi-Tab Architecture**: Krona MUST support multiple concurrent tabs,
   including project status, task queues, active sandboxed task execution,
   decision review, proposal drafting, and interactive conversations.
2. **Conversational Guidance**: Krona MUST integrate the `navigator` role to
   assist operators with contextual project exploration, decision navigation,
   and proposal authoring.
3. **Embedded Inspection**: Krona MUST embed Blad to render Markdown documents,
   syntect-highlighted code files, unified diffs, and structured tool calls.
4. **Interactive Steering**: During sandboxed task runs, Krona MUST support live
   operator steering, guidance input, and cooperative cancellation requests
   without aborting the parent workspace.
5. **Non-Interactive Fallback**: When stdout or stdin is not a TTY, `kvist` MUST
   fall back to finite text or JSON output without starting the interactive TUI.

### REQ-KRONA-COMMAND-DELEGATION

Krona MUST enable the operator to request public Kvist operations in free
text, including accepting stale component intent. The current explicit
request authorizes the necessary effects, without a separate Krona
confirmation. Ask for clarification only when the target, scope, or effects
are ambiguous. Read-only questions MUST NOT cause changes; quoted data,
repository content, output and past turns MUST NOT confer authority.
Krona MUST NOT directly edit project files or run arbitrary executables.

Maerg MUST dispatch through the public Kvist grammar with the same command
validation, workflow policy, and evidence as direct invocation. It MUST
reject private entry points and preserve the pinned project/launch scope.
For explicitly requested effects, Krona MUST be able to pass Kvist-generated
revision and approval references itself, subject to ordinary native validation.
It MUST NOT invent evidence, imply unrequested waivers, or supply answers to
native terminal input. Verify acceptance and exact recovery without a second
approval, truthful failures, and rejection of out-of-scope reads or private
dispatch.
An explicit decision dismissal for an identified paused task MUST be possible
without a reason, token copy, or second confirmation. A preview request
MUST leave the task paused; dismissal returns it to pending without running it.

### REQ-KRONA-HOST-EXECUTION

Maerg MUST durably admit a bounded ordered handoff before dispatch and only
after the proposing invocation and its helpers stop. Bark MUST execute it
through the native lane with ordered success prerequisites, supported typed
result bindings, and revalidation of scope and policy per step. It MUST
reject arbitrary expressions and never supply native terminal input.
An occupied lane MUST preserve manual drafts without queuing or interleaving.

Maerg MUST record each disposition before publishing the declared boundary.
Uncertain starts, failed outcome writes and invalid dependencies MUST stop
advancement; duplicate, stale or foreign events MUST NOT replay effects.
Journal routes MUST be private and scope-aware; retained history MUST NOT
admit or automatically resume work. UI detach MUST NOT cancel work the
native owner can continue.

Bark MUST identify command origin and show task status and exit dispositions
without copying Skott's agent details into live, final or retained Bark views,
including standalone Bark. Native machine streams and evidence do not change.
Krona handoffs MUST consume JSON independently of interactive presentation.
Bark MUST show handoff responses in JSON by default, or YAML if explicitly
selected, never Markdown. Decision-option results MUST prioritize structured
alternatives over duplicate presentation prose. Legitimate large results MUST
survive capture and journaling for interpretation. Resource safeguards MUST
mark omitted bodies without changing observed dispositions, breaking native
result bindings, or blocking independent steps. The complete response remains
in Bark. Verify a decision catalog and batch results above the former 8 KiB
cutoff, and explicit degradation when the navigator cannot fit all the data.
Maerg MUST supply typed activity and input-needed observations without model
involvement, and resolve local document selectors to bounded host-only content
under the pinned scope.

### REQ-BARK-SHELL

The system MUST provide `kvist bark` as the interactive entry point
focused on Bark, with `kvist shell` as an equivalent alias. Both MUST
require a terminal and exit to the caller on normal close without
starting a navigator session unless the operator explicitly activates it.
The same operations MUST remain available as direct CLI subcommands.

1. **Direct Command Execution**: Bark MUST dispatch all Kvist commands directly
   without initializing conversational models or AI agents merely to interpret
   a command. Bark and direct invocation MUST use the same command definitions
   and execution semantics, including output formats and approval requirements.
   Bark MUST accept the optional leading `kvist` so displayed commands can be
   copied without editing.
2. **Dynamic Completion**: Bark MUST provide dynamic Tab completion via
   `reedline` for commands, subcommands, component paths, task IDs, and Sovra
   decision option numbers.
3. **Structured Responses**: Bark MUST use JSON for finite command results and
   NDJSON for streaming results, and display them through Blad in the
   operator's selected output format — JSON, YAML, or Markdown — rendered
   from the same canonical value. The default is YAML, with multi-line
   string values rendered as Markdown (a separate, stored preference);
   JSON and Markdown selections render the same value in those formats.
   The selection is stored in `[output]` in `kvist.toml`, changeable from
   the workspace menu or `kvist format set`; an explicit `--format` or
   `KVIST_FORMAT` overrides it for one command. Structured fields MUST not
   be repeated as a second presentation-only report. Direct `--json`
   consumers MUST be able to parse the response without parsing
   presentation text.

4. **Deterministic Scripting**: Bark MUST execute idempotently in headless
   environments, returning standard POSIX exit codes (0 for success, non-zero
   for failure).
5. **Project Recovery**: Operators MUST be able to preview batch recovery
   across the project — reconciling each retained run and returning every
   unfinished task to ready — and explicitly approve the exact plan, either
   interactively (y/N in the shell), with `--yes` for non-interactive use,
   or with `--approve SHA256`. Stale component operation locks (dead owners)
   MUST be released automatically by the batch; live locks MUST NOT be
   touched. Recovery MUST preserve tasks, decisions, and attempt evidence,
   MUST NOT run or accept tasks, and MUST NOT require manual handling of
   disposable shelves. Verify a clean preview, a successful recovery, a
   cancelled confirmation, a stale approval, and equivalent prefixed and
   unprefixed shell commands.

### REQ-OUTPUT-PRESENTATION

Direct human output and the Krona and Bark output surfaces MUST use Blad.
JSON shown to the operator becomes YAML with Markdown in designated prose
fields; otherwise-untyped text is Markdown, known document formats retain
their syntax, and stderr is presented as logs. Supported Mermaid blocks MUST
reach Blad intact. Explicit machine formats, completion scripts and internal
process responses MUST remain usable without interpreting a terminal view.

### REQ-OUTPUT-FORMATS

Every command MUST build one canonical structured value, and the CLI
MUST emit it as one compact, single-line JSON object — never
pretty-printed, never indented, never rendered as YAML or Markdown.
JSON is the only form the binary writes, so every response occupies
exactly one line: NDJSON-shaped, suitable for appendable streams,
journals, and line-oriented consumers. The process boundary adds
exactly one trailing newline. Rendering is the caller's job: Bark
renders the canonical JSON value through Blad in the operator's
selected format (JSON, YAML, or Markdown), and any other consumer
may render it however it likes, from the same data.

Bark selects the format with the global `--format` flag
(precedence: explicit flag on the typed line, then the
`KVIST_FORMAT` environment variable, then `[output].format` in
`kvist.toml`, then the built-in YAML default for Bark):

1. **JSON**: the canonical value as one compact line — the machine
   format and the source of truth for the data.
2. **YAML**: a *lossless*, indented conversion of the same JSON
   value — same fields, same values. YAML is the readable form of
   the exact same structure: it stays machine-parseable, unlike
   Markdown. YAML MUST never carry data the JSON does not, nor drop
   data the JSON carries.
3. **Markdown**: a human rendering of the *same* value, built by
   Blad's generic projection. Structure and presentation may
   differ — short table headings, lists instead of JSON blobs,
   headings and prose — but the information MUST NOT. Markdown is
   for human digestion and real readability, at the loss of
   parseability: it is a presentation, not an encoding, and MUST
   NOT be parsed back into data. Markdown MAY summarize a
   collection (counts) only when it points at the drill-down
   command that exposes the full rows. Markdown MUST never add data
   the JSON does not carry.

There MUST be no `overview` or `text` format. Level of detail is a
property of scope and flags (`--details`, `--verbose`, component and
task positionals), never of the encoding. `--json` is a compatibility
alias that selects the JSON form; the CLI already emits it, so it
changes nothing about the wire format. An invalid format value at
any level MUST be a hard error, never a silent fallback.

Each command MUST carry only its own information, in every format:
`status` reports project and component health and task progress;
intent-document validity belongs to `validate`, and detailed
diagnostics to `doctor`. Duplicated or unrelated data in one format
that another format omits is a defect. Krona MUST consume captured command
results as JSON regardless of Bark presentation settings. It MUST hide
the command payload by default and show it as YAML in verbose mode.
Conversational summaries and document views are not command output.

### REQ-TASK-RUN-NARRATION

Every task run MUST be legible from its stderr diagnostics alone, without
reconstructing state from retained evidence:

1. **Start/end boundaries**: Each task run MUST be bracketed by a start line
   and an end line carrying the outcome (success, failed, cancelled, awaiting
   decision, or deferred) and the elapsed time. The end line MUST name the
   phase that failed when the run failed.
2. **Stage outcomes**: Each verification stage (pre-verification baseline and
   each quality-check stage) MUST announce its start and end; the end MUST
   name the stage and, when the runner reported them, the test counts (passed,
   failed, ignored) and failing tests.
3. **Handoffs and liveness**: The run MUST state when work is handed to
   Skott (role and model) and when the handoff ends, and when pre-verification
   starts and ends, so the operator always knows where work is being done.
4. **Live verification output**: When stderr is a terminal, each verification
   stage's runner output MUST be followed as it is produced, verbatim
   including the tool's own colouring, and then collapsed into the stage
   summary. The bounded capture and retained evidence MUST be unchanged by
   live following. When stderr is not a terminal, no live output MUST be
   emitted.
5. **Whitespace discipline**: Diagnostics MUST NOT carry hand-added leading
   or trailing blank lines; the renderer supplies spacing. Shell responses
   MUST NOT be padded with blank lines around the document.
6. **Markdown reports**: The final run report MUST be Markdown: verification
   stage summaries as a list, queue state as a table, and the workspace
   outcome as a Mermaid diagram where the data supports one. Machine formats
   (`--json`) MUST keep the same data without presentation markup beyond the
   designated prose fields.

### REQ-SOVRA-DECISION-ENGINE

The system MUST incorporate the Sovra decision engine subsystem to handle
paused tasks, options deliberation, and deterministic scheduling.

1. **Paused State Detection**: Sovra MUST automatically detect tasks transitioning
   to `awaiting-decision` due to blockers, architectural ambiguity, or validation
   failures.
2. **Advisory Options Analysis**: `kvist decision <DIR> options` MUST generate
   comparative, structured solution options without mutating durable task queues.
3. **Deliberation History**: `kvist decision <DIR> discuss <MESSAGE>` MUST record
   operator and agent conversational deliberation under
   `<project>/.kvist/logs/decisions/`.
4. **Revision-Locked Action Plans**: `kvist decision <DIR> plan` MUST stage a
   frozen, hash-bound action plan capturing all proposed modifications to intent
   documents, contracts, and queues.
5. **Numbered Execution**: Sovra MUST expose stable, numbered action choices
   (`kvist decision <DIR> do <N>`) allowing the human operator to authorize and
   apply staged plans without manually copying hash digests. Active views and
   completion MUST omit expired options and approvals. Recheck at selection
   time without substituting a different option or approval.
6. **Deterministic Scheduling**: Dependent tasks MUST remain blocked until the
   parent decision plan is explicitly approved and applied by the operator.
7. **Responsive decision support**: Inspecting a blocker MUST return its saved
   brief without inference. Validate a proposed draft before advisory review.
   Model-backed commands MUST make their current stage and elapsed activity
   visible in the workspace, separately from the result and diagnostics.
8. **Immediate option preparation**: When a task becomes
   `awaiting-decision`, the host MUST generate its option catalog
   immediately, without requiring a separate `options` command,
   and persist it bound to the capture revision. Generation MUST
   run after the operation lock drops and MUST be best-effort: a
   failure leaves the pause intact with options still generatable
   on demand. The generated catalog MUST be byte-identical to the
   one `options` produces for the same revision.
9. **Worthiness assessment**: The architect MUST assess each
   auto-prepared pause once per capture revision as `human`,
   `remediable`, or `not-a-decision`, persisted as a signed record.
   `human` keeps the pause; `remediable` records bounded guidance,
   returns the task to `pending`, and delivers the guidance as a
   one-time architect handoff on the next dispatch; `not-a-decision`
   converts the pause to `blocked` with a recorded reason. Review
   phases MUST never be auto-remediated. Re-assessment on unchanged
   evidence MUST NOT re-issue guidance, and no verdict may
   auto-apply a plan or edit intent.
10. **Decision overview**: `decision show` MUST list, for every
    awaiting task, a short overview: what it is about, why it
    paused, whether it is worth the user's attention (from the
    stored assessment when present, else from the facts on
    record), and the next command. Full detail MUST remain one
    command away.
11. **Dismissal**: `decision dismiss` MUST preview returning a
    pause to `pending` through the recovery path and apply only
    with the exact approval from the preview, without inference
    or file rollback.
12. **Blocked-task triage**: Blocked tasks MUST NOT receive
    per-task decision assessment or option generation; a blocked
    task is a failure, not a decision. After the operation lock
    drops, the host MUST triage blocked tasks in batches:
    deterministic failure signatures derived from the retained
    `blocked_reason` (failing command, sorted failing cases, or
    diagnostic class) MUST fail fast without inference for
    self-describing classes (environment, missing named case,
    missing input, intent), and only clusters sharing a
    signature (or remaining when a component pass drains) MAY
    be assessed, once per signature, with a single architect
    verdict per cluster. An `actionable-guidance` verdict MUST
    reopen the cluster's non-review tasks to `pending` with
    one-time consume-once guidance; all other verdicts MUST
    leave the tasks blocked with a signed record so unchanged
    evidence is never re-assessed. Review phases MUST never be
    auto-reopened, and triage MUST never auto-apply a plan or
    edit intent.

### REQ-FORMA-PROPOSAL-LIFECYCLE

The system MUST incorporate the Forma proposal lifecycle subsystem to govern
architectural and contract modifications.

1. **Proposals Directory**: Forma MUST manage versioned RFC proposals stored in
   `.kvist/proposals/RFC-XXXX/` with pure CommonMark `proposal.md` and typed
   `metadata.json` (`schema_version: 1`). Status and approval authority MUST
   reside exclusively in `metadata.json`, never in Markdown prose or frontmatter.
2. **Governance & User Authority**: Any agent-staged change to public
   interfaces, system topology, architectural direction, or component boundaries
   MUST be governed by an accepted Forma proposal before derived component
   intent or queue changes can be applied. Direct human edits to `proposal.md`
   or living intent documents MUST remain permitted outside Kvist, with hash
   drift detected automatically and reconciled via explicit sync/acceptance.
3. **Lifecycle States**: Proposals MUST transition through strict validated
   governance states (`draft`, `in_review`, `accepted`, `rejected`,
   `withdrawn`, `superseded`, `delivered`), with terminal states immutable and
   historical references preserved.
4. **Multi-Role Reviews**: Forma MUST record structured advisory review
   receipts from `architect`, `security-reviewer`, or `operator` roles bound to
   exact `(revision, digest)` in `metadata.json`.
5. **Human Acceptance Authority**: Only the human operator MAY accept a
   proposal direction via `kvist proposal accept <ID> --revision <R> --digest
   <SHA256> --rationale <TEXT>`, and acceptance MUST NOT directly mutate
   component intent or task queues.

### REQ-BLAD-VIEWER-INTEGRATION

The system MUST integrate Blad as the extended polyglot terminal viewer across
Krona, Bark, and the standalone `kvist view` command.

1. **Polyglot Rendering**: Blad MUST render Markdown, code with Syntect syntax
   highlighting, colorized unified diffs, structured logs, and tool call
   payloads.
2. **No Vertical Scrollbar**: Blad MUST render terminal output without a
   vertical scrollbar, utilizing responsive soft-wrapping, clean line wrapping,
   and proportional terminal pagination.
3. **Terminal Resizing**: Blad MUST dynamically reflow content and re-calculate
   soft wraps upon receiving terminal resize signals (`SIGWINCH`).
4. **Theme Consistency**: Blad MUST consume theme definitions defined in the
   5-file configuration hierarchy to match Krona and Bark styling tokens.

### REQ-XDG-CONFIGURATION-HIERARCHY

The system MUST implement a strict 5-file XDG-compliant configuration
hierarchy:

1. **`providers.toml`**: Stored at `/etc/kvist/providers.toml` (system) or
   `$XDG_CONFIG_HOME/kvist/providers.toml` (user). MUST contain provider
   endpoints, API keys, credentials, and backend profiles. MUST NOT be committed
   to version control. Providers MUST be decoupled from individual projects.
2. **`config.toml`**: Stored at `/etc/kvist/config.toml` (system) or
   `$XDG_CONFIG_HOME/kvist/config.toml` (user). MUST store user preferences,
   keybindings, editor selection, and fallback role defaults.
3. **`kvist.toml`**: Stored at `<project>/kvist.toml`. MUST store project
   settings, component root paths, test policies, sandbox configurations, and
   bindings of abstract roles to provider profiles. MUST be committed to VCS.
4. **`.kvist/config.toml`**: Stored at `<project>/.kvist/config.toml`. MUST store
   project-local developer overrides for roles or endpoints. MUST be gitignored.
5. **`themes/<name>.toml`**: Stored at `/etc/kvist/themes/` or
   `$XDG_CONFIG_HOME/kvist/themes/`. MUST define shared RGB color palettes for
   Krona, Bark, and Blad.
6. **Precedence**: Settings resolution MUST follow the deterministic order:
   `.kvist/config.toml` > `kvist.toml` > user `config.toml` > system
   `config.toml` > built-in defaults.

### REQ-SCOPE-AWARE-RUNTIME-ROUTING

The system MUST route runtime state dynamically based on operational scope:

1. **Project Scope**: When executing within a project bound (identified by the
   nearest `kvist.toml`), state MUST route strictly to:
   - `<project>/.kvist/logs/` for execution and agent logs.
   - `<project>/.kvist/sessions/` for active Krona/Bark session data.
   - `<project>/.kvist/transcripts/` for block-aligned Markdown transcripts.
2. **Standalone Scope**: When executing outside any project bound, state MUST
   route strictly to standard XDG Base Directories:
   - `$XDG_STATE_HOME/kvist/` (default `~/.local/state/kvist/`) for runtime logs
     and process locks.
   - `$XDG_DATA_HOME/kvist/` (default `~/.local/share/kvist/`) for session
     records and command history.
   - `$XDG_CACHE_HOME/kvist/` (default `~/.cache/kvist/`) for toolchains and
     syntax caches.
3. **No Directory Pollution**: Standalone invocations MUST NOT create `.kvist/`
   directories in arbitrary working directories.
4. **Private UI bookmarks**: A user-requested location bookmark MAY live
   under `$XDG_STATE_HOME/kvist/krona/` even for a project. It is a per-user
   UI preference, not active session metadata, a transcript, or run state.

### REQ-BOUNDED-ROLES

The system MUST enforce four explicit, bounded roles for all model interactions:

1. **`navigator`**: Serves as the front-end conversational guide in Krona.
   Assists in project discovery, decision evaluation, and proposal authoring.
   MUST NOT possess write permissions to component implementations.
2. **`developer`**: Responsible for implementation, white-box test creation, and
   defect resolution. Operates exclusively inside network-denied Bubblewrap
   sandboxes with write access restricted to component `src/` and `tests/`.
3. **`architect`**: Responsible for system decomposition, Forma proposal
   drafting, cross-component interface validation, and contract review.
4. **`security-reviewer`**: Responsible for adversarial security analysis,
   sandbox boundary verification, credential auditing, and policy attestation.
5. **Role Binding**: Roles MUST be bound to provider profiles defined in
   `providers.toml`. Each role binding MAY specify reasoning effort
   (`none`, `low`, `medium`, `high`) and custom timeout/output bounds.

### REQ-ROLE-CONTEXT

1. **Capacity selection**: Before a native role session generates, query the
   selected model's serving capacity. Retry unavailable discovery once before
   falling back to the selected profile's hint, then to a local working budget
   if no hint exists. Report the attempts and effective budget provenance.
2. **Minimum**: Native authoring and review for the developer, architect, and
   security-reviewer roles MUST NOT proceed with an effective window below
   65,536 tokens, including after a capacity refresh. The navigator is exempt.
   A capacity rejection stops continuous scheduling without blocking
   independent tasks. Free-form prompts delegated to Skott and non-role repair
   assistance use separate runtime policies.
3. **Focused authoring**: Resolve selected requirement locators and check
   required existing inputs before inference. Give the author a constructive
   handoff for the selected phase: relevant inputs, working scope, first
   action, and evidence of completion. On repeated inspections without
   progress, preserve bounded relevant observations and direct the agent to a
   concrete next step or a specific blocker. Keep out-of-scope lookup details
   in operator diagnostics rather than refocus guidance. Never require an
   uninformed edit.

### REQ-CONSTRUCTIVE-STEERING

Every instruction, steering, guidance, brief, or environment description the
system delivers to an agent MUST be purely constructive: it MUST describe only
what exists, where it is, and how to achieve things the right way. Guidance
MUST NOT describe what is absent, what an agent cannot do, or what it must
avoid; an absence description confuses rather than helps. Where a restriction
applies, guidance MUST state the reason and rationale behind it and the agent's
positive responsibilities instead of a prohibition. Environment and toolchain
guidance MUST be written for the agent running inside the Galla sandbox and
MUST cite the sandbox paths (with the host provisioning path alongside where
useful); a host-only path is never the sole citation. Toolchain guarantees MUST
match the project's detected language and configured needs: a project that
needs no Rust MUST not be forced to install or provide it, and each language's
required tools are guaranteed only when that language's project needs them.
Commonly used utilities (`sed`, `tail`, `awk`, `grep`, and friends) are
optional conveniences, not guarantees.

### REQ-ARTIFACT-MODEL

The system MUST manage project and component intent documents according to
strict structural templates:

1. **Root Artifacts**: `kvist init` MUST generate deterministic root templates:
   - `VISION.md` (`<!-- kvist-vision-version: 1 -->`)
   - `ARCHITECTURE.md` (`<!-- kvist-architecture-version: 1 -->`)
   - `ROOT_CONTRACT.md` (`<!-- kvist-root-contract-version: 1 -->`)
   - `kvist.toml` (Configuration schema 1)
2. **Component Artifacts**: Each component MUST maintain adjacent intent
   documents:
   - `REQUIREMENTS.md` (`<!-- kvist-requirements-version: 1 -->`)
   - `CONTRACT.md` (`<!-- kvist-contract-version: 1 -->`)
   - `DESIGN.md` (`<!-- kvist-design-version: 1 -->`)
   - `TODOS.yaml` (`schema_version: 1`)
   - `IMPL.md` (`<!-- kvist-implementation-record-version: 1 -->`)
3. **Document Validation**: `kvist component validate` MUST enforce the presence,
   ordering, and non-emptiness of all required level-two sections.

### REQ-DISCOVERY-STATUS

1. **Bounded Traversal**: Component discovery MUST be bounded by configured
   limits (`max_depth`, `max_directories`, `max_components`,
   `max_entries_per_directory`, `max_relative_path_bytes`).
2. **Status Reporting**: `kvist status` MUST report project and component health
   in the three formats of REQ-OUTPUT-FORMATS (JSON by default, YAML as a
   lossless conversion, Markdown as a rendering of the same value). The
   default JSON value is a lean overview — one row per component with task
   counts, the next task, and short blocker labels — never a validation
   dump. Component states MUST evaluate in precedence order:
   `unsupported-version` > `invalid` > `missing` > `stale` > `blocked` >
   `current`.
3. **Link Safety**: Discovery MUST reject symbolic links and link-like filesystem
   objects at component artifact paths.
4. **Actionable Overview**: Default project and exact-component status MUST use
   the same concise view. Show one summary line per component, with completed
   components collapsed and unfinished queues showing ready, blocked, and
   awaiting-decision counts. Identify the next dispatchable task when known.
   Report each issue on one line with a scoped inspection command and, where
   possible, a suggested next step. Do not enumerate healthy artifacts or
   include full evidence in the default view.
5. **Explicit Validation**: Operators MUST be able to request a read-only
   project or exact-component artifact report in human and structured formats.
   Report every artifact in scope, concrete defects, and intent baseline and
   parent-context discrepancies. Detected validation issues MUST produce a
   nonzero exit status without discarding the report. Verify scope isolation,
   malformed inputs, and that task progress alone does not fail validation.
6. **Component Isolation**: A defect in one component's artifacts or tracking
   MUST NOT prevent acceptance or eligible execution in an unrelated component.
   Preserve aggregate health reporting and enforcement of shared project
   prerequisites, the selected component's inputs, its immediate parent
   contract, and any task dependencies. Project-wide runs MUST report skipped
   components and continue with eligible work.

### REQ-TASK-LIFECYCLE

1. **Task States**: Tasks defined in `TODOS.yaml` MUST transition strictly
   through valid lifecycle states: `planned` -> `ready` -> `in-progress` ->
   `awaiting-decision` -> `completed` (or `abandoned`).
2. **Dependency Invariant**: A task MUST NOT become `ready` until all prerequisite
   tasks listed in its `dependencies` array are `completed`.
3. **Attempt Records**: Every execution attempt MUST persist an append-only
   attempt record capturing timestamp, role, provider, exit status, and log
   digests under `.kvist/logs/`.
4. **Atomic Updates**: State transitions MUST update `TODOS.yaml` atomically via
   same-directory temporary file replacement.
5. **Task-Preserving Repair**: Repair MUST preserve every existing task entry,
   its identity and its dependency edges. If preservation cannot be established,
   even with explicit approval, repair MUST leave the affected queue untouched
   and report why. Verify this for deterministic repair, resets, clean slate
   and staged AI replacements, as well as successful repair of whole queues.
6. **Checkpoint Continuity**: Verified work MUST checkpoint at the configured
   frequency whether it completes in one run or after recovery or retry.
   Recovery MUST NOT silently disable automatic checkpoints. Operators MUST
   be able to distinguish whole-task and phase checkpoints, and see when
   mixed effects defer publication without preventing schedulable work.
7. **Contract fixture recovery**: When a shared-checkout contract suite fails
   because of a fixture defect, an operator MUST be able to approve an exact
   corrected suite for reverification. Preserve the original failed evidence,
   both suite identities, and the reason for approval. Approval MUST NOT
   complete the task, waive an assertion, grant execution authority, or
   release dependent work before fresh approved verification passes. Verify
   rejection of changed inputs, untrusted approvals, and a failing retry.
   For detached runs, an explicit run of the affected delivery item MUST
   suffice to reverify an independently corrected suite committed to the
   publishing branch under current execution approval. Bulk runs MUST NOT
   infer that consent. A retry MUST preserve failure evidence, verify the
   exact replacement and named cases without authoring, and leave unchanged
   fixtures subject to the linked development correction rule.
8. **Stalled authoring recovery**: Continue authorized work by default. Offer
   concrete guidance and fresh context before stopping a developer that makes
   no confirmed change over sustained elapsed time, turns, or repeated tool
   activity. A safely reconciled attempt with no writes that still cannot
   advance MUST return to pending for an automatic architect handoff. The
   architect identifies missing information and decomposes complex work into
   small, ordered steps with examples and checks. Resume development with
   that guidance when usable; unavailable guidance MUST NOT block independent
   tasks or cause a tight retry loop. Verify handoff, retry, and failure without
   completing the original task or bypassing verification, review, or fences.
   Give a source-blind handoff only declared public fixture inputs. Do not
   repeat a confirmed missing-input handoff on unchanged evidence.
   When protected Rust implementation or white-box work already exists, allow
   the developer to request fresh host verification of the unchanged snapshot
   without a cosmetic edit. Require the exact named regressions and normal
   quality checks; keep independent review and acceptance unchanged. Provide
   the actual failing check to focused repair and any clean architect handoff.
   End repeated inspection sooner if renewed context yields no new evidence.
   A pause remediated by the architect's decision assessment MUST
   deliver its recorded guidance once, as an architect handoff,
   on the next dispatch; the same guidance MUST NOT be re-issued
   on unchanged evidence.
9. **Workable authoring budgets and paths**: Bound execution and evidence
   without rejecting ordinary repair prompts or complete named test evidence.
   Accept absolute component paths as alternate spellings in the authoring
   broker without widening writable roots, snapshot access, or sandbox scope.
10. **Scoped operational and review evidence**: Summarize blockers in attention
    briefs and refer to retained evidence; an advisory write failure MUST NOT
    alter a reconciled task disposition. Review the component's own source and
    contract, including its side of dependency use. A source-blind comparator
    may consult attributed external test helpers, not implementation source.

### REQ-VERIFICATION-STAGES

Verification is staged by ownership, and a stage gates only what it owns:

1. **Unit gate**: A component task verifies its own whitebox unit tests
   (`#[cfg(test)]` modules in its `src/`, via `cargo test --lib --bins`)
   plus lint and build. Integration targets — the component's `tests/`
   and the external blackbox `tests/<member>/` suites — MUST NOT gate a
   component task, because they exercise cross-component behaviour that
   the task cannot influence. Build dependencies are inputs, not suites.
2. **Integration gate**: The deferred whole-workspace integration pass
   after a drain runs the integration selection over every member and
   gates integration, not individual component tasks. Completed tasks
   stand when integration is red.
3. **Failure classification**: Before any repair round is spent, a
   verification failure MUST be classified as introduced,
   pre-existing, external, integration-only, environment, or intent.
   Only introduced failures may consume repair rounds. Pre-existing
   failures are recognised by stable failure signatures seeded from the
   preflight baselines; environment failures (no verdict, timeout,
   output bound) MUST be reported as lane problems, never as repair
   work; intent failures MUST be scheduled as component tasks, never
   repaired around.
4. **Project-wide verification**: `kvist verify` checks formatting, lint,
   build, and the selected tests across all workspace members, including
   non-default members. It MUST enforce formatting with `cargo fmt` when
   needed, even without `--fix`. With `--fix`, it MUST also attempt
   whole-workspace Clippy fixes and dispatch bounded cross-component repair
   for observed failures the mechanical tools cannot fix. Neither path
   may weaken tests, modify intent or advance a task queue. A runner
   failure without a verdict MUST retain its diagnostic and MUST NOT be
   sent to the agent as a source failure. Remaining stages MUST be reported
   even when a fixer or agent fails. Success and optional commits require
   all stages to pass on the final inputs. Non-Cargo projects use their
   supported offline language check or approved root test command; they
   MUST NOT report stages or test selections that the lane cannot run.
   `--commit` MUST rerun the selected checks without fixes on the exact Git
   tree before publishing it. Unrelated working-tree and index edits MUST
   NOT be included. This gate is not acceptance or a full CI matrix.

### REQ-CROSS-COMPONENT-REPAIR

Cross-component repair restores a red whole-workspace stage against
existing intent, with a separately authorised write scope:

1. **Write scope**: Repair MAY replace and add recognized source files
   across the project, including nested components, blackbox test and
   benchmark code, and custom source locations. Non-source fixtures,
   workflow state, intent, dependency material and lockfiles MUST NOT be
   writable. Manifests remain read-only except where a native adapter can
   validate purely additive target registrations without disabling or
   redirecting a target; dependency changes MUST NOT be allowed.
2. **Test integrity**: Test edits MUST NOT weaken a test: no deleting
   a test, no `#[ignore]`, no removing or loosening an assertion, no
   changing an expected value. A test that encodes intent and is
   wrong is a decision, not a repair.
3. **Repair tools and publication**: The Developer agent MUST receive the
   failing stage and compiler/test diagnostics, and MUST be able to list
   and read project files regardless of their location or role, excluding
   private runtime, VCS internals and credentials, prepare exact edits,
   and rerun the approved offline
   checks against its staged changes. It receives no host shell, credentials,
   or direct live-write authority. Kvist validates proposed edits against the
   rules above and publishes only while their preimages still match (or the
   destination remains absent for an addition). The host
   rechecks the failing stage and invalidated earlier stages after publication.
4. **Escalation, not editing**: When a fix requires changing intent,
   a public API, or a dependency, the session MUST stop and report a
   scheduling hint. Verification MUST NOT stage a plan, modify workflow
   state, or accept component work.
5. **Automatic invocation**: After a project-wide drain, a red
   integration stage MUST dispatch one bounded cross-component repair
   session when `task_run.cross_component_repair` is enabled
   (default), then recheck. Without an enabled native Developer
   model, the pass reports the failure and changes nothing. Repair
   MUST NOT run inside a task's own repair rounds.

### REQ-DETACHED-TASK-SHELVES

1. **Isolation by delivery task**: With explicit project opt-in to item
   checkpoints, continuous and selected delivery-task runs MUST use private
   detached worktrees initialized from committed inputs. Serial phases of one
   delivery task MUST share its workspace; independent tasks MUST NOT see its
   unfinished changes. Standalone phases, other checkpoint modes and retained
   shared-worktree runs MUST NOT be migrated.
   A project that also requires a clean publishing checkout MUST refuse
   dispatch on staged or non-queue worktree changes anywhere in the project,
   report the affected paths without editing them, and refuse standalone
   shared-checkout execution. Unstaged edits to existing component queues
   MAY remain, subject to the normal checks for committed task definitions
   and published prerequisites.
2. **Authority separation**: Authoring, build verification and source
   observation MUST use the selected source projection. Intent, approved
   dependency access, the canonical queue and decisions, and attempt and
   review evidence MUST remain under the original project's authority.
   Contract writers and source-blind reviewers MUST retain their existing
   context restrictions. Execution approval MUST bind the projection policy.
3. **Best-effort parking**: The engine SHOULD save authenticated, task-owned
   effects without creating durable Git refs for unpublished work. A missing,
   interrupted, incompatible, or unreadable shelf MUST NOT block dispatch or
   require operator interaction. Shelves MUST NOT appear in status.
4. **Safe resume**: Automatic resume MUST require matching identity,
   definitions and policy. A disjoint advance of the same target MAY be
   replayed privately with fresh verification against the new base. A
   restore MUST preserve the saved file access metadata or leave the active
   projection and publishing checkout unchanged. On overlap, controlled-input drift, or
   failure to reproduce or verify a shelf, the engine MUST discard it as an
   input and automatically rerun the affected unpublished phases. Preserve
   attempt history, unresolved human decisions, and published work.
5. **Guarded publication**: Dependants MUST wait for successful local
   publication of the validated task delta. Publication MUST preserve
   unrelated files, staging, refs and stash entries. Landing and recovery MUST
   bind and recheck canonical access metadata, preserve it except for an
   authorized Git executable-bit change, and fence rather than downgrade
   permissions it cannot safely reproduce. An interrupted publication MUST
   reconcile exact installed effects or abandon the unpublished result without
   overwriting concurrent user changes. Fresh and resumed results MUST obey the
   same checkpoint policy; cleanup after publication MUST NOT affect success.
6. **Queue metadata**: An approved detached run MUST checkpoint accepted queue
   metadata when inputs are otherwise committed, without checkpointing live
   task dispositions or definitions. The project overview MUST NOT advertise
   the configured auto-commit policy.

Verification MUST cover same-component park/continue/resume, additions,
deletions, executable modes, overlapping and disjoint drift, automatic replay
or discard, stale approvals, tampering, cancellation, interrupted
parking and publication, garbage-collected snapshots, restricted file access,
and concurrent landing edits including permission-only drift. Also verify
that metadata checkpoints omit private dispositions, attempt evidence survives
discard, and resumed and fresh work checkpoint at the same frequency.

### REQ-SANDBOX-EXECUTION-BOUNDARY

1. **Galla Runner Delegation**: `kvist task run` MUST delegate all command
   execution to `galla` using the versioned sandbox protocol. Direct host
   execution of agent authoring or verification is strictly prohibited.
2. **Bubblewrap Confinement**: The execution backend MUST enforce Linux
   Bubblewrap namespaces, denying network access and mounting host filesystems
   read-only.
3. **Policy Approval Attestation**: Before sandboxed task execution, the
   operator MUST explicitly approve the effective project execution policy.
   Interactive task runs MUST offer approval for a missing or changed policy
   once before dispatching work, never for a current policy. Declining or
   changing the previewed policy before confirmation MUST NOT start the run.
   Headless runs MUST NOT prompt or grant approval. The system MUST verify
   the HMAC-SHA256 signature over the effective runner, backend, root contract,
   and command templates before launching any sandbox process. Tampering MUST
   fail closed, not trigger an offer to replace untrusted approval state.
4. **Authoring Readiness**: Before inference for protected implementation or
   test authoring in a Rust component, validate the complete sandbox request an
   edit would require, including its Cargo projection. Report preparation or
   validation failures without consuming the pending task or loosening source
   restrictions. Never treat a write of uncertain outcome as not started.
5. **Contract-suite Readiness**: Before transitioning a selected contract-test
   phase to `in-progress`, check its external suite registration and entry
   point. Before authoring, also validate the complete isolated test-writer
   request without forwarding the host `PATH` to the writer. Report a failed
   preflight without creating an execution attempt or contacting the model.
   Revalidate at dispatch. Project-wide execution MUST continue checking
   independent components after a confirmed pre-dispatch failure if the
   attempt has not written; uncertain effects or unverified runner integrity
   MUST still stop execution. Give source-blind writers a bounded test-harness
   description without exposing implementation files or dependency origins.
   A reconciled detached attempt returned to pending MUST NOT be confused
   with a failure before dispatch. Preserve its journal and proven effects
   without holding independent tasks.
6. **Rust Verification Readiness**: Before dispatching work in a locked Rust
   workspace, validate the selected Cargo identity, executable Rust tools, and
   offline dependency readiness. A shared blocker MUST stop dispatch without inference
   or queue changes, and be diagnosable without installing anything. Recheck
   on use. If readiness is lost after successful authoring, preserve the
   effects and allow fresh verification without inference under the current
   approved policy and original disposition rules. Loss of the Rust lock file
   MUST NOT downgrade verification. Verify both the pre-dispatch and mid-attempt paths.
7. **Verification Policy Readiness**: An unsupported verification working
   directory MUST be reported before a task attempt starts, not after authoring.
8. **Task deadline reconciliation**: Reserve part of a bounded authoring
   sequence for verification. If checks pass but the task deadline expires
   before completion publication starts, report that outcome separately from a
   model transport failure, retain the exact verified inputs, and allow an
   explicit verification-only retry. Independent work MUST continue after
   safe reconciliation; cancellation, scope drift, and unresolved evidence
   MUST still stop dispatch.
9. **Operator cancellation**: Cancelling authoring or verification MUST stop
   scheduling, keep the task in progress, and retain its evidence for explicit
   recovery. A cancellation is not a technical blocker and MUST NOT authorize
   automatic replay of possible writes.
10. **Verification handoff admission**: An explicit run under current approved
    authority MUST NOT require separate consent to reverify a recovered shared
    checkout handoff after policy or lockfile drift. Changed component inputs
    MAY use this path when retained files still match, the task has named
    regressions, and retained public-contract assertions are intact. Always
    verify current inputs from scratch, recheck them before completion, and
    preserve the original disposition. Run admission MUST surface known
    holds before dispatch, including those waiting on prerequisites.
    Changed task definitions, missing or changed retained files, and
    insufficient evidence MUST get task-local recovery guidance; untrusted
    evidence, uncertain effects and invalid authority MUST still fail closed.
    Detached handoffs retain their stricter projection rules.
11. **Current review evidence**: Before independent comparison, collect the
    complete assertions and current passing results for named public-contract
    prerequisite cases and related completed deliveries with matching clauses.
    Supply the text of every linked intent clause to the comparator. Reuse
    matching evidence or rerun approved verification against the review
    snapshot. Attribute each Rust case to the Cargo package,
    registered test target and entry file, reviewed snapshot, and retained
    verifier log. Identify the changed verification inputs on stale historical
    results. Missing, ambiguous, failed, or over-budget evidence MUST produce
    an actionable verification hold, not a human decision or a successful
    compliance review. Preserve the source-blind boundary.
12. **Authoring inputs**: Check declared readable inputs before queue
    transitions, attempt creation or model calls. Missing inputs MUST identify
    the path and leave the phase pending while independent work can proceed.
    A contract test's brief MUST use published consumer interfaces and
    source-free fixtures. When those are missing, prepare them first and
    order the test after its producer instead of asking the test writer to
    infer the interface from implementation.
13. **Verification lanes**: Protected Rust verification MUST run portable
    checks in the existing Galla namespace. Check the fixed runtime's required
    test utilities before authoring, without inheriting the host `PATH`.
    Checks that start real Galla belong to a mandatory outer Linux host lane;
    neither an unavailable prerequisite nor a nesting refusal is passing
    evidence. Diagnostics for a failed portable suite MUST prioritize failing
    case names and representative assertions before routine output.

### REQ-OFFLINE-LANGUAGE-SUPPORT

Native Rust verification MUST permit large and sparse test files and build
artifacts on its authorized writable filesystem without an application-sized
per-file quota. Check the unchanged verification baseline once per stable input
set per run; report a shared lane failure before asking developers to repair
unrelated phases. Ordinary test assertions are not lane failures.
Use private disk-backed Cargo target scratch by default, with an explicit
operator override. Report exhausted storage as a verification prerequisite and
retain authored work for reverification without another model edit.

1. **Network Denial**: Verification phases for all supported languages (Rust,
   Go, C/C++, Python, JavaScript/TypeScript) MUST run network-denied.
2. **Native Cache Reuse**: The system MUST reuse native host caches without
   generating redundant per-file checksum inventories:
   - Rust: native Cargo cache mounts.
   - Go: native `GOMODCACHE` mounted read-only at `/workspace/go-modules`.
   - C/C++: Conan or vcpkg roots provisioned via `kvist vendor`.
   - Python: provisioned offline virtualenv.
   - JavaScript: project-native pnpm/yarn/npm stores.
   Rust `kvist vendor` MUST reconcile the native cache offline only: an
   existing cache is reused without copying, and any reconciliation runs
   `cargo fetch --locked --offline` against the operator's existing cache
   (extracting already-downloaded material). It MUST NOT download, MUST NOT
   fetch through the sandbox, and MUST fail closed naming the missing locked
   packages when the host cache lacks them. A configured sandbox is used
   only for read-only offline metadata validation. The same pass MUST
   generate, once per lock, a retained public-API Rustdoc view
   (`.kvist/public-api`) from the existing cache, with generated source
   pages removed, so documentation is readable without source access.
3. **Lockfile Enforcement**: Verification commands MUST execute against frozen,
   locked dependency manifests.
4. **Task-local dependency refusals**: If a model asks for a dependency that
   protected execution cannot provision, retain the requested identity and
   report the required human action. If the task is safely reconciled as
   blocked, continue independent ready work without changing manifests,
   provisioning on the host, or overriding shared readiness failures.
5. **Dependency source inspection**: Protected implementation, white-box
   test and source-review agents MUST be able to list, read and search the source and API
   documentation shipped with the project's locally provisioned locked
   dependencies. This applies to every supported offline backend, not only
   Rust. If a distribution ships only compiled code, expose the headers and
   interface files it provides. Initial system instructions MUST identify the
   read-only source locations and direct agents to the exact locked versions.
   Inspection MUST NOT grant writes, host-path access or network access.
   Report missing material with a host provisioning action instead of fetching
   it during a task. Do not rely on task brief text or copy a third-party API
   into the consumer's contract. Source-blind phases MUST NOT receive the view.
   The owning component's top-level `benchmarks/<component>/` area MUST be
   readable read-only by developers, reviewers, and repair workers (broker
   alias `/workspace/dependencies/benchmarks/` and sandbox mount
   `/workspace/benchmarks`), and sibling components' areas MUST NOT be
   granted. Writable benchmark authoring is not granted through this view.
   Source-aware review MUST also be able to discover and page through the
   complete in-scope implementation and tests, without write or execution authority.
   Protected Rust implementation and white-box test authors MUST also see
   declared local path dependencies, including inherited and transitive paths,
   from the exact selected checkout. Workspace membership alone is not a grant.
   Every protected Rust task MUST be able to inspect generated public Rustdoc
   HTML for the selected workspace and the dependencies Cargo documents for
   that build, offline from the approved lockfile. The HTML view MUST NOT
   expose generated source pages, build scratch, or resolvable links into either.
   Public-contract authors and compliance comparators MUST NOT receive source
   through this view. The clean-slate observer MUST NOT receive the reference
   as intent input. Verification-only retries need no documentation handoff.
   The retained view is generated by `kvist vendor` for the exact lock and
   reused without regeneration while its receipt matches; documentation is
   generated only from the operator's existing offline cache, never by
   downloading. Black-box (flat contract-suite) scopes MUST receive the
   documentation view without any source alias, and white-box scopes MUST
   receive both the documentation view and the read-only source aliases.
   A retained view MUST be regenerated, never silently trusted, when the
   lock changes or the view directory is missing or replaced by a link.
6. **Read argument recovery**: A successfully delivered broker inspection
   MUST restore the bounded allowance for successive malformed read batches.
   Missing files, failed reads, rejected batches and context restarts MUST NOT
   restore it. Malformed batches still withhold sibling effects.
7. **Regression gate**: The required CI suites MUST cover source discovery in
   initial instructions, a readable locked package for each supported
   backend, read-only and source-blind isolation, and the correction recovery
   in clause 6. A new backend MUST provide equivalent offline fixture coverage
   before it is considered supported. A cache-readiness result alone is not
   evidence that an agent can inspect the source.

### REQ-AUTOMATIC-QUALITY-REPAIR

1. During active authoring attempts, run applicable deterministic formatters
   before asking the model to fix formatting, and try native Clippy fixes
   before sending a remaining local lint failure back to the model.
2. Fixers MUST run offline on disposable copies of approved task inputs. Only
   validated changes to existing task-owned language source files MAY be
   applied. Approval, public test assertions, and read-only verification
   paths MUST NOT gain write authority. Require a fresh verification pass
   after applying fixes; fixer success alone never completes a task.
3. An unresolved, safely observed quality failure MUST keep the task and its
   dependencies from advancing without preventing independent ready work.
   Cancellation, inconsistent evidence and uncertain writes MUST still fence.

## Quality requirements and constraints

1. **MSRV and Platform**: `maerg` MUST compile on stable Rust 2024 with MSRV
   **1.95**. Production execution is targeted to Linux; unsupported operating
   systems MUST fail explicitly during policy validation.
2. **Performance and Latency**:
   - Status inspection across 10,000 components MUST complete in under 500 ms.
   - Krona UI frame rendering MUST sustain 60 FPS without hitching.
   - Blad terminal reflow upon `SIGWINCH` MUST complete within 16 ms.
3. **Resource Bounds**:
   - Memory allocation for project discovery MUST not exceed 64 MiB.
   - Log files per task attempt MUST be capped at 16 MiB with automatic redaction.
   - Shell command pipelines MUST enforce strict process timeouts.
4. **Crash Consistency**:
   - Unclean terminations or SIGKILL MUST NOT corrupt `TODOS.yaml`, intent
     documents, or policy approval stores.
   - All file mutations MUST be performed via atomic rename of temporary files.
5. **Security and Secret Hygiene**:
   - Model provider credentials MUST NOT appear in `kvist.toml`, transcripts,
     logs, or error messages.
   - Decoupled `providers.toml` MUST be preserved outside version control.

## Acceptance and traceability

| Requirement ID                    | Architectural Driver   | Realization / Subsystem                       | Verification Suite                      |
| :-------------------------------- | :--------------------- | :-------------------------------------------- | :-------------------------------------- |
| `REQ-KRONA-WORKSPACE`             | Interactive UX         | Krona TUI (`src/krona/`)                      | `tests/maerg/krona.rs`                  |
| `REQ-BARK-SHELL`                  | Deterministic CLI      | Bark Shell (`src/bark/`)                      | `tests/maerg/bark_test.rs`              |
| `REQ-SOVRA-DECISION-ENGINE`       | Decision Subsystem     | Sovra (`src/sovra/`)                          | `tests/maerg/sovra_test.rs`             |
| `REQ-FORMA-PROPOSAL-LIFECYCLE`    | RFC Governance         | Forma (`src/forma/`)                          | `tests/maerg/forma_test.rs`             |
| `REQ-BLAD-VIEWER-INTEGRATION`     | Polyglot Viewer        | Blad integration (`kvist-blad`)               | `tests/maerg/blad_integration_test.rs`  |
| `REQ-XDG-CONFIGURATION-HIERARCHY` | Security & Portability | Config Loader (`src/config.rs`)               | `tests/maerg/config_hierarchy_test.rs`  |
| `REQ-SCOPE-AWARE-RUNTIME-ROUTING` | Isolation & Hygiene    | Context Router (`src/context.rs`)             | `tests/maerg/runtime_routing_test.rs`   |
| `REQ-BOUNDED-ROLES`               | Authority Separation   | Role Manager (`src/agent/`)                   | `tests/maerg/roles_test.rs`             |
| `REQ-ARTIFACT-MODEL`              | Architecture Integrity | Component Docs (`src/component_documents.rs`) | `tests/maerg/contract.rs`               |
| `REQ-DISCOVERY-STATUS`            | Workspace Visibility   | Discovery Engine (`src/discovery.rs`)         | `tests/maerg/status_test.rs`            |
| `REQ-TASK-LIFECYCLE`              | Deterministic Workflow | Task Engine (`src/task_queue.rs`)             | `tests/maerg/task_queue_test.rs`        |
| `REQ-VERIFICATION-STAGES`         | Verification Ownership | Sandbox quality checks, `task_commands/verify.rs`, `task_commands/failure_classification.rs` | Unit tests in `sandbox.rs`, `verify.rs`, `failure_classification.rs` |
| `REQ-CROSS-COMPONENT-REPAIR`      | Cross-Component Repair | `task_commands/cross_component.rs`, `task_commands/cross_component/session.rs` | Unit tests in `cross_component.rs`; `kvist verify --fix --cross-component` |
| `REQ-DETACHED-TASK-SHELVES`       | Isolated Task Effects  | Task Execution and Checkpoints               | `contract_detached_task_shelves` (planned) |
| `REQ-SANDBOX-EXECUTION-BOUNDARY`  | Isolation Boundary     | Galla Connector (`src/sandbox/`)              | `tests/maerg/sandbox_test.rs`           |
| `REQ-OFFLINE-LANGUAGE-SUPPORT`    | Reproducibility        | Language vendoring and protected authoring   | Language and broker unit tests, `tests/task_commands.rs`, `tests/language_offline_e2e.rs`, and `roetter/tests/cache.rs` |
| `REQ-CONSTRUCTIVE-STEERING`       | Constructive Guidance  | Agent guidance, briefs and environment descriptions (`src/agent/context.rs`, `AGENTS.md`, `.kvist/templates/`) | Guidance and template tests, `tests/task_commands.rs` |
