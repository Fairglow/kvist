# Krona: Kvist's conversational workspace

**Status:** Krona is the interactive default. The implemented workspace
covers conversational triage, scoped file inspection, public Kvist command
delegation, the greenfield setup preview, documents, retained run summaries, confirmation of an
already-prepared Sovra plan, and a returning Bark handoff. The designs
and remaining delivery gates below are not Forma acceptance or compliance
evidence. [Forma RFC-0005](../../.kvist/proposals/RFC-0005/proposal.md)
supersedes read-only navigator restrictions in earlier rollout designs.
[Forma RFC-0006](../../.kvist/proposals/RFC-0006/proposal.md) proposes
replacing in-turn command execution with durable host-owned handoffs and
fresh navigator invocations at result boundaries. It is not shipped.

## Implementation review and rollout decision

- **Require an agent for the default workspace.** Bare `kvist` with
  terminal input and output opens Krona only after a native profile is
  verified. A managed project is not required.
  Explicit output flags, help, and redirected invocations remain finite.
  `kvist bark` (alias `kvist shell`) opens Bark, including completion and
  recovery controls.
  A bounded tool-free probe sends no user or project data at launch. No
  project initialization happens implicitly.
- **Reuse the installed binary.** Maerg already links Skott. Embed the Skott
  host in `kvist` and start the same resolved executable as the private MCP
  child. Use MCP `2025-11-25`, with a separate Kvist response version.
  Provider-facing tool names use underscores for transports that reject dots.
- **Use existing records, not proposed ones.** Status and task inspection
  follow the CLI projections. Observe a component's retained run state without
  inventing a run ID or journal cursor if Maerg does not expose one. Keep real
  decision and RFC identifiers. Failed reads must not look like empty inboxes.
  `decision show` can register a numbered response and take a lock; it is
  not a read primitive for MCP. The adapter reads the same decision facts
  without creating shortcuts. The delivered wire subset is specified
  [separately](../krona-mcp.md); the larger schemas below are future designs.
- **Separate local display and model disclosure.** Blad renders transcript,
  detail and document views. Summaries use narrow tables and bounded
  Mermaid dependencies with a text equivalent. A stable document reference
  can go to a model; the body is read separately for local display. Disclose
  the selected profile before the readiness probe. Do not change providers
  during the conversation.
- **Do not confuse a command example with authority.** A clear current
  operator request authorizes the necessary effects through the public Kvist
  command broker. The navigator uses native plan references without asking
  the operator to copy them. MCP stays read-only, and a request to preview
  does not authorize applying anything. The trusted decision panel uses
  a separate host-only path with no run or commit. Retain native command
  prerequisites and report them as such.
  Do not invent auto-resume, release integrations, provider FIFO admission, or
  review receipts.

Delivery order: pin the launcher and MCP schema; connect the bounded native
navigator and deterministic Blad workspace; then qualify guarded decisions
and independent observation. Check readiness before opening the composer,
and keep one private document/observer bookmark per checkout. Profile
provisioning and persistent bindings, owned reproduction workers,
provider-wide admission, and full lifecycle coverage are separate
improvements, not prerequisites to starting with an existing agent.

Greenfield setup can reuse `kvist init` without duplicating Maerg's artifact
templates: asking the agent to initialize previews the scaffold in Blad and arms a terminal-only
confirmation for the exact empty directory. Existing codebase conversion
and partial initialization recovery retain their canonical CLI handoffs;
Krona must not silently choose a conversion policy.

### Open implementation and qualification gates

| Gap | Required before expanding Krona |
| --- | --- |
| Model and role administration | Keep `sav setup` for provisioning. Define and qualify a navigator-only binding update that does not change protected-role configuration. A synthetic check does not establish production tool-calling quality or provider admission limits. |
| Live attempts and independent workers | Surface Maerg's canonical run identity, ordered events and confirmed owner before offering attach, control, or cancellation. Specify per-provider admission and durable worker ownership before starting reproduction sessions. An observer tab is a detachable retained-state view, not a worker. |
| Conversational changes | Introduce and qualify typed staging, exact approval, and durable reconciliation for each additional Sovra and Forma effect. Keep execution, recovery, and release actions in Bark/CLI until their independently audited guards are in place. |
| UX and rollout qualification | Compare the three Bark pilot journeys against an actual idle and busy native provider. Deterministic loopback fixtures cover read isolation, interleaving and cancellation; they do not measure real-model reliability, latency or cost. Revisit richer reasoning and tool views after that comparison. |

The delivered exact Sovra control is for plans already prepared through
Maerg. Krona never generates their revisions, grants execution, retries a
lost dispatch, or adopts an unfinished decision transaction. Source-only
observations and local fixture results are not a compliance or security
qualification receipt.

The targeted contract fixtures cover terminal launch and Bark handoff,
private frames and read-only scope, anchored documents, unavailable queues,
provider readiness, a tool round trip, Blad table display, tab navigation during
a stalled turn, cancellation, bookmark scope, and focused setup and exact
decision confirmation. The decision case checks paste and tab disarming,
drift, duplicate refusal, and receipt state. The CLI decision regression
and Bark completion cases remain separate. These results do not establish
the performance targets or the broader workflow acceptance gates below.

## Recommendation

Make **Krona the primary interactive interface to Kvist**. Krona is a Kvist
mode hosted by Skott, not another terminal
application to maintain. The operator directs the whole project in plain
language: ask questions, compare decisions, shape proposals, inspect
documents, and manage work. An agent uses typed tools and presents their
results in Markdown or Mermaid. **Maerg owns workflow state and guards;
only the operator can approve an exact effect.**

