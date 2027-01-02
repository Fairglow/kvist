<!-- kvist-requirements-version: 1 -->

# Skott Requirements

## Purpose and scope

`skott` is the interactive agent runner shell and execution engine for Krona (`kvist`) and headless automation for Bark (`kvist shell`). It owns multi-tab workspace orchestration, terminal layout, composer input routing, model stream presentation, and sandboxed child execution.

## Stakeholders and concerns

Krona operators, headless automation scripts, and workspace reviewers requiring responsive, non-blocking conversational control over sandboxed task runs.

## Functional requirements

### RUN-REQ-KRONA-WORKSPACE

Krona MUST require an enabled native profile verified before enabling its
composer. A Krona-first launch checks before opening; a Bark-first launch
defers the check until the operator explicitly requests it in `F1`.
Its readiness check MUST use a fixed synthetic prompt, no tools, and
no project content. Once ready, the composer MUST accept free-text questions,
not commands. Navigator responses MUST use concise Markdown, tables for
comparisons, supported Mermaid for meaningful dependencies, and text
equivalents. Only typed tools may request scoped views, guarded previews,
public Kvist dispatch, or exit. The model MUST NOT confirm native approvals
or gain a shell or direct write capability.

The composer MUST have a visible focused cursor and Skott-style prompt panel.
The operator MUST be able to quit with Ctrl+Q, Ctrl+C, or Ctrl+D on an empty
prompt. Escape cancels a turn or defers a preview. A request to quit may also
be sent to the agent in plain language.

Explicit workspace bookmarks MUST be bounded, private, scoped to the same
checkout, and limited to document or observer selectors. Reopening MUST
re-query current evidence; no chat, inference permission, worker ownership,
or approval state may be saved or restored.

The shared host MUST have its reusable Bark view available on `F2` from
the first frame; `Ctrl+B` MUST focus it. Entry only selects initial focus.
The frame MUST preserve drafts, position and focus on completion, and
disarm focus-bound approvals on navigation. Only native exclusive operations
may transfer the foreground terminal. New launches and changed profiles
retain the readiness gate; tab switches do not repeat it.

`skott` MUST provide the conversational workspace engine for Krona (`kvist`). The interface
MUST operate a slot-based multi-tab layout spanning slots `F1` through
`F11`. This is the full workspace target, not a claim that owned workers
or general workflow action descriptors have shipped:

- Slot `F1` MUST host the persistent project conversation driven by the `navigator` role,
  maintaining project context, blocker triaging, and status overviews; it MUST NOT be
  closed or rebound.
- Slot `F2` MUST host Bark and MUST NOT be closed, unpinned, or rebound.
- Slots `F3` through `F11` MUST support dynamic contextual tabs hosting embedded Blad
  document viewers, active task execution observers, live reproduction sandboxes, or
  sub-agent sessions.
- The prompt composer MUST remain responsive and non-blocking while background sandboxed
  tasks or model inference turns are active.
- Skott's agent-only reasoning display MUST support visibility modes: `auto-compact`,
  `collapsed`, `expanded`, and `hidden`.
- Staged action descriptors from Sovra and delivery slices from Forma MUST be presented
  in a dedicated confirmation panel for explicit human acceptance prior to execution.
- **Structured command results:** Krona MUST give the navigator bounded
  JSON command results to interpret. Krona MUST use the effective navigator
  context budget, not a fixed small output threshold, to decide whether it
  needs excerpts. A large result MUST NOT prevent interpretation of command
  dispositions and results that fit. Exact command output MUST stay in Bark;
  reasoning, tool events and agent metrics MUST stay in Skott.

### RUN-REQ-KRONA-COMMAND-DELEGATION

