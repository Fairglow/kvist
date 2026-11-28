# Kvist in Skott: a conversational workspace over MCP

**Status:** Proposal for human review, not accepted architecture or an
implemented interface.

## Recommendation

Add an opt-in **Kvist mode in Skott**. Let the user ask questions and develop
plans in plain language. Let the model select narrow Kvist tools and turn
their structured results into useful Markdown, using Mermaid when a diagram
clarifies the work. Let **Maerg, not the model, enforce workflow rules and
apply changes only after the operator confirms the exact action**.

Keep Bark, the existing Kvist workspace, and the headless CLI. Pilot this as
an alternative, not a cutover. Skott could eventually replace most of Bark's
presentation and become the default interactive entry. Kvist should not
become *only* an MCP server: an offline, deterministic CLI is useful for
scripting, incident recovery, and working without a model. MCP is another
entry point to the same workflow engine, not a new source of truth.

The idea is strongest where intent is hard to express as a command or a fixed
screen: "What is blocked, and which of these decisions would unlock the most
work?" It is weakest where predictability matters more than conversation:
recovering an interrupted operation, comparing exact changes, or issuing a
known command. Use the model for the former and keep deterministic paths for
the latter.

## What exists today

| Surface | Reuse | Do not assume |
| --- | --- | --- |
| [Maerg and Bark](../../maerg/CONTRACT.md#markdown-first-output-and-the-interactive-tui) | Typed inspection and decision plans, exact approval, protected execution, checkpoints, and recovery. Bark also has command completion, component history, and live task controls. | The embedded Skott pane already supports independent free-form work alongside protected execution, or all Bark maintenance disappears with a chat front end. |
| [Skott](../../skott/CONTRACT.md#behavioral-guarantees), [Sav](../decisions/0015-shared-runtime-and-run-inspection.md), and [Blad](../../blad/docs/USAGE.md#mermaid-diagrams) | Skott's native conversation and terminal UI, Sav's model registry and journal/observer split, and Blad's Markdown and admitted Mermaid subset. | Skott already has this restricted MCP mode, concurrently active session tabs, or runnable checkpoints. Current history replay is diagnostic display, not execution resume. |
| [Galla](../../galla/CONTRACT.md#provided-interfaces) | Independently enforces approved filesystem/process boundaries. Its external-agent session reserves payload stdio for ACP and permits a narrow optional inference relay. | That ACP lane is a general MCP tunnel, that a sandbox should be nested, or that Galla can authorize workflow changes. |
| [Gren](../gren.md) | A useful interaction model: inspect, compare, discuss, explicitly apply, and distinguish queued approval from application. | Gren's planned Bark views already exist. Build on a shared Maerg projection where possible rather than building two decision engines or cancelling the pending Bark work by implication. |

This complements [ADR 0015](../decisions/0015-shared-runtime-and-run-inspection.md):
Skott owns presentation, Sav owns shared model/runtime mechanics, Maerg owns
protected workflow authority, and Galla owns enforcement. It does not silently
supersede [ADR 0016](../decisions/0016-markdown-first-tui-and-blad-integration.md)
or the Markdown-first vision. CLI Markdown and existing machine contracts
remain; the new MCP surface returns typed JSON. A later default change would
need explicit approval of the affected project intent and a superseding ADR
where applicable.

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
  Skott starts an explicitly configured, trusted Kvist executable directly,
  without a shell or executable discovery from project files. Use
  [MCP over stdio](https://modelcontextprotocol.io/specification/2025-11-25/basic/transports):
  private subprocess stdin/stdout carry newline-delimited UTF-8 JSON-RPC,
  stderr carries bounded diagnostics, and terminal input is separate. The
  model proposes typed tool calls; it never receives the pipe or raw MCP
  control. No listener or daemon is needed for the pilot.
- **Maerg adapter:** Start as a thin adapter inside Maerg, over the same
  typed operations as the CLI. Extract a shared query where needed; do not
  scrape CLI Markdown, shell out through an agent, or write a second scheduler.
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

Start with read tools for scoped status, a task and its dependencies, the
decision inbox, a single decision, and a recent run or evidence reference.
Later add typed proposal requests for a decision or a new-work plan. Do not
mirror every CLI flag, expose arbitrary file reading or generic command
execution, or put approval or recovery controls on the model tool list.
Third-party MCP clients can start with the same read-only surface; access to
that surface is not an approval credential. Keep grant changes, dependency
acquisition, and recovery on the deterministic path in the pilot. Adding a
conversational entry for any of them later requires a typed preview and its
own authority checks, not an unrestricted tool.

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
a draft cannot accept it, loosen a grant, or change task disposition.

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
   button imitation never counts. Scope the confirmation to that displayed
   preview and selected action, not to the session, a tool name, or a
   category of future actions.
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
and **commit** distinct actions. A confirmed run can cover a disclosed
continuous scheduling policy, including policy-controlled unaccepted
checkpoints; it need not prompt again for every ready task. It cannot confer
acceptance, grant changes, publication, or approval of a newly encountered
decision. Show run scope and checkpoint policy before start. Initially,
if a target is busy, show the conflict and let the operator revisit it.
Later, reuse Maerg's planned queued-approval semantics if useful: "queued"
is not "applied", and stale approval never carries forward.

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

| Operator action | Proposed semantics |
| --- | --- |
| **Switch / detach** | Leave the worker or independent run alone. Preserve the tab's draft and view, and show fresh run state on return. |
| **Park conversation** | In memory first. If requested mid-turn, honor it at the next safe model-turn boundary: finish and record any dispatched tool/result pair, mark remaining proposals explicitly not executed, and stop before the next request. If effects are uncertain, record that fact and reconcile before continuing. Parking does not cancel or checkpoint a task run. |
| **Reopen after exit** | Start a new navigator conversation with a bounded, versioned private bookmark: project/worktree identity, focus, optional redacted recap, and plan/run IDs or event cursor. Re-fetch current state. Do not restore approval tokens, pending calls, unsubmitted confirmations, or inferred authority. A previously dispatched operation is inspected, never replayed. A changed target needs a new exact preview. |
| **Stop / resume a task run** | Separate operator controls. An owned cancellation stops future work and may leave partial or unknown effects; it is not rollback. Resume uses Maerg's [retained state and recovery fences](../../maerg/IMPL.md#retained-checkpoint-recovery), not a language-model snapshot. If safe ownership or recovery is unclear, surface the existing recovery path. |

This preserves practical continuity without promising exact restoration of
a model's hidden state, provider cache, or tool execution. Persisting a
complete, typed conversation checkpoint could be a later convenience; the
bookmark and live re-query should be tried first. Existing transcripts are
private diagnostics and can contain sensitive text. Keep bookmarks and
transcripts bounded and private outside writable task scopes, and keep
canonical intent, results, approvals, and attempt evidence in Maerg's
durable project records.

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
   states match the typed results, not just that the prose reads well.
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
4. **Decide on Bark.** Change the default only if the pilot is useful in daily
   use, has demonstrable confirmation/recovery properties, and preserves
   practical equivalents for offline triage, exact preview and application,
   live progress, history, and terminal fallback. Compare operator steps,
   time to the first actionable answer, provider use, and what still
   requires Bark. Keep Bark as an alternative if the model adds too much
   latency or sacrifices determinism. Keep the CLI either way.

Use deterministic fixtures and a fake model/client before native Linux
isolation and provider qualification. Pin malformed and oversized JSON,
protocol stdout purity, unavailable-provider fallback, and read-only
behavior with byte-for-byte unchanged project artifacts. For accepted
implementation work, update the affected component requirements, contracts,
designs and ordered queues before code; put any native schemas under their
provider's contract and follow the project's advisory-review and independent
evidence workflow. This proposal does not change those artifacts or queues.