Keep **Bark** as the model-independent command shell with completion,
history, sticky scope, help and settings, and keep the **headless CLI** for
scripts, offline inspection and recovery. Krona is the primary home for
new conversational navigation and decision views; existing Bark command,
run and embedded-workspace behaviors are not retired by this proposal.
Do not fork the workflow engine or make MCP the only way to operate
Kvist. Bare `kvist` on a
terminal opens Krona; `kvist bark` explicitly opens Bark. Explicit commands,
`--help`, and noninteractive output neither launch Krona nor prompt for
setup. The proposed selector grammar is in the
[command-set design](../command-set.md#proposed-krona-era-cli-and-bark-scope).

The idea is strongest where intent is hard to express as a command or a fixed
screen: "What is blocked, and which of these decisions would unlock the most
work?" It is weakest where predictability matters more than conversation:
recovering an interrupted operation, comparing exact changes, or issuing a
known command. Use the model for the former and keep deterministic paths for
the latter.

## Command and feature coverage

Krona is the primary operator workspace, not a second engine. Every public
Kvist operation must be reachable without inference, using Maerg's existing
parser, scope rules, approval checks, and durable records. From Krona,
`Ctrl+B` gives the operator the normal command surface, including completion,
settings, execution, and recovery. Bark takes the foreground terminal;
exiting it returns to the same workspace and tabs if the checkout is
unchanged and readiness is re-established. The switch disarms previews and
cancels navigator work; Bark can change the configuration. Refresh
snapshots when inspecting changes.
Detect a newly initialized project at the original launch directory on return
and use the normal agent gate, but do not silently adopt a replacement checkout.

When designing a feature, provide the operator route in the same delivery
slice as the feature, and document its scope, prerequisites, expected
effects, and recovery. Use these complementary routes:

| Feature | Deterministic Krona route | Native integration when it adds value |
| --- | --- | --- |
| Project inspection, queues, Sovra and Forma inboxes, logs and evidence | Use the corresponding Bark or direct CLI command. Preserve precise CLI identifiers and distinguish unavailable evidence from empty results. | Reuse bounded typed Maerg projections; render through Blad. Admit only fields safe to disclose to the navigator. |
| Init/adoption, task and intent authoring, decisions, proposal delivery, acceptance, repair and recovery | Use the exact preview and approval flow of the corresponding Bark or CLI command. | Use the same typed operation in a trusted panel; no new approval, transaction, retry, or recovery semantics. |
| Run, verify, provision toolchains or dependencies, manage providers, and administer policy | Use Bark with existing prompts and guards. No inference is needed to reach the controls; the selected operation may itself require a provider, tool, or network approval. | Observe canonical run records first. Add owner-checked control and explicit effect/disclosure confirmation separately. |
| Independent tools, interactive editors, opaque terminal output and machine interfaces (including CI and Git drivers) | Use the existing foreground handoff where supported or show the exact standalone command. Never parse a machine stream as instructions or make automation open a TUI. | Embed only documented library/views and typed integrations; preserve standalone arguments, bytes, bindings and exit status. |

Every public Kvist command should also be reachable by a conversational
request through the host broker, with native interactive input handed to
the operator. Private protocol entry points and standalone programs are
not conversational commands. Preserve independent direct and Bark access,
and prefer native views where they add value.

For each delivery slice, verify the deterministic path without a provider
and, if a native view or action is added, check that it agrees on identity,
scope, outcomes, approvals and recovery. Verify normal headless and
standalone behavior separately. Display equivalent commands only when the
scope and effects actually match; otherwise label them as handoffs rather
than equivalents.

## Naming

**Krona** is a good name: it is the crown in Swedish _trädkrona_, the canopy
where the tree's work becomes visible. Used alone it can also mean a crown
or a currency, so introduce it as **Krona, the Kvist workspace**. The longer
Trädkrona is more literal but less convenient. **Sovra** (sift or select)
and **Forma** (shape) are apt names for workflow subsystems, not new peer
components. Name the user-facing actions in plain language: “Decisions” and
“Proposals”.

## Reused subsystems and their boundaries

| Surface                                                                                                                                                                      | Reuse                                                                                                                                                                             | Do not assume                                                                                                                                                                                           |
| ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| [Maerg and Bark](../../maerg/CONTRACT.md#markdown-first-output-and-the-interactive-tui)                                                                                      | Typed inspection and decision plans, exact approval, protected execution, checkpoints, and recovery. Bark also has command completion, component history, and live task controls. | The embedded Skott pane already supports independent free-form work alongside protected execution, or all Bark maintenance disappears with a chat front end.                                            |
| [Skott](../../skott/CONTRACT.md#behavioral-guarantees), [Sav](../decisions/0015-shared-runtime-and-run-inspection.md), and [Blad](../../blad/docs/USAGE.md#mermaid-diagrams) | Skott's restricted Krona mode, Sav's model registry and journal/observer split, and Blad's Markdown and admitted Mermaid subset. | Concurrent owned worker tabs and runnable conversation checkpoints are not implemented. Replay is diagnostic display, not execution resume. |
| [Galla](../../galla/CONTRACT.md#provided-interfaces)                                                                                                                         | Independently enforces approved filesystem/process boundaries. Its external-agent session reserves payload stdio for ACP and permits a narrow optional inference relay.           | That ACP lane is a general MCP tunnel, that a sandbox should be nested, or that Galla can authorize workflow changes.                                                                                   |
| [Sovra](decision-engine.md) and [Forma](forma.md) | Existing Maerg decision and new-work plan machinery, with bounded read projections in Krona. | Read tools do not stage plans or accept proposals. The exact plan panel is not general conversational decision coverage. |

This complements [ADR 0015](../decisions/0015-shared-runtime-and-run-inspection.md):
Skott owns presentation, Sav owns shared model/runtime mechanics, Maerg owns
protected workflow authority, and Galla owns enforcement. It does not silently
supersede [ADR 0016](../decisions/0016-markdown-first-tui-and-blad-integration.md)
or the Markdown-first vision. CLI Markdown and report semantics remain;
the new MCP surface returns typed JSON. [ADR 0023](../decisions/0023-krona-default-workspace.md)
records the launcher decision without reversing ADR 0016's rendering policy.

## Architecture and transport

```mermaid
flowchart LR
    H[Operator] --> S[Skott host]
    S --> M[Sav model transport]
    S --> Q[Maerg MCP adapter]
    S --> A[Operator-only action path]
    Q --> K[Maerg workflow operations]
    A --> K
    K --> G[Galla for approved task effects]
```

In words: Skott calls the model through Sav and mediates its requests to
Maerg's MCP adapter. A separate path in the trusted Skott host dispatches
human-confirmed actions to Maerg. Only Maerg adjudicates and records workflow
effects; existing protected task execution still goes through Galla.

- **Skott host:** The operator explicitly opens Kvist mode for a local project
  and sees the pinned project/worktree identity throughout the session.
  The `kvist` binary embeds the Skott library with an explicitly resolved
  project. The host starts that same installed executable at a dedicated
  server entry, never the default interactive entry again. No Rust
  dependency cycle or separate Krona crate
  is needed. Skott starts the explicitly resolved Kvist executable directly,
  without a shell or executable discovery from project files. Use
  [MCP over stdio](https://modelcontextprotocol.io/specification/2025-11-25/basic/transports):
  private subprocess stdin/stdout carry newline-delimited UTF-8 JSON-RPC,
  stderr carries bounded diagnostics, and terminal input is separate. The
  model proposes typed tool calls; it never receives the pipe or raw MCP
  control. No listener or daemon is needed for the pilot.
- **Maerg adapter:** Start as a thin adapter inside Maerg, over the same
  typed operations as the CLI. Serve its queries from Maerg's shared
  projections: CLI, MCP, and any deterministic detail view must agree on
  the underlying state. Extract a shared query where needed; do
  not scrape CLI Markdown, shell out through an agent, write a parallel
  projection, or build a second scheduler.
  The MCP adapter operates as a bounded query server. Future pure previews
  may return candidate data without persisting records, starting inference, or
  acquiring mutation locks. A preparation that persists state or launches a
  review is a separately authorized host operation using the same Maerg
  guards as the CLI. The long-lived stdio connection holds no exclusive
  file or component write lock.
  Scope each connection to the pinned worktree; changing projects opens a
  new session. Skott consumes the wire contract, not Maerg internals.
- **Isolation:** Use Skott's host-owned **native** loop rather than launching
  an external agent process for this mode. Register only the Kvist tools;
  no workspace read/write, shell, delegation, other MCP servers, arbitrary
  paths or URLs, ambient tools, or host-execution fallback. There is no
  model-controlled local process here to put in Galla. The trusted Maerg
  adapter stays on the host, so it can observe live state and use the normal
  guarded paths; tasks it launches use Galla as usual. Separate workspace or
  external-agent sessions keep their own Galla boundaries and get neither the
  Kvist pipe nor its approval channel. Running the whole Kvist UI/server in a
  writable project sandbox would either duplicate the authority boundary or
  expose state to the wrong payload. A future sandboxed external _Kvist
  adviser_ would need a deliberately scoped host broker, not a reused ACP
  stream, broad socket mount, or nested Galla.

### MCP surface

Start with three separately documented tool namespaces on **one**
project-scoped MCP connection. This table describes the target shape, not
the [shipped wire contract](../krona-mcp.md).

| Namespace | Owns                                                                              | First tools                                                 |
| --------- | --------------------------------------------------------------------------------- | ----------------------------------------------------------- |
| `kvist.*` | Maerg project, component, task, run, evidence, and versioned document projections; independent of the proposed [Internal Task Ledger](internal-task-ledger.md) | `status`, `task_get`, `run_get`, `document_resolve` |
| `sovra.*` | [Decision inbox and choices](decision-engine.md) | `list`, `get`, later bounded comparisons |
| `forma.*` | [Proposal inspection](forma.md) | `list`, `get`; bodies and delivery previews inspected locally |
| `memory.*` *(deferred)* | Optional advisory workspace notes ([Persistent Memory](persistent-memory.md)); never authoritative over intent | `list`, `search`, `get` |

These are independent contracts with one Maerg implementation boundary, not
three daemons or three copies of the queue. Skott session/tab operations
are host capabilities, not Maerg workflow tools. The navigator can request a
Blad tab for a validated reference or suggest an action. The host owns
preparation and dispatch when they require authority, binds the typed
request to the originating operator gesture, and performs any required
confirmation. [Pre-init setup](greenfield-onboarding-and-project-acceptance.md)
uses the host, not a project MCP connection to an unmanaged directory.
Do not mirror every CLI flag, expose arbitrary file reading
or generic command execution, or put approval or recovery controls on
the model tool list.
Third-party MCP access requires separate qualification and is not covered by
the private host contract. Read access would not be an approval credential.
Keep grant changes, dependency acquisition, and recovery on the
deterministic path in the pilot. Adding a conversational entry for any of
them later requires a typed preview and its own authority checks, not an
unrestricted tool.

#### `kvist.*` tool schemas

- **`kvist.status`**: Read project and component summaries.
  - _Parameters_: `component` (string, optional: filter to one component path),
    `include_tasks` (boolean, optional, default `false`).
  - _Result_: `schema_version` (1),
    `components` (array of objects: relative `path`, `status`, `tasks_total`, `tasks_pending`,
    `tasks_awaiting_decision`, `tasks_in_progress`, `tasks_completed`),
    `active_runs` (array of run IDs), `open_decisions_count` (integer),
    `open_proposals_count` (integer).
- **`kvist.task_get`**: Fetch the detailed task brief and status.
  - _Parameters_: `component` (string, required), `task_id` (string, required).
  - _Result_: `component` (string), `task_id` (string), `title` (string),
    `phase` (string), `status` (string), `requirements` (array of string clause locators),
    `depends_on` (array of task IDs), `required_read_paths` (array of strings),
    `latest_attempt` (optional object: `attempt_number`, `disposition`, `stop_reason`),
    `evidence_refs` (array of string paths or URIs).
- **`kvist.run_get`**: Inspect continuous run or task attempt execution records.
  - _Parameters_: `run_id` (string, optional: omit for active run),
    `component` (string, optional), `limit` (integer, optional, default 50, max 200),
    `cursor` (string, optional).
  - _Result_: `run_id` (string), `component` (string), `status` (`running`,
    `checkpoint`, `completed`, `failed`, `cancelled`), `started_at` (string ISO timestamp),
    `updated_at` (string ISO timestamp), `completed_tasks` (array of task IDs),
    `current_task` (optional string task ID), `events` (array of bounded events),
    `next_cursor` (optional string).
- **`kvist.document_resolve`**: Resolve a stable locator to a displayable document reference.
  - _Parameters_: `locator` (string, required: e.g. `maerg/CONTRACT.md#sovra-decision-interface`,
    `docs/decisions/0015`, `RFC-0001`).
  - _Result_: `resolved` (boolean), `canonical_path` (string), `revision` (optional string),
    `section_anchor` (optional string), `exists` (boolean), `is_stale` (boolean),
    `display_title` (string). The host resolves and opens local display
    references; no absolute checkout path or executable link goes to the model.

Standard error taxonomy across all tools: `NotFound` (component, task, or document missing),
`InvalidRevision` (target revision drifted or mismatched), `StaleCursor` (pagination cursor
expired or invalidated by queue edits), `TargetBusy` (component locked by active run for
requested preparation), `EvidenceUnavailable` (diagnostic evidence pruned or missing).
See [Sovra](decision-engine.md#mcp-and-durable-state) for `sovra.*` tool specifications,
and [Forma](forma.md#6-cli-and-mcp-forma-interface-specification) for `forma.*` tool specifications.

Use schema-checked JSON objects in
[`structuredContent`](https://modelcontextprotocol.io/specification/2025-11-25/server/tools#structured-content)
with `outputSchema`. If compatibility text is needed, serialize the same JSON
in a text block, not a second prose contract. Negotiate the MCP version
separately from Kvist's payload schema version. Return stable IDs, scope and
revision, explicit state and completeness, and references to originating
artifacts or evidence. Page lists and cap frames, evidence excerpts, call
counts, and deadlines. A stale cursor, unreadable queue, partial snapshot, or
unknown outcome must not look like an empty or successful result. Keep
protocol/validation errors distinct from typed workflow outcomes. Start with
bounded polling of existing run records by ID/cursor, not long calls that
hold the conversation open or a new protocol for scheduling.

## Authority and the operator experience

**Confirm choices that change state or start work, not choices about how to
read or display it.** A user asking for status authorizes ordinary scoped
reads in that mode, not a plan, run, or hidden model escalation. The model
can ask clarifying questions, compare options, recommend one, and formulate
a proposal without selecting it for the user. An in-chat draft is not a
durable plan. Creating a retained draft or sending material to a separate
planning/review model is an explicitly requested preparation step with
disclosed scope, not an implicit side effect of "what do you think?" Preparing
a draft cannot accept it, loosen a grant, or change task disposition. Keep
cost and latency proportional to the question: cheap scoping answers ("what
would it take to do X?") answer from scoped reads and disclose what they did
and did not check, without running Maerg's review machinery or the configured
planning profile. A frozen preview with full validation, review or
explicit-exception checks, and its costs is produced only after the operator
explicitly requests preparation. The two are separate steps in the same
authority model; a scoping answer never pretends to be a preview.

For mutations and run controls, use the same flow regardless of what the
model says:

1. **Prepare.** Maerg validates the typed request and produces a frozen
   preview or a reference to it. Reuse the
   [existing exact-plan workflow](../../maerg/CONTRACT.md#sovra-decision-interface)
   and its review or explicit-exception checks; don't invent a second
   acceptance rule. A recommendation, edited chat message, or draft does not
   authorize the preview. Preparation returns an `ActionDescriptor`:
   ```json
   {
     "action_id": "act-7f2a9e",
     "action_type": "apply_decision_resolution",
     "plan_id": "plan-d9c4",
     "plan_digest": "sha256:4a3b...",
     "target_component": "sav",
     "target_task": "upgrade-handshake",
     "summary_markdown": "Apply plan for task `upgrade-handshake`: edit `sav/DESIGN.md`, schedule 1 test task.",
     "frozen_preview_ref": ".kvist/decisions/sav/plan-d9c4.md",
     "requires_run": false,
     "requires_commit": false,
     "cli_invocation": [
       "kvist",
       "decision",
       "sav",
       "apply",
       "plan-d9c4",
       "--approve",
       "sha256:4a3b..."
     ]
   }
   ```
2. **Confirm.** Skott renders a host-owned panel or terminal prompt, visually
   distinct from chat Markdown, consuming the `ActionDescriptor`. Show the
   pinned worktree, target, action, rationale, expected effects, exact change
   set or its browsable full preview (`frozen_preview_ref`), review/exception
   status where relevant, and whether it will start work or commit. Defer/deny
   is always available, and no effectful choice is preselected. A keypress or
   reserved plain-text confirmation consumed by the host works; a
   conversational "yes", pasted tool text, or generated button imitation
   never counts. Bind confirmation to the frozen preview and selected action,
   not to a tool name or category of future actions. Disarm it on dismissal,
   target change or tab switch. Opening a linked preview in Blad never
   confirms it; returning requires a fresh deliberate confirmation. Neither
   a prompt replay nor an event from another tab can dispatch the action.
3. **Dispatch and verify.** Only the trusted host may invoke the approved path,
   using the Maerg operation bound to the frozen preview. An equivalent
   `cli_invocation` is for operator display; never dispatch from model-supplied
   arguments or text. A trusted CLI adapter, if used, invokes the fixed
   executable with arguments derived from validated host data, without a shell.
   The MCP surface has no
   `approve` or `apply` tool. Never place credentials for the operator path in
   the transcript, model context, or a sandbox. Maerg rechecks the exact
   revision/digests, worktree identity, guards, and lock at application;
   drift requires a fresh preview and confirmation. A receipt refers to
   durable outcome evidence, not the model's paraphrase. Consume the host
   confirmation once and correlate dispatch with the existing durable
   operation record. On uncertain dispatch, inspect the disposition and
   recovery fence rather than retrying. If an operation cannot distinguish
   a repeat from a new request, do not offer it here until it can. Any explicit
   same-plan recovery remains governed by Maerg.

Keep **apply and schedule**, **start or continue**, **cancel**, **accept**,
**commit**, **publish**, and **deploy** distinct actions. A confirmed run
can cover a disclosed continuous scheduling policy, including unaccepted
checkpoints; it need not prompt again for every ready task. It cannot confer
acceptance, grant changes, publication, or approval of a newly encountered
decision. Show run scope and checkpoint policy before start. Initially,
if a target is busy, show the conflict and let the operator revisit it.
Later, reuse [Sovra's queued-approval semantics](decision-engine.md):
"queued" is not "applied", and stale approval never carries forward.

For example, "What should I decide while the build runs?" produces a short
inbox and a dependency diagram if it helps. "Prepare the smaller option"
produces an exact plan after the operator requests preparation. "Apply that"
opens the trusted confirmation, which might say "Apply plan for task T7,
edit two intent documents and schedule three tasks; do not start a run or
commit." Maerg reports the actual outcome. The same choice remains possible
through Bark or the CLI without consulting the conversation.

### Useful views with less context

Give the model an **operator-guide persona**, not an architect's authority.
Lead with the state, impact, and next available step. Use a table for an
inbox or comparison; prefer a small Mermaid flowchart for a dependency chain
or alternatives; include a text equivalent when the diagram matters.
Keep component/task/plan IDs and evidence references visible. Clearly mark
recommendations, unknowns, stale snapshots, and incomplete lists; never turn
a prose summary into an approval preview. Skott should be able to show the
same typed response with a generic, deterministic detail view, including when
generation fails or a diagram cannot render. Do not build a bespoke widget
for every command; build one trusted preview/control and reuse Blad.

#### Transcript presentation and copy-paste cleanliness

Traditional terminal UIs frequently place a vertical scrollbar track (`█` or `│`)
along the right edge of the screen. When an operator selects and copies multiple
lines of text using the terminal emulator's native mouse selection, these vertical
scrollbar characters are copied into the clipboard, polluting pasted snippets.

To eliminate clipboard pollution and consolidate presentation with
[Blad](blad-extended-viewer.md):

- **Scrollbar removed by default:** Disable the right-edge vertical scrollbar
  in the transcript panel by default (configurable in settings: `scrollbar = false`).
  The right edge consists purely of natural whitespace, allowing seamless
  multi-line terminal copy-paste.
- **Consolidated window location indicator:** Adopt Blad's compact window
  location indicator in the bottom footer status bar:
  `[ 45.2%] L1-35/120 SCROLL` (displaying `TOP` when scrolled to the start,
  `BOTTOM` when at the latest message, and `SCROLL` with percentage when navigating
  history).
- **Consolidated scrolling model:** Keyboard scrolling (`PageUp`, `PageDown`,
  `Up`, `Down`, `Home`, `End`) operates identically across both Krona conversation
  and Blad document tabs.

#### Thinking and reasoning visibility toggles

Reasoning-capable models (e.g. Claude Thinking, OpenAI o-series, Gemini Thinking)
produce intermediate deliberation tokens. While invaluable during active generation,
retaining full thinking blocks permanently in the transcript bloats the view and
requires extensive vertical scrolling.

Krona provides four thinking visibility modes, selectable via Menu or `:thinking <mode>`:

- **`Auto-compact` (Recommended default):** While reasoning is actively streaming,
  the thinking block renders live in an indented, muted block, providing immediate
  visual confirmation that the model is actively deliberating. The moment the model
  emits its first conversational token or tool call, the thinking block automatically
  collapses into a single summary line: `▼ Thought for 14s (820 tokens)`.
- **`Collapsed`:** Thinking blocks are always initially rendered as the compact
  summary line. Pressing `Enter` on the summary line or clicking it expands the
  full reasoning trace.
- **`Expanded`:** Thinking blocks remain permanently expanded in the transcript.
- **`Hidden`:** Thinking tokens are suppressed from the transcript display.
  Visibility does not imply recording; any retention is subject to the
  separate private transcript policy.

#### Tool call inspection and CLI command equivalency

Operators need to understand what tools the navigator or workspace agents invoke,
both for security auditing and to learn Kvist's deterministic interfaces:

- **Extended viewer integration:** Ask for recent completed reads or ask to
  inspect a read's parameters and results in a read-only Blad tab.
  Explicit tool details use YAML. The navigator interprets JSON command
  results and summarizes them; `Ctrl+V` enables verbose YAML display. Future
  action previews should preserve diff highlighting where applicable.
- **Deterministic CLI equivalency:** Show the corresponding CLI command when
  it has the same effect boundary. A command that takes a write lock or
  registers a shortcut is not equivalent to a read. A `kvist.task_get`
  invocation displays:
  ```text
  Tool: kvist.task_get(component="sav", task_id="acp-auth")
  Equivalent CLI: shown only if the published command matches this read.
  ```
  This demystifies model actions and educates the operator on the equivalent
  scriptable commands.
- **Future display modes:** Toggleable via Menu (`:tool-view <mode>`): `compact` (single-line
  summary), `detailed` (full parameters/results inline), `in-tab` (opens detailed
  view in a Blad tab), or `hidden`.

#### Unified theme engine and visual consistency

Visual fragmentation between components erodes trust. Skott (Krona host),
Blad (document and tool viewer), and Bark (deterministic shell) share a single,
unified theme engine:

- **Unified palette:** Centralized theme definitions supporting ANSI 16-color
  terminals and 24-bit TrueColor palettes (standard themes include `Dark`, `Light`,
  `Terminal Default`, `High Contrast`, `Nord`, and `Solarized`).
- **Shared visual geometry:**
  - **Top:** Integrated interactive Tab Strip replacing the top border.
  - **Left / Right:** Open margins without vertical box borders, preserving
    clean multi-line text selection.
  - **Bottom:** Unified status bar containing component focus, active mode,
    window location indicator, and keyboard affordances.
- **Centralized configuration:** Share user-level theme definitions and
  preferences, with mode-specific overrides from the
  [configuration design](unified-configuration-hierarchy.md). Do not reuse
  Krona's document-tab shortcut `F2` for a settings menu.

#### Architectural assessment: Ratatui vs. Zellij

Evaluating the terminal interface foundation for Kvist:

- **Ratatui (Immediate-mode Rust library):**
  - _Architecture:_ In-process, lightweight Rust rendering library using Crossterm.
  - _Strengths:_ Direct control over terminal layout and buffers; embeds seamlessly
    into the Skott binary without external dependencies or background processes;
    enables sub-viewport slicing for Blad integration (`blad.library/v1`); supports
    borderless transcripts for clean mouse copy-paste; zero PTY or daemon overhead.
  - _Fit:_ Perfectly aligns with Kvist's architectural principles of deterministic,
    local, self-contained components without persistent ambient background daemons.
- **Zellij (Terminal multiplexer & workspace):**
  - _Architecture:_ Standalone multiplexer application managing PTYs via a background
    server daemon and WASM plugin sandbox.
  - _Drawbacks:_ Zellij is an external application, not an embeddable UI library;
    requires running a background daemon and allocating PTY master/slave pairs for
    every pane; introduces terminal emulation edge cases; imposes mandatory pane
    borders (`│`, `─`) that break clean terminal text copying; complicates Kvist's
    strict host-owned confirmation and security boundaries.
- **Conclusion:** **Ratatui remains the correct architectural choice** for Kvist's
  native interactive host. Operators remain free to run Kvist inside Zellij or
  tmux if they desire external terminal multiplexing, but Kvist will not adopt
  Zellij as an internal framework.

Keep the navigation context small: pinned scope, a short tool menu,
current question and recent complete exchanges, compact status and evidence
references, and on-demand pages. Re-fetch authoritative state instead of
preserving an old queue graph in the prompt. Don't give the navigator full
intent bundles, raw logs, source trees, or independent-review transcripts by
default. Pin an explicit navigator override first; otherwise prefer a
compatible, configured model already loaded on the selected provider.
If there is no suitable loaded model, use a configured navigator/default
model within the operator's provider policy, or request selection. Do not
silently switch providers or start loading a model that would disrupt another
active session. Keep Maerg's configured architecture/planning profile for
actual intent drafting and its separate review and execution role bindings.
Allow an explicit navigator override to use the same model if desired, but
never share role contexts or change a protected task's approved model.
Local inspection remains possible without inference; disclose model/provider
and data scope before any remote inference. The selected model, prompt, and
tool annotations are usability inputs, not enforcement.

## First launch, help, and settings

The first-run wizard is a deterministic Skott host flow. It cannot depend
on the first agent it is configuring. Independently check for a project,
a compatible configured navigator, and the optional execution prerequisites.
Offer to open an existing project, initialize a new one, or leave without
writes. Show exact paths and refuse to overwrite unrelated files. Reuse
Maerg's initialization and Sav's existing setup/qualification flow; make
offline/manual setup and deferred setup visible. Only prompt for missing
or invalid prerequisites. Provisioning Galla or approving any task policy is
separate from configuring a navigator.

Show provider/model identity, config scope, network or billing implications,
and what data a test uses before discovery or qualification that needs those
capabilities. Confirm profile creation and role assignments separately
from project initialization; never silently grant protected execution.
Persist only completed steps, report what changed, and resume from actual
state after cancellation or failure. Already configured projects bypass the
wizard. An unavailable or incompatible model does not open Krona.
Status, troubleshooting and exact prepared actions remain available through
Bark and direct commands.

After setup, plain-language requests are the primary entry for all
operator workflows, including model profiles, role assignments, help,
troubleshooting and recovery. Implement those capabilities with the same
typed inspection and guarded effects as the CLI. Keep visible keyboard
controls for help and Bark when an agent cannot answer. Krona does not
duplicate Bark's settings commands.
Model choice for the navigator, enabling/removing a profile, and changing a
workflow role are separate operations. In-flight runs keep their bound
profiles and grants.

### Front-end agent role: Navigator

Krona prefers Sav's **`navigator`** registry binding (`[roles.navigator]`),
then `[roles.krona-fallback]`, then a sole eligible or uniquely matched
already-loaded profile before offering a choice. It is not a protected
Maerg execution role and does not inherit `developer`, `architect`, or
`security-reviewer` configuration. Future role management must keep that
separation:

- **Role and naming:** The navigator acts as the project guide, conversational
  concierge, and front-end instructor. While hospitality metaphors (concierge,
  host, receptionist, or waiter) capture aspects of welcoming the operator and
  serving requests, **`navigator`** is the established technical term in software
  engineering (pair-programming driver/navigator) and system operations: the
  navigator surveys the terrain, inspects maps and telemetry, answers
  architectural questions, and plots trajectories, while the operator retains
  the wheel and ultimate authority.
- **Responsibilities:** Drives Krona's primary conversational workspace (`F1`).
  Explains project state, runs read-only queries (`kvist.*`, `sovra.*`,
  `forma.*`), and helps compare options or draft ideas in chat. It invokes
  the public Kvist command surface at the operator's direction through the
  host broker. Kvist owns all project effects and durable evidence.
- **Performance profile:** The navigator is optimized for low turn latency,
  streaming responsiveness, and concise synthesis (e.g. conversational models
  with fast time-to-first-token and reliable tool-calling). It does not require
  the heavy offline compute profiles or sandbox capabilities reserved for deep
  code implementation (`developer`) or formal verification (`architect`).
- **Configuration and inspection:** Provision a native profile with `sav setup`
  `kvist agent setup`, or an existing registry definition. Launch discloses
  the effective model and endpoint before testing a fixed synthetic prompt.
  Navigator prompts and tool
  contexts remain strictly isolated from sandboxed task executions.

### Consolidated configuration hierarchy and XDG layout

Tools in Kvist (`kvist`, `skott`, `blad`, `sav`) must operate coherently as an
integrated suite while retaining full standalone utility when run individually,
even if no workspace has been initialized.

To prevent configuration duplication and eliminate the need to copy provider
endpoints or credentials into every repository, Kvist adopts standard Linux
[XDG Base Directory](https://specifications.freedesktop.org/basedir-spec/basedir-spec-latest.html)
guidance and a tiered inheritance hierarchy:

```text
┌────────────────────────────────────────────────────────┐
│ 1. CLI Flags (--theme, --model, --provider, --config)  │
├────────────────────────────────────────────────────────┤
│ 2. Environment Variables (KVIST_*, XDG_*)              │
├────────────────────────────────────────────────────────┤
│ 3. Project Local Override (.kvist/config.toml)         │
├────────────────────────────────────────────────────────┤
│ 4. Project Contract (kvist.toml in repo root)          │
├────────────────────────────────────────────────────────┤
│ 5. User Global Config ($XDG_CONFIG_HOME/kvist/)        │
│    - providers.toml (endpoints & credential references)│
│    - config.toml (user UI & role defaults)             │
│    - themes/ (custom user themes)                      │
├────────────────────────────────────────────────────────┤
│ 6. System Wide Config (/etc/kvist/ or $XDG_CONFIG_DIRS)│
│    - providers.toml (multi-user shared local GPU/APIs) │
│    - config.toml (system baseline defaults)            │
├────────────────────────────────────────────────────────┤
│ 7. Built-in Defaults (compiled-in fallbacks)           │
└────────────────────────────────────────────────────────┘
```

#### Shared provider configuration across projects and users

- **Configure providers once at user or machine scope:** Provider definitions
  (e.g., local `llama-server` endpoints, Ollama addresses, credential
  references, and profile metadata) live in `providers.toml`:
  - **User scope (`$XDG_CONFIG_HOME/kvist/providers.toml`, default `~/.config/kvist/providers.toml`):**
    Shared automatically across all projects opened by the user. An operator
    configures profiles through the existing Sav setup or registry paths.
    Projects reuse definitions; they do not acquire credentials.
  - **Multi-user machine sharing (`/etc/kvist/providers.toml` or `$XDG_CONFIG_DIRS/kvist/providers.toml`):**
    On shared workstations, lab servers, or multi-user GPU nodes, a system
    administrator can configure shared local GPU servers (e.g. a system-level
    `llama-server` or `vLLM` listening on `127.0.0.1:9931`) once in `/etc/kvist/providers.toml`.
    All users on the machine inherit these provider definitions out-of-the-box,
    eliminating redundant per-user setup while allowing individuals to add personal
    providers in their user directory.
- **Projects reference profiles, never raw secrets:** A repository's versioned
  `kvist.toml` binds logical roles (`navigator`, `developer`, `architect`) to
  named profiles (e.g. `profile = "qwen38-27b"`). It never contains hard-coded
  local loopback ports, network endpoints, or API keys, ensuring `kvist.toml`
  remains strictly portable, safe to commit to version control, and free of
  machine-specific facts.

#### Consolidated file set

1. **`providers.toml` (System & User scope):** Provider definitions, base URLs,
   token budgets, timeouts, and credential references.
2. **`config.toml` (System & User scope):** Default UI preferences (theme,
   scrollbar suppression, thinking visibility mode, tool call inspection depth),
   fallback role bindings when a project omits them, and keyboard mappings.
3. **`kvist.toml` (Project contract scope):** Versioned team repository contract:
   component root, test policies, sandbox enforcement rules, and role-to-profile
   bindings.
4. **`.kvist/config.toml` (Local project override scope):** Uncommitted, gitignored
   developer overrides for the current checkout (e.g. testing with an experimental
   local model profile).
5. **`themes/<name>.toml` (System & User scope):** Thematic color definitions
   shared identically across Skott, Blad, and Bark.

#### Zero-setup standalone tool operation

Every tool in the suite operates autonomously with zero prior initialization:

- **`blad` standalone:** Inspects files outside any workspace (`blad /var/log/syslog`).
  Reads theme from `$XDG_CONFIG_HOME/kvist/config.toml` or falls back to built-in
  defaults. No project files, daemon, or initialization required.
- **`skott` standalone:** Launched in any directory (`skott --cwd /tmp/scratch`).
  Discovers providers from `$XDG_CONFIG_HOME/kvist/providers.toml` (or `/etc/kvist/providers.toml`).
  If no providers are found, offers the standalone setup wizard and persists
  to user global config.
- **`kvist` in project:** Resolves providers from user/system scope and merges
  roles and policies from `kvist.toml`. If `kvist.toml` is absent, read-only
  commands still report project status or offer non-destructive setup.

See [Unified Configuration Hierarchy](unified-configuration-hierarchy.md) for
complete TOML schemas, multi-user deployment patterns, and migration tasks.

## Concurrency, switching, and resuming

Except for an explicit foreground handoff to Bark, terminal focus
does not transfer ownership. Separate **UI focus**, **conversation worker**,
and **run ownership**. First support one Kvist conversation plus a
read-only view of an independently owned run, reusing Sav's journal and
Skott's inspection mechanisms. A run can be launched from the existing CLI
for this pilot. Skott can answer while that run proceeds, and detaching the
observer does not cancel it. A later Skott-owned launch needs a supervised
owner with a durable run record and explicit shutdown behavior; closing the
last owning process cannot be treated as detaching an observer.

### Multi-tab concurrency and provider budgeting

Krona allows multiple tabs to execute concurrently in the background, limited
only by the active model's concurrent request capacity (`max_concurrent_requests`)
and host token context budget:

- **Independent background execution:** Switching focus between tabs does not
  pause or suspend a running session. A background tab continues streaming
  model tokens, awaiting tool responses, or observing task runs. For example,
  the navigator in `F1` can answer questions while an exploratory reproduction
  agent in `F2` compiles a test and a continuous run observer in `F3` streams
  task events.
- **Provider concurrency tracking:** Sav mediates model transport and enforces
  per-provider concurrency ceilings. If multiple tabs issue concurrent model
  requests exceeding the provider's active limit, Sav queues the excess
  requests in FIFO order without failing or dropping them. The affected tab's
  status indicator displays `queued (provider limit)` until a slot frees.
- **Context and memory isolation:** Each Skott session tab maintains its own
  isolated session identity, conversation history, and tool registrations.
  A session in one tab cannot pollute the token context or borrow permissions
  from another. Writable exploratory sessions keep disjoint working trees from
  protected task runs.

### Interleaving commands while awaiting tool calls

In traditional CLI or agent loops, the terminal freezes while a tool call
executes. Krona keeps the input composer fully active and responsive while
an agent or navigator awaits tool execution or model completion:

- **In-flight guidance and steering:** The operator can type supplemental guidance
  (e.g., _"Restrict search to sav/src"_, _"Skip the benchmark tests"_) while a tool
  is executing. The host injects this steering context directly into the pending turn
  or attaches it to the immediate next prompt.
- **Host keyboard controls:** Tab selection, help, and the Bark handoff
  do not need an agent round trip. The composer does not parse commands.
- **Immediate cancellation:** The operator can press `Esc`
  to cleanly abort an in-flight tool call or long model generation without
  waiting for a network or execution timeout.
- **Buffered turn entry:** The operator can compose and queue the next question or
  directive before the current turn completes; once the tool returns and the
  model finishes synthesizing, the queued prompt dispatches automatically.

### Tab model and shortcuts

| Key        | Target                                                                                                      |
| ---------- | ----------------------------------------------------------------------------------------------------------- |
| `F1`       | Fixed **Kvist** tab: the only Krona conversation for this project's window. It cannot be closed or rebound. |
| `F2`–`F11` | Ten direct-access slots for **Blad documents** and **Skott sessions**, including read-only run observers.   |
| `F12`      | Fixed **Tabs** shortcut: open the searchable tab picker and manager, including tabs in overflow.            |

#### Integrated tab strip replacing the transcript border

Skott replaces the static top transcript border line (`┌─────────┐`) with a live,
interactive **Tab Strip** that provides instant visibility into concurrent tabs:

```text
┌ [F1] Krona: ✓ idle │ [F2] sav/DESIGN.md │ ▶ [F3] Run #14: ⚙ test_handshake ◀ │ [F4] Repro: ⏳ tool ┐
```

- **Active tab highlight:** The currently focused tab is prominently highlighted
  (e.g. inverted colors, accent surface, and `▶ ... ◀` framing), distinguishing
  it clearly from background tabs.
- **Slot indicator & direct shortcut:** Each entry displays its shortcut badge
  (`[F1]`, `[F2]`, etc., or `Alt+1`..`Alt+0`), showing the operator how to switch
  to it at a glance.
- **Tab kind and title:** Identifies the target (e.g., `Krona`, `RFC-0001` (Forma),
  `sav/CONTRACT.md` (Blad), `Run #12` (Observer), `Repro` (Skott session)).
- **Real-time activity status ("what it is busy doing"):**
  - `✓ idle`: Session ready, awaiting operator input.
  - `● thinking`: Model inference currently streaming or reasoning.
  - `⏳ tool:<name>`: Tool call in progress (e.g. `⏳ tool:kvist.status`, `⏳ tool:cargo_test`).
  - `⚙ task:<phase>`: Run observer tracking an active task attempt and phase.
  - `⏸ input`: Blocked waiting for operator confirmation of an `ActionDescriptor`.
  - `⚠️ decision`: Blocked on a paused decision requiring human triage.
  - `💤 queued`: Awaiting provider request capacity.
- **Overflow indicator:** When the number of open tabs exceeds the available
  terminal columns, an overflow indicator (`[+3 more (F12)]`) appears at the
  right edge, clickable or accessible via `F12`.
- **Switching affordance:** The bottom status bar or tab strip margin displays
  glanceable navigation hints:
  `F1–F11 / Alt+1–0: switch • F12: tab manager • Ctrl+Tab: next • :tab <N>`.

Use **stable slots with least-recently-used demotion**, not a constantly
reordered keyboard row. Open into the lowest free slot. When full, opening
or explicitly promoting a tab demotes the least-recently-focused slot to
overflow, skipping pinned slots; an open that cannot evict a slot still
appears in overflow and can take focus. Never close, cancel or reroute a tab
to make room. Switching alone does not renumber other slots. Closing a tab
frees its slot; it does not pull another tab into that slot silently. The picker
opens on the current tab; Enter selects, and Esc returns without changing focus.
It also supports pin/rebind and close. The picker works during runs and without a
model. Function keys are the primary bindings, but terminal emulators or
window managers sometimes intercept them (e.g. `F1` for terminal help or
`F11` for fullscreen). Provide standard fallback bindings:

- `Ctrl+Tab` / `Ctrl+Shift+Tab`: sequential next / previous tab switching.
- `Alt+1` through `Alt+0`: direct slot access for slots 1 through 10
  (aliasing `F1` through `F10`).
- Deterministic composer commands: `:tabs` or `:pick` opens the tab manager
  dialogue; `:tab <N>` switches directly to slot `N`.
  Krona owns this keymap before routing to an embedded view; the standalone
  Skott/Blad bindings and Bark's help/menu remain unchanged.

“Open the design for this component” resolves a stable, project-scoped
document reference through Maerg (`kvist.document_resolve`) and opens it in an
embedded read-only **Blad** tab. Do not copy the full document into the model
context just to display it. Skott's tab controller embeds Blad using the
`blad.library/v1` viewer API: Skott owns the sub-viewport boundaries and passes
terminal dimensions and scroll/search key events to Blad's viewer state, while
Blad renders styled text and admitted Mermaid diagrams directly to the designated
sub-region without spawning a separate terminal process or thread.
Reuse the same tab for the same document/revision; distinguish a
tracked current view refreshed on request from a frozen approval or evidence
snapshot. Preserve scroll state on switching and show changed, missing or
stale references. Do not auto-follow links, hand off to an editor, or open
arbitrary paths/URLs on model output.

“Start a Skott session to reproduce this issue” prepares a typed session
descriptor with purpose, scope, backend/profile, resource and access limits,
and ownership. Show and confirm it before creating a worker, handing off
prompt/context, or starting inference. A scoped protected Maerg task is
started through Maerg and observed in its own tab; a general-purpose Skott
session is not a protected task. A new Skott tab does not inherit Krona's
conversation, MCP tools, credentials or grants. Multiple sessions can be live
up to provider and local budgets; a queued session is not running. Closing
Blad or detaching an observer closes the view only. For an owned worker, offer
keep-running in overflow, stop, or detach only if an independent owner
actually exists. Let the operator list, focus, inspect and manage sessions
from the Kvist tab. Guidance and cancellation are typed, owner-checked
actions bound to the exact session/run ID; never route them by slot number
or current focus alone. Restore tab bookmarks, not workers or implicit
approvals.

| Operator action              | Proposed semantics                                                                                                                                                                                                                                                                                                                                                                                               |
| ---------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Switch / detach**          | Leave the worker or independent run alone. Preserve the tab's draft and view, and show fresh run state on return.                                                                                                                                                                                                                                                                                                |
| **Park conversation**        | In memory first. If requested mid-turn, honor it at the next safe model-turn boundary: finish and record any dispatched tool/result pair, mark remaining proposals explicitly not executed, and stop before the next request. If effects are uncertain, record that fact and reconcile before continuing. Parking does not cancel or checkpoint a task run.                                                      |
| **Reopen after exit**        | Pass the agent readiness gate. Explicitly reopen a bounded, checkout-scoped bookmark for a document or retained-run view. Re-fetch current state, without restoring chat, pending work, or authority. A previously dispatched operation is inspected, never replayed. A changed target needs a new exact preview. |
| **Stop / resume a task run** | Separate operator controls. An owned cancellation stops future work and may leave partial or unknown effects; it is not rollback. Resume uses Maerg's [retained state and recovery fences](../recovery.md#retained-continuous-runs), not a language-model snapshot. If safe ownership or recovery is unclear, surface the existing recovery path.                                                                |

This preserves practical continuity without promising exact restoration of
a model's hidden state, provider cache, or tool execution. Persisting a
complete, typed conversation checkpoint could be a later convenience; the
bookmark and live re-query should be tried first. Existing transcripts are
private diagnostics and can contain sensitive text. Keep bookmarks and
transcripts private and outside writable task scopes. View bookmarks stay
in private XDG state; future transcript storage follows the separate
[runtime consolidation design](runtime-state-and-session-consolidation.md).
Keep canonical intent, results, approvals, and attempt evidence in Maerg's
durable project records.

## Whole-project use

Support both greenfield projects and existing codebases; use the same
artifacts and gates in either path. Krona is a guide across stages, not
another lifecycle state machine. Return current evidence, the next legal
action, and any missing capability rather than suggesting success when
an integration does not exist.

| Stage                | What the operator can do in Krona                                                                                                                                                                          | Authority and evidence                                                                                                                                                                               |
| -------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Start or adopt       | Initialize or inspect a project; interview about goals and constraints; prepare onboarding or reverse-discovery drafts without claiming to reconstruct original intent.                                    | Maerg initialization/import; human decides whether drafts become intent.                                                                                                                             |
| Design and plan      | Draft vision, architecture, root constraints, components and local artifacts; map dependencies; review deltas in Blad; shape material changes through Forma.                                               | Exact human project/component acceptance. Implement missing project-level acceptance capabilities before claiming this path is covered.                                                              |
| Implement and verify | Inspect ordered work, approve execution policy, implement with white-box tests, run independent public-contract tests, follow runs, discuss and resolve pauses through Sovra, and recover failed attempts. | Maerg queues and promotion, Galla enforcement, independent security and compliance evidence; checkpoints are not acceptance.                                                                         |
| Release and deploy   | Assemble a release candidate from accepted work, prepare and inspect CI/release/deployment plans, approve an explicit operation, observe results, and inspect rollback or recovery.                        | First guide external/manual actions and import their evidence. Automated publication/deployment is a later typed integration, not an unrestricted command tool or a capability of today's MCP pilot. |
| Operate and maintain | Inspect incidents and supplied operational evidence, propose patches or deprecation in Forma, prioritize and resolve work, verify fixes, and plan rollback or component retirement.                        | Preserve acceptance and evidence lineage; emergency workflows do not bypass recovery, reviewer independence, or explicit authority.                                                                  |

For automated release work, require a separately approved release policy and
bound adapter; include the immutable artifact/build identity, destination
and environment, expected changes, preflight checks and rollback/recovery
strategy in the preview. Keep secrets in a separately authorized host/CI
credential boundary, never the navigator context or a task sandbox. Publish,
deploy and rollback are separate operations; do not retry an uncertain
external effect without reconciling its observed state. Require a disposable
target qualification before any production integration. No production
credential, network or daemon is needed for core use.

For example, “Support unattended upgrades” starts as a Forma discussion.
The operator reviews the affected contracts in Blad, accepts the proposal's
direction, and separately confirms the intent and implementation-first delivery plan.
If verification uncovers an incompatible format, Sovra can compare migration
options while unrelated work continues. The operator confirms the exact
resolution, then reviews independent evidence and separately approves the
release or deployment. If a rehearsal fails, Krona shows the recorded
failure and available recovery; it does not infer a deploy, rollback or
changed compatibility policy from the conversation.

## Tradeoffs and failure modes

| Benefit                                                                    | Cost or risk                                                                                                                                                                                                                | Design response                                                                                                                                                                                                                                      |
| -------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Ask across components without memorizing commands; views fit the question. | A fluent answer can omit a blocker, hallucinate a dependency, or appear to impersonate an approval.                                                                                                                         | Show direct evidence links and unknowns, expose the structured result, and render approvals outside assistant output.                                                                                                                                |
| Share Skott's presentation and Sav's model/runtime path.                   | Savings in custom views are traded for schemas, tool routing, approval UI, session ownership, and model latency/cost.                                                                                                       | Start with two standard operator surfaces: chat and a deterministic detail/confirmation view. Measure against Bark before removing it.                                                                                                               |
| Discuss decisions without holding up unrelated work.                       | Stale reads, overlapping writers, provider contention, or lost replies can give a false impression of progress.                                                                                                             | Scope revisions and locks, isolate writable tabs, use independent observers, and reconcile durable outcomes before retry.                                                                                                                            |
| Restrict the navigator to Kvist.                                           | Tool output and repository prose can carry prompt injections; Markdown can contain terminal controls, fake prompts, or deceptive links. A remote model may receive sensitive project information even with read-only tools. | Treat retrieved prose as data, enforce schema/scope/effect checks in code, escape controls, don't auto-open links, minimize/redact returned excerpts, and make remote data policy explicit. Do not feed unbounded or unredacted stderr to the model. |

Typing through a model is not too dangerous **if its authority ends at
reading and proposing**. A persona that promises to ask first is not enough:
an agent with a shell, a writable mount, or a model-callable apply endpoint
could bypass the UX. The proposed boundary protects against model and
payload behavior, not a compromised OS, trusted binary, or a malicious
operator process with the same host permissions.

## Delivery and decision gates

1. **Read-only default.** Adapt a small set
   of Maerg status, inbox, decision and run projections (`kvist.*`,
   `sovra.list`/`get`, and `forma.list`/`get`). This aligns with
   [Sovra Phase 1](decision-engine.md#delivery-and-bark-transition) and
   [Forma Phase 1](forma.md#8-delivery-and-verification).
   Wire one native Skott mode and deterministic Blad details. Keep
   inspection without a provider in Bark. Compare three pilot workflows in Bark and Skott: finding
   blockers, understanding a paused decision, and watching unrelated work while
   asking about it. Check that the reported IDs, dependency edges and incomplete
   states match the typed results, not just that the prose reads well. Run
   the comparisons under both idle and busy provider conditions: the busy
   condition keeps a local provider serving work while the operator asks,
   because a pilot that passes only when the model is idle overstates daily
   usability.
2. **One confirmed mutation.** Pilot applying an already prepared, reviewed
   decision without starting a run. This implements
   [Sovra Phase 2](decision-engine.md#delivery-and-bark-transition) using the
   `ActionDescriptor` wire contract. Reuse Maerg's exact preview and guards,
   then add explicit preparation, separate execution controls, and other
   actions only if justified. Exercise fake approval text, injected tool
   results, stale or off-page changes, duplicate dispatch, a lost reply,
   unreachable blockers, and concurrent CLI activity. A denied or stale
   action must leave the canonical state unchanged; one approved fixture
   must produce exactly the reviewed effect and no run or commit.
3. **Independent sessions.** Add observable background ownership, switching
   and bounded bookmarks before more concurrent inference. Deliver the
   `F1`–`F12` tab model with LRU slot demotion, Blad document embedding,
   and fallback shortcuts (`Ctrl+Tab`, `Alt+1`..`Alt+0`, `:tabs`, `:pick`).
   Verify that detaching does not cancel, cross-tab events/controls cannot target
   the wrong run, and interruption before or after a tool result cannot
   authorize replay. Measure input responsiveness with a busy provider and
   retain explicit cancellation and recovery.
4. **Cover the lifecycle.** Deliver wizard/recovery, model and role
   management, full Forma and Sovra subsystems, project/component intent,
   protected execution, release planning and evidence, and maintenance. This
   incorporates [Sovra Phases 3 & 4](decision-engine.md#delivery-and-bark-transition)
   (explicit preparation, dismissal, advisory discussion, and deferred approvals)
   and [Forma Phases 2 & 3](forma.md#8-delivery-and-verification)
   (drafting, review, disposition, and delivery slices). Run one greenfield and
   one existing-project journey, including recovery from interrupted work, an
   obsolete task, a failed release rehearsal and a provider outage. Qualify typed
   release adapters separately against a disposable target; do not make automated
   production deployment a prerequisite for the local workspace.
5. **Qualify full workflow parity.** Confirm offline triage, exact approval,
   progress, history, terminal fallback and complete workflows in practice (incorporating
   [Forma Phase 4](forma.md#8-delivery-and-verification) for
   guarded multi-component sequencing). Compare operator steps, time to
   actionable answer and model cost with Bark; define acceptable budgets
   before the pilot. Verify Bark remains a supported deterministic shell and
   the CLI remains scriptable. Exercise the [command coverage routes](#command-and-feature-coverage)
   for each feature; native integration need not block deterministic
   access. Do not retire existing Bark or standalone behavior as part of
   delivering native Krona views.

Use deterministic fixtures and a fake model/client before native Linux
isolation and provider qualification. Pin malformed and oversized JSON,
protocol stdout purity, unavailable-provider fallback, and read-only
behavior with byte-for-byte unchanged project artifacts. Exercise all
twelve function keys (including F12 selection and cancellation),
overflow/pinning, fallback shortcuts, focus isolation,
no automatic actions after restart, terminal resize and disconnects in
PTY tests. Test setup for fresh, partially initialized, and existing
projects, with failed provider checks and declined permission; verify no
hidden writes or network calls. Require independent security review and
compliance evidence before promoting a conversational effect path.

On acceptance, update `VISION.md`, `ARCHITECTURE.md`, the interaction ADR
and command design; amend `ROOT_CONTRACT.md` only for separately approved
global authority changes. Update Maerg (workflow/CLI/retained state),
Skott (host/session/tab/setup), and any touched Blad (embeddable view)
or Sav (shared setup/runtime) requirements, contracts, designs and ordered
queues before implementation. Own versioned schemas with the provider.
Galla's existing enforcement boundary is reused; no protocol change is
assumed. Reconcile overlapping *unshipped* Bark decision-view work as
described in [Sovra](decision-engine.md#delivery-and-bark-transition),
without removing shipped controls. This proposal does not approve any of
those changes or rewrite task history.