Krona MUST offer project-file reads and invocation of public Kvist commands
needed for the current submitted request. It MUST NOT ask the operator
to reconfirm an explicit request or re-enter generated approval references.
For an identified decision, the navigator MUST distinguish listing options,
previewing dismissal and actually dismissing. Explicit dismissal MUST NOT ask
for a reason, exact command spelling or a second confirmation.
It MUST distinguish project verification and repair from task
queue inspection and execution. A verification request alone MUST NOT
authorize a task run, cross-component repair, or a commit.
It MUST NOT start dispatch from an unsolicited event,
replay a command automatically, or infer fresh consent from evidence or
conversation history. It MUST report actual successes, failures, and
uncertain outcomes even if the model does not reply. The operator MUST be
able to inspect exact results in Bark. Verify this behavior in a terminal.

### RUN-REQ-KRONA-REACTIVE-HANDOFF

The navigator MUST propose typed actions and a continuation boundary, then
end with its helpers before dispatch. No worker or inference call may wait
on its behalf. A fresh invocation consumes correlated bounded results at a
boundary, within the original request. Progress and rehydration MUST NOT
start inference or confer command authority.

Krona MUST restore bounded scoped conversation and outcomes, not unsent
input or live authority. The common frame MUST route global keys first and
local keys only to the focused view. It MUST reuse Bark and native Skott
views and supply shared activity and theme. Admitting a handoff MUST make
the Bark tab available without changing focus. The host MUST open the same
validated Blad sources from a model request or a model-independent picker.

### RUN-REQ-BARK-INTEGRATION

`skott` MUST support invocation and coordination with Bark (`kvist shell`):

- Headless execution routines MUST provide deterministic exit codes, non-interactive
  diagnostics, and version-one NDJSON streaming (`--json`) for Bark automated scripts
  and background task supervisors.
- In-process and IPC inspection handles MUST expose structured task progress
  and terminal dispositions to Bark, not agent tool presentation.

### RUN-REQ-FINAL-RESULT-PRESENTATION

Skott's interactive transcript MUST clearly mark the start of a final answer
with a labeled horizontal divider and use high-contrast answer text without
changing the styling of other activity or losing Blad formatting. At completion,
`last` MUST collapse reasoning and tool output independently, and avoid repeating
streamed text that exactly matches the final answer. `show` MUST preserve
expanded activity. These are presentation changes only: scrolling in history
MUST remain stable as results arrive, and saved records MUST NOT change.

### RUN-REQ-SOVRA-FORMA-INTERACTION

When an executing task encounters a decision point, ambiguity, or design conflict:

- The runner MUST pause execution and hand off the decision state to Sovra (`sovra.engine/v1`).
- The runner MUST accept structured, frozen `ActionDescriptor` resolutions prepared by
  Sovra after human confirmation via Krona or Bark, resuming execution deterministically
  without losing task context or completed filesystem mutations.
- When executing architectural changes, the runner MUST operate within the delivery
  slices formulated by Forma (`forma.lifecycle/v1`) from `.kvist/proposals/`, applying
  scoped requirements diffs and ordered task operations.

### RUN-REQ-BLAD-INTEGRATION

All Markdown parsing, styled terminal output, code highlighting, diff visualization, and
tool execution presentation MUST be delegated to Blad (`kvist-blad`):

- Blad MUST render Markdown with full fidelity, including tables, lists, links, and
  fenced blocks.
- Code blocks MUST be syntax-highlighted via `syntect` using XDG-cached syntax databases.
- Tool call views MUST format structured data as highlighted YAML, separate stdout/stderr,
  and prefix inspections with deterministic CLI equivalency headers (`kvist.*`,
  `sovra.*`, `forma.*`) displaying the exact command-line invocation.
- Transcripts and replay views MUST omit vertical scrollbars, preserving terminal
  selection buffers free of column artifacts.
- Present human answers and outcome reports through Blad in the transcript,
  observer and headless modes. JSON outcome documents are shown as YAML and
  their `reason` is Markdown, including supported Mermaid fences. Untyped
  text is Markdown; stderr is log output. Preserve native JSON/NDJSON and
  saved records for automation and replay.

### RUN-REQ-XDG-CONFIGURATION

`skott` MUST resolve configuration strictly through the 5-file XDG hierarchy:

1. `providers.toml`: System-wide (`/etc/kvist/providers.toml` or `$XDG_CONFIG_DIRS/kvist/`)
   or user-global (`$XDG_CONFIG_HOME/kvist/providers.toml`), defining model endpoints,
   credentials, and profile definitions decoupled from projects.
2. `config.toml`: System-wide (`/etc/kvist/config.toml`) or user-global
   (`$XDG_CONFIG_HOME/kvist/config.toml`), declaring global UI preferences, keybindings,
   and role defaults.
3. `kvist.toml`: Project root repository contract, declaring component paths, sandbox
   mounts, test policies, and role-to-profile bindings.
4. `.kvist/config.toml`: Project-private gitignored developer overrides.
5. `themes/<name>.toml`: System or user CSS Color Module Level 4 theme files.

Configuration resolution MUST follow strict descending precedence: CLI flags >
environment variables > project-private overrides > project contract > user configuration >
system configuration > compiled defaults.

### RUN-REQ-RUNTIME-STATE-ROUTING

Execution state MUST be routed according to execution scope to preserve zero-pollution:

- **Project Workspace Scope:** When executing inside a managed Kvist project root, all
  runtime outputs MUST be contained under `<project>/.kvist/`:
  - Logs: `.kvist/logs/<component>.log`
  - Sessions: `.kvist/sessions/session.json` (active tab layout, focused slots, observer PIDs)
  - Transcripts: `.kvist/transcripts/segment-*.md`
- **Standalone Scope:** When executing outside a project root, `skott` MUST NOT create a
  `.kvist/` directory. All state MUST route to XDG Base Directories:
  - Logs & Ephemeral State: `$XDG_STATE_HOME/kvist/`
  - Transcripts & History: `$XDG_DATA_HOME/kvist/`
  - Syntax & Toolchain Caches: `$XDG_CACHE_HOME/kvist/`

### RUN-REQ-ROLES-INTEGRATION

`skott` MUST enforce boundaries across the four operational roles:

- `navigator`: Front-end guide driving Krona (`F1`), triaging project queues, inspecting
  status, and preparing decision contexts.
- `developer`: Implementation agent executing within Galla Bubblewrap sandboxes with
  pre-approved tool grants, offline native dependency caches, and writable workspace bounds.
- `architect`: System design specialist defining component boundaries, authoring Forma
  proposals under `.kvist/proposals/`, and verifying requirements.
- `security-reviewer`: Verification specialist executing independent, fresh-context review
  phases on completed implementations, evaluating security, tests, and contract adherence.

### RUN-REQ-NATIVE-SOURCE-ADMISSION

Explicit `--vendor --check` MUST retain process-free canonical catalogue checks.
When native Git or alternate-source mappings cannot be established cheaply, it MUST
use bounded offline and locked Cargo metadata admission with an explicitly selected
installed host Cargo. This operator check MAY update native Cargo administration or extract
cached sources, but MUST NOT acquire missing dependencies, compile, resolve a lock, or
mint a receipt. Missing sources and unsafe source mappings MUST fail clearly.

### RUN-REQ-NATIVE-CARGO-CACHE

Workspace Rust execution MUST reuse the explicitly selected host Cargo cache
(`CARGO_HOME`, otherwise `HOME/.cargo`) through the shared dependency provider.
Available registry and Git data roots MUST be live read-only resources at disjoint
sandbox destinations (`/rust/cargo-registry` and `/rust/cargo-git`).
The host home, credentials, and configuration MUST NOT be exposed. Cargo administrative
writes MUST use private sandbox scratch (`/tmp/cargo-home`). Missing sources MUST produce
offline Cargo-local diagnostics without disabling the compiler or independent tools.

### RUN-REQ-LIVE-WORKSPACE

