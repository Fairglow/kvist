# Krona: Kvist's conversational workspace

**Status:** Proposal for human review, not accepted architecture or an
implemented interface.

## Recommendation

Make **Krona the primary interactive interface to Kvist**, delivered first as
an opt-in pilot. Krona is a Kvist mode of the Skott TUI, not another terminal
application to maintain. The operator directs the whole project in plain
language: ask questions, compare decisions, shape proposals, inspect
documents, and manage work. An agent uses typed tools and presents their
results in Markdown or Mermaid. **Maerg owns workflow state and guards;
only the operator can approve an exact effect.**

Keep **Bark** as the model-independent command shell with completion,
history, sticky scope, help and settings, and keep the **headless CLI** for
scripts, offline inspection and recovery. Bark keeps command output and run
controls, not its own embedded Skott conversation or dedicated decision
view. Do not fork the workflow engine or make MCP the only way to operate
Kvist. At cutover, bare `kvist` on a
terminal opens Krona; `kvist shell` explicitly opens Bark. Explicit commands,
`--help`, and noninteractive output neither launch Krona nor prompt for
setup. The proposed selector grammar is in the
[command-set design](../command-set.md#proposed-krona-era-cli-and-bark-scope).

The idea is strongest where intent is hard to express as a command or a fixed
screen: "What is blocked, and which of these decisions would unlock the most
work?" It is weakest where predictability matters more than conversation:
recovering an interrupted operation, comparing exact changes, or issuing a
known command. Use the model for the former and keep deterministic paths for
the latter.

**Krona** is a good name: it is the crown in Swedish *trädkrona*, the canopy
where the tree's work becomes visible. Used alone it can also mean a crown
or a currency, so introduce it as **Krona, the Kvist workspace**. The longer
Trädkrona is more literal but less convenient. **Sovra** (sift or select)
and **Forma** (shape) are apt names for workflow subsystems, not new peer
components. Name the user-facing actions in plain language: “Decisions” and
“Proposals”.

## What exists today

| Surface | Reuse | Do not assume |
| --- | --- | --- |
| [Maerg and Bark](../../maerg/CONTRACT.md#markdown-first-output-and-the-interactive-tui) | Typed inspection and decision plans, exact approval, protected execution, checkpoints, and recovery. Bark also has command completion, component history, and live task controls. | The embedded Skott pane already supports independent free-form work alongside protected execution, or all Bark maintenance disappears with a chat front end. |
| [Skott](../../skott/CONTRACT.md#behavioral-guarantees), [Sav](../decisions/0015-shared-runtime-and-run-inspection.md), and [Blad](../../blad/docs/USAGE.md#mermaid-diagrams) | Skott's native conversation and terminal UI, Sav's model registry and journal/observer split, and Blad's Markdown and admitted Mermaid subset. | Skott already has this restricted MCP mode, concurrently active session tabs, or runnable checkpoints. Current history replay is diagnostic display, not execution resume. |
| [Galla](../../galla/CONTRACT.md#provided-interfaces) | Independently enforces approved filesystem/process boundaries. Its external-agent session reserves payload stdio for ACP and permits a narrow optional inference relay. | That ACP lane is a general MCP tunnel, that a sandbox should be nested, or that Galla can authorize workflow changes. |
| [Sovra](decision-engine.md) and [Forma](proposal-lifecycle.md) | Existing Maerg decision and new-work plan machinery. | The planned Bark decision view, dedicated MCP namespaces, and full proposal lifecycle are not shipped. The conversational decision flow replaces the planned Bark-specific UI, not the decision engine. |

This complements [ADR 0015](../decisions/0015-shared-runtime-and-run-inspection.md):
Skott owns presentation, Sav owns shared model/runtime mechanics, Maerg owns
protected workflow authority, and Galla owns enforcement. It does not silently
supersede [ADR 0016](../decisions/0016-markdown-first-tui-and-blad-integration.md)
or the Markdown-first vision. CLI Markdown and report semantics remain;
the new MCP surface returns typed JSON. Before the default changes,
explicitly accept the affected project intent and a superseding interaction
ADR.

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
  Use the existing `kvist` and `skott` binaries initially: the CLI can start
  the Skott host with an explicitly resolved project and trusted executable
  identity; the host starts a dedicated Kvist server entry, never the default
  interactive entry again. No Rust dependency cycle or separate Krona crate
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
  expose state to the wrong payload. A future sandboxed external *Kvist
  adviser* would need a deliberately scoped host broker, not a reused ACP
  stream, broad socket mount, or nested Galla.

### MCP surface

Start with three separately documented tool namespaces on **one**
project-scoped MCP connection. Prefixes below are illustrative tool names,
not shipped interfaces.

| Namespace | Owns | First tools |
| --- | --- | --- |
| `kvist.*` | Maerg project, component, task, run, evidence, and versioned document projections | `status`, `task_get`, `run_get`, `document_resolve` |
| `sovra.*` | [Decision inbox, choices and resolution preparation](decision-engine.md) | `list`, `get`, later `compare` and `prepare_resolution` |
| `forma.*` | [Proposal intake, review and change preparation](proposal-lifecycle.md) | `list`, `get`, later `prepare_draft` and `preview_delivery` |

These are independent contracts with one Maerg implementation boundary, not
three daemons or three copies of the queue. Skott session/tab operations
are host capabilities, not Maerg workflow tools. The navigator can request a
Blad tab for a validated reference or prepare a session/action descriptor;
the host binds it to the originating user request and performs any required
confirmation. Do not mirror every CLI flag, expose arbitrary file reading
or generic command execution, or put approval or recovery controls on
the model tool list.
Third-party MCP clients can start with the same read-only surface; access to
that surface is not an approval credential. Third-party client support is
deferred until gate 1 passes; the pilot ships the Skott-hosted surface only.
Keep grant changes, dependency acquisition, and recovery on the
deterministic path in the pilot. Adding a conversational entry for any of
them later requires a typed preview and its own authority checks, not an
unrestricted tool.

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
   [existing exact-plan workflow](../../maerg/CONTRACT.md#deterministic-decisions)
   and its review or explicit-exception checks; don't invent a second
   acceptance rule. A recommendation, edited chat message, or draft does not
   authorize the preview.
2. **Confirm.** Skott renders a host-owned panel or terminal prompt, visually
   distinct from chat Markdown. Show the pinned worktree, target, action,
   rationale, expected effects, exact change set or its browsable full preview,
   review/exception status where relevant, and whether it will start work or
   commit. Defer/deny is always available, and no effectful choice is
   preselected. A keypress or reserved plain-text confirmation consumed by
   the host works; a conversational "yes", pasted tool text, or generated
   button imitation never counts. Bind confirmation to the frozen preview
   and selected action, not to a tool name or category of future actions.
   Disarm it on dismissal, target change or tab switch. Opening a linked
   preview in Blad never confirms it; returning requires a fresh deliberate
   confirmation. Neither a prompt replay nor an event from another tab
   can dispatch the action.
3. **Dispatch and verify.** Only the trusted host may invoke the approved path,
   initially through existing exact-approval CLI operations where available
   (fixed executable and typed arguments, no shell). The MCP surface has no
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
wizard. An unavailable or incompatible model leaves local status, document
reading, troubleshooting, exact prepared actions and access to Bark/CLI
usable; it must not trigger an automatic switch to a different provider.

After setup, plain-language requests are the primary entry for all
operator workflows, including model profiles, role assignments, help,
troubleshooting and recovery. Implement those capabilities with the same
typed inspection and guarded effects as the CLI. Keep visible deterministic
commands for help, diagnostics, reopening setup and retrying a connection
when the agent cannot answer. These are discoverable from the composer and
status line; Krona does not duplicate Bark's help and settings overlays.
Model choice for the navigator, enabling/removing a profile, and changing a
workflow role are separate operations. In-flight runs keep their bound
profiles and grants.

## Concurrency, switching, and resuming

The terminal doesn't have to lock. Separate **UI focus**, **conversation
worker**, and **run ownership**. First support one Kvist conversation plus a
read-only view of an independently owned run, reusing Sav's journal and
Skott's inspection mechanisms. A run can be launched from the existing CLI
for this pilot. Skott can answer while that run proceeds, and detaching the
observer does not cancel it. A later Skott-owned launch needs a supervised
owner with a durable run record and explicit shutdown behavior; closing the
last owning process cannot be treated as detaching an observer.

Then add Skott tabs with isolated session identities, model context, tool
registries, and input/event routing. A Kvist tab observes protected work;
ordinary workspace tabs are separate sessions, not additional protected
Maerg workers. Use disjoint worktrees/scopes for writable exploratory work
concurrent with protected work; do not grant an ordinary workspace agent
write access to the active protected worktree or its evidence. Maerg keeps
its existing component locks, operation fences, and scheduler limits.
Switching tabs neither grants more task concurrency nor pauses a running
operation. Bound workers and requests per provider; where a serving model
serializes inference or can't host the necessary models, show the queue and
keep reads and terminal navigation responsive. Avoid a new daemon or
parallel scheduler simply to get tabs.

### Tab model and shortcuts

| Key | Target |
| --- | --- |
| `F1` | Fixed **Kvist** tab: the only Krona conversation for this project's window. It cannot be closed or rebound. |
| `F2`–`F11` | Ten direct-access slots for **Blad documents** and **Skott sessions**, including read-only run observers. |
| `F12` | Fixed **Tabs** shortcut: open the searchable tab picker and manager, including tabs in overflow. |

Use **stable slots with least-recently-used demotion**, not a constantly
reordered keyboard row. Open into the lowest free slot. When full, opening
or explicitly promoting a tab demotes the least-recently-focused slot to
overflow, skipping pinned slots; an open that cannot evict a slot still
appears in overflow and can take focus. Never close, cancel or reroute a tab
to make room. Switching alone does not renumber other slots. Closing a tab
frees its slot; it does not pull another tab into that slot silently. The tab
bar shows key, type, title and activity. The picker opens on the current
tab; Enter selects, and Esc returns without changing focus. It also
supports pin/rebind and close. The picker works during runs and without a
model. Supply a next/previous-tab binding and a deterministic composer
command to open the picker when function keys are intercepted.
Krona owns this keymap before routing to an embedded view; the standalone
Skott/Blad bindings and Bark's help/menu remain unchanged.

“Open the design for this component” resolves a stable, project-scoped
document reference through Maerg and opens it in an embedded read-only
**Blad** tab. Do not copy the full document into the model context just to
display it. Reuse the same tab for the same document/revision; distinguish a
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

| Operator action | Proposed semantics |
| --- | --- |
| **Switch / detach** | Leave the worker or independent run alone. Preserve the tab's draft and view, and show fresh run state on return. |
| **Park conversation** | In memory first. If requested mid-turn, honor it at the next safe model-turn boundary: finish and record any dispatched tool/result pair, mark remaining proposals explicitly not executed, and stop before the next request. If effects are uncertain, record that fact and reconcile before continuing. Parking does not cancel or checkpoint a task run. |
| **Reopen after exit** | Start a new navigator conversation with a bounded, versioned private bookmark: project/worktree identity, focus, optional redacted recap, and plan/run IDs or event cursor. Re-fetch current state. Do not restore approval tokens, pending calls, unsubmitted confirmations, or inferred authority. A previously dispatched operation is inspected, never replayed. A changed target needs a new exact preview. |
| **Stop / resume a task run** | Separate operator controls. An owned cancellation stops future work and may leave partial or unknown effects; it is not rollback. Resume uses Maerg's [retained state and recovery fences](../recovery.md#retained-continuous-runs), not a language-model snapshot. If safe ownership or recovery is unclear, surface the existing recovery path. |

This preserves practical continuity without promising exact restoration of
a model's hidden state, provider cache, or tool execution. Persisting a
complete, typed conversation checkpoint could be a later convenience; the
bookmark and live re-query should be tried first. Existing transcripts are
private diagnostics and can contain sensitive text. Keep bookmarks and
transcripts bounded and private outside writable task scopes, and keep
canonical intent, results, approvals, and attempt evidence in Maerg's
durable project records.

## Whole-project use

Support both greenfield projects and existing codebases; use the same
artifacts and gates in either path. Krona is a guide across stages, not
another lifecycle state machine. Return current evidence, the next legal
action, and any missing capability rather than suggesting success when
an integration does not exist.

| Stage | What the operator can do in Krona | Authority and evidence |
| --- | --- | --- |
| Start or adopt | Initialize or inspect a project; interview about goals and constraints; prepare onboarding or reverse-discovery drafts without claiming to reconstruct original intent. | Maerg initialization/import; human decides whether drafts become intent. |
| Design and plan | Draft vision, architecture, root constraints, components and local artifacts; map dependencies; review deltas in Blad; shape material changes through Forma. | Exact human project/component acceptance. Implement missing project-level acceptance capabilities before claiming this path is covered. |
| Implement and verify | Inspect ordered work, approve execution policy, implement with white-box tests, run independent public-contract tests, follow runs, discuss and resolve pauses through Sovra, and recover failed attempts. | Maerg queues and promotion, Galla enforcement, independent security and compliance evidence; checkpoints are not acceptance. |
| Release and deploy | Assemble a release candidate from accepted work, prepare and inspect CI/release/deployment plans, approve an explicit operation, observe results, and inspect rollback or recovery. | First guide external/manual actions and import their evidence. Automated publication/deployment is a later typed integration, not an unrestricted command tool or a capability of today's MCP pilot. |
| Operate and maintain | Inspect incidents and supplied operational evidence, propose patches or deprecation in Forma, prioritize and resolve work, verify fixes, and plan rollback or component retirement. | Preserve acceptance and evidence lineage; emergency workflows do not bypass recovery, reviewer independence, or explicit authority. |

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

| Benefit | Cost or risk | Design response |
| --- | --- | --- |
| Ask across components without memorizing commands; views fit the question. | A fluent answer can omit a blocker, hallucinate a dependency, or appear to impersonate an approval. | Show direct evidence links and unknowns, expose the structured result, and render approvals outside assistant output. |
| Share Skott's presentation and Sav's model/runtime path. | Savings in custom views are traded for schemas, tool routing, approval UI, session ownership, and model latency/cost. | Start with two standard operator surfaces: chat and a deterministic detail/confirmation view. Measure against Bark before removing it. |
| Discuss decisions without holding up unrelated work. | Stale reads, overlapping writers, provider contention, or lost replies can give a false impression of progress. | Scope revisions and locks, isolate writable tabs, use independent observers, and reconcile durable outcomes before retry. |
| Restrict the navigator to Kvist. | Tool output and repository prose can carry prompt injections; Markdown can contain terminal controls, fake prompts, or deceptive links. A remote model may receive sensitive project information even with read-only tools. | Treat retrieved prose as data, enforce schema/scope/effect checks in code, escape controls, don't auto-open links, minimize/redact returned excerpts, and make remote data policy explicit. Do not feed unbounded or unredacted stderr to the model. |

Typing through a model is not too dangerous **if its authority ends at
reading and proposing**. A persona that promises to ask first is not enough:
an agent with a shell, a writable mount, or a model-callable apply endpoint
could bypass the UX. The proposed boundary protects against model and
payload behavior, not a compromised OS, trusted binary, or a malicious
operator process with the same host permissions.

## Delivery and decision gates

1. **Read-only, opt-in.** Approve the affected intent first. Adapt a small set
   of Maerg status, inbox, decision and run projections. Wire one native Skott
   mode, a raw/detail fallback, and offline inspection without a provider.
   Compare three pilot workflows in Bark and Skott: finding blockers,
   understanding a paused decision, and watching unrelated work while asking
   about it. Check that the reported IDs, dependency edges and incomplete
   states match the typed results, not just that the prose reads well. Run
   the comparisons under both idle and busy provider conditions: the busy
   condition keeps a local provider serving work while the operator asks,
   because a pilot that passes only when the model is idle overstates daily
   usability.
2. **One confirmed mutation.** Pilot applying an already prepared, reviewed
   decision without starting a run. Reuse Maerg's exact preview and guards,
   then add explicit preparation, separate execution controls, and other
   actions only if justified. Exercise fake approval text, injected tool
   results, stale or off-page changes, duplicate dispatch, a lost reply,
   unreachable blockers, and concurrent CLI activity. A denied or stale
   action must leave the canonical state unchanged; one approved fixture
   must produce exactly the reviewed effect and no run or commit.
3. **Independent sessions.** Add observable background ownership, switching
   and bounded bookmarks before more concurrent inference. Verify that
   detaching does not cancel, cross-tab events/controls cannot target the
   wrong run, and interruption before or after a tool result cannot
   authorize replay. Measure input responsiveness with a busy provider and
   retain explicit cancellation and recovery.
4. **Cover the lifecycle.** Deliver wizard/recovery, model and role
   management, Forma and Sovra, project/component intent, protected
   execution, release planning and evidence, and maintenance. Run one
   greenfield and one existing-project journey, including recovery from
   interrupted work, an obsolete task, a failed release rehearsal and a
   provider outage. Qualify typed release adapters separately against a
   disposable target; do not make automated production deployment a
   prerequisite for the local workspace.
5. **Make Krona primary.** Approve the interaction ADR and cut over only
   after confirming offline triage, exact approval, progress, history,
   terminal fallback and complete workflows in practice. Compare operator
   steps, time to actionable answer and model cost with Bark; define
   acceptable budgets before the pilot. Verify Bark remains a supported
   deterministic shell and the CLI remains scriptable. Retire only the
   superseded interactive work, not its evidence or reusable behavior.

Use deterministic fixtures and a fake model/client before native Linux
isolation and provider qualification. Pin malformed and oversized JSON,
protocol stdout purity, unavailable-provider fallback, and read-only
behavior with byte-for-byte unchanged project artifacts. Exercise all
twelve function keys (including F12 selection and cancellation),
overflow/pinning, fallback shortcuts, focus isolation,
no automatic actions after restart, terminal resize and disconnects in
PTY tests. Test setup for fresh, partially initialized, and existing
projects, with failed provider checks and declined permission; verify no
hidden writes or network calls. Require independent security review of the
model/host approval boundary and independent compliance evidence before
default cutover.

On acceptance, update `VISION.md`, `ARCHITECTURE.md`, the interaction ADR
and command design; amend `ROOT_CONTRACT.md` only for separately approved
global authority changes. Update Maerg (workflow/CLI/retained state),
Skott (host/session/tab/setup), and any touched Blad (embeddable view)
or Sav (shared setup/runtime) requirements, contracts, designs and ordered
queues before implementation. Own versioned schemas with the provider.
Galla's existing enforcement boundary is reused; no protocol change is
assumed. Explicitly review the superseded Bark View/Split and decision-view
queue as described in [Sovra](decision-engine.md#delivery-and-bark-transition).
This proposal does not approve any of those changes or rewrite task history.