Native file operations MUST accept arbitrarily large regular source files using bounded
working memory, without whole-file allocations or arbitrary size rejections.
Read pages MUST observe current data without implicit expected revisions; explicit
preconditions (`expected_sha256`) remain optional. Search MUST support bounded resumption
with truthful offsets and coverage metadata. Mutation MUST preserve unrelated bytes and
modes, atomic publication, exact matching, and protection against lost concurrent edits.
Changed installed tools and native cache roots MUST refresh automatically at the next tool.

### RUN-REQ-OFFLINE-DEPENDENCIES

`skott --vendor` MUST provision existing locked Rust dependencies through the common
dependency library without requiring model configuration or project artifacts.
`--check` MUST be offline and acquisition-free; `--offline` MUST restrict Cargo to
cached-only provisioning. Unsupported languages MUST fail explicitly.
Available native registry and Git roots MUST be read-only at `/rust/cargo-registry` and
`/rust/cargo-git`. Workspace Cargo MUST remain offline, writing target artifacts to
`/workspace/target`.

### RUN-REQ-STANDALONE-BOOTSTRAP

`skott` MUST run against ordinary directories without Kvist project artifacts.
Missing configuration MUST explain how to create configuration and reuse shared provider
profiles. Configuration creation via `skott --init-config` MUST be explicit, offline,
private, atomic, and no-clobber; it MUST NOT start providers, tools, or the terminal UI.
Generated configurations MUST leave the workspace unpinned.

### RUN-REQ-SHARED-RUNTIME

`skott` MUST consume Sav's shared registry, resolver, and native execution mechanisms.
TUI and headless execution MUST retain equivalent authority and runtime behavior.
Native and external-agent backends MUST be visibly distinct.
`skott` MUST support bounded read-only replay and live following of runtime journals
via `skott --attach JOURNAL` without requiring provider configuration or owning the run.
Detaching the viewer MUST NOT cancel execution.

### RUN-REQ-EXTERNAL-SESSION

`skott` MUST support running external coding agents (including GitHub Copilot CLI and Gemini)
inside Galla Bubblewrap sandboxes driven through Sav's ACP session backend.
`skott` MUST own the workspace grant, the inference channel, presentation, and operator
controls; Sav MUST own protocol and mapping; Galla MUST own namespace isolation.
Inference MUST be mediated by a run-private relay broker on sandbox loopback allowing only
`POST /v1/chat/completions` to the approved provider endpoint or local socket. The broker
MUST NOT expose host tokens, credentials, or arbitrary network access.
External tool observations MUST NOT be treated as native tool execution or effect evidence.

Explicitly acknowledged host Copilot prompt runs MUST work without per-tool
confirmation from Skott. Prompt sessions MUST expose elapsed time and available
provider activity and usage without persisting raw tool arguments or outputs.

### RUN-REQ-PROMPT-STEERING

When a user submits a prompt while an autonomous task is running, the submission MUST be
treated as steering guidance for the active task rather than a replacement task.
The original task objective, conversation context, completed filesystem effects, observed
tool results, and per-prompt budgets MUST be preserved.
The steering message MUST be delivered to the model at the next safe interruption point
(during reasoning generation, backoff waits, or between tool calls). Active tool execution
MUST NOT be interrupted.
Rapid consecutive steering submissions MUST be delivered in submission order.

### RUN-REQ-RESPONSIVE-LIFECYCLE

Interactive startup MUST render an editable prompt before provider discovery, toolchain
preparation, or model budget discovery completes.
Independent model and toolchain discovery MUST run concurrently in background threads.
Submitted prompts MUST be held until validated resources and the selected model are ready.
Startup MUST report concise toolchain availability and model status.
Quit MUST restore the terminal before waiting for owned workers, cancelling discovery and
provider waits cleanly.

### RUN-REQ-RUST-SANDBOX-CHAIN

Rust workspace preparation MUST expose the usable selected toolchain and valid installed
registrations within the sandbox. Exposed targets MUST use sandbox-native paths.
Compiler, formatter, and Clippy resources MUST be executable files.
Build output MUST target `/workspace/target` in the writable workspace so artifacts
persist across invocations.
Cargo administrative state and selection settings MUST remain private invocation scratch
under `/tmp`. The sandbox MUST deny network access.

### RUN-REQ-SCOPE-PREFLIGHT

Sandbox request preparation MUST NOT recursively inventory the writable scope or reject
unrelated links as mount-origin authority.
Preparation MUST use the requested tool wall-time budget, capped at 120 seconds, across
all preflight stages.
Cancellation, explicit-origin confinement, and fail-before-dispatch behavior MUST be
preserved.

### RUN-REQ-RESILIENCE

The native execution path MUST use Sav's bounded repetition and recovery mechanisms:

- Exact and near streamed cycles, repeated invalid proposals, and action loops within
  heuristic bounds MUST NOT require operator rescue or resource exhaustion.
- Bounded file reads, refreshed revisions, and iterative verifications MUST remain possible
  without arbitrary run caps.
- Recovery MUST preserve authority, goals, completed effects, and resource charges,
  terminating cleanly after finite unsuccessful corrections.
- Context compaction MUST preserve all outstanding human goals and system instructions,
  compacting complete tool-call/result groups near 75% of context capacity.

### RUN-REQ-MODEL-SELECTION

Interactive model selection MUST prefer a model the default provider already has loaded
over a statically configured one, so an already-active model starts with no load or
switch delay.
Interactive selection precedence MUST be:

1. Explicit CLI selection (`--model`) or in-TUI model selector.
2. An active model on the default provider matching a configured model name.
3. A single configured model for the default provider.
4. The default provider's configured default model (`is_default = true`).
5. Deferred interactive selection (TUI) or fast diagnostic failure (headless).

### RUN-REQ-REVIEW

When enabled, a completed headless implementation run MUST be followed by an independent
review run executed under the `security-reviewer` role before the process returns:

- The review MUST run only on successful implementation (`completed`).
- The review MUST run in a completely fresh session: new conversation, new model context,
  and new private journal, with no implementation transcript or compaction history.
- Inputs are limited to the review system prompt, original task prompt, implementation
  final answer, and current workspace state.
- The review MUST assess the implementation against a rubric covering correctness,
  robustness, idiomatic style, safety, security, test quality, and contract adherence.
- Reviewer file mutation MUST be disabled by default (assess-only), with shell build and
  test execution permitted inside the sandbox.
- The review MUST emit a versioned machine-readable summary alongside the final assessment.

### RUN-REQ-AUTHORITY

`skott` is an interactive workspace agent runner and Krona engine:

- Sandboxed effects MUST remain strictly network-denied via Galla Bubblewrap.
- Writes MUST be confined to the configured workspace root (`/workspace`).
- Host execution requires explicit opt-out (`--allow-host-execution`) and is forbidden
  in headless execution.
- Operational records MUST identify the execution scope, workspace, policy, and limits.
- Plain text answers and diagnostics MUST escape terminal control sequences other than LF
  and tab.

### RUN-REQ-TOOLS

The agent MUST be provided with a closed, deterministic tool set:

- `shell`: Executes commands in bash, checking commands against the denylist and
  advertising only validated toolchains. Commands over 4096 bytes MUST be staged as
  read-only context scripts.
- `read_file`: Bounded, paginated byte-offset reads returning content, digests, and offsets.
- `write_file`: Atomic, whole-file writes confined to `/workspace`.
- `list_dir`, `find_files`, `search_files`: Bounded, deterministically sorted pages.
- `edit_file`: Exact single-occurrence replacement with optional `expected_sha256` guard.
- `append_file`, `apply_patch`: Precise text mutations preserving unrelated bytes,
  permissions, and newline conventions.

## Quality requirements and constraints

- Interactive terminal responsiveness: Input handling and cursor navigation latency must remain under 16ms.
- Memory isolation: Independent session tabs must maintain disjoint conversation histories and memory contexts.

## Acceptance and traceability

- Requirements trace to ROOT_CONTRACT.md and ARCHITECTURE.md.
