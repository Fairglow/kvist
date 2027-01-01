# Proposal: Operator-approved public web reference imports

**Status:** Draft, deferred for future operator review. This is a repository
design note, not an accepted Forma decision, a network grant, or a delivery
plan. It changes no product intent, component contract, or task queue.

## Problem and recommendation

An offline Kvist agent sometimes needs information that is not in its approved
context: a versioned API reference, an upstream release note, a specification,
or an explanation of a build diagnostic. Fetching a public page and extracting
the useful text can save the operator from collecting those references by hand.
It is not worth giving an agent a browser, a network proxy, or the ability to
contact a destination on its own.

Start with a **local reference import**: the operator supplies an excerpt or a
local snapshot, previews the normalized text, and explicitly selects what to
retain or share. If this proves useful and manual retrieval is the bottleneck,
consider adding a **separate host-side HTTPS importer**. An agent may suggest a
URL and explain what it hopes to learn, but only the operator can authorize the
exact retrieval. The result is inert, bounded text for human inspection, not a
page to render or instructions to execute. Do not add a model-callable fetch
tool in either slice.

**Galla stays completely offline.** No launch, profile, flag, socket, relay, or
host helper would give a Galla payload a way to send an Internet request.
Fetching, if delivered, is a separate operator action outside task execution;
reading a deliberately supplied local snapshot never initiates networking.
An installation that must stay fully offline can use local import or supply
references manually, without enabling or provisioning the network worker.

## Findings and current boundaries

- HTML sanitization and prompt injection are different problems. Removing
  scripts, forms, hidden elements, and embedded resources makes content safer
  to display. It does not distinguish legitimate instructions in documentation
  from instructions trying to steer the agent. Even plain text and reviewed
  excerpts can be misleading. Design for the case where the model obeys the
  page: enforce permissions outside the model rather than relying on the
  sanitizer, the prompt, or the model to recognize an attack.
- An unauthenticated `GET` with no query or body is still outbound
  communication. The domain and path can encode data, the site sees the
  request and the caller's network address, and the server controls its own
  effects. [HTTP's safe-method semantics](https://www.rfc-editor.org/rfc/rfc9110.html#name-safe-methods)
  are not a promise that a particular server performs no writes. Removing a
  query closes one channel; it does not make arbitrary URLs safe or read-only.
- Galla limits host effects, not what an agent can do with data and permissions
  it already has. An injected instruction can still lead to harmful edits in
  the writable component, bad commands within the grant, disclosure through an
  already authorized hosted model, or misleading recommendations to the
  operator. Blocking host reads alone does not make fetched content safe.
- The [agent toolkit](../agent-toolkit.md#what-to-add-next-only-with-demonstrated-need)
  already defers network fetch pending its own authority and failure contract.
  The [Galla contract](../../galla/CONTRACT.md) admits only deny-network
  launches, with private loopback and an optional inference-only IPC grant.
  [Provider-owned inference](../decisions/0021-provider-owned-inference-and-effect-scope.md)
  and [dependency acquisition](../decisions/0020-native-offline-dependency-caches.md)
  are different authorities; neither is a route for reference fetches. Skott's
  [external host prompt mode](../../skott/CONTRACT.md#external-host-prompt-sessions)
  is also not a grant to use this feature or a fallback when retrieval fails.

These are design findings, not evidence of a tested importer. The proposed
controls bound risk; they cannot certify a page as safe, truthful, or current.

## Scope and alternatives

| Option | Recommendation and trade-off |
| --- | --- |
| Manual research and local import | Start here. Supports offline use, minimizes new authority, and provides a baseline for measuring whether retrieval automation is worthwhile. Manual copying still imports untrusted text. |
| Operator-approved exact HTTPS retrieval | Consider only after the local slice. Useful for static public documentation when the acquisition and import steps are distinct and the worker can be independently confined. |
| Domain allowlist with model-selected paths, or query stripping | Reject. A trusted domain can serve hostile or user-generated pages, and paths can carry workspace data or invoke remote effects. A publisher allowlist may tighten policy but never replaces exact approval. |
| Agent browser, proxy, or reuse of inference or dependency transport | Reject. This adds a general egress or execution path and makes effects depend on untrusted content. Do not weaken Galla or run a task on the host to make a fetch work. |
| Separate research agent | Defer. If later justified, consider a local, read-only role consuming only explicitly selected snapshots, with no shell, writes, additional retrieval, publishing, or approval capability. Its output is still untrusted and does not expand implementation-agent permissions. |

The proposed importer is for a single public static document at a time. It is
not a search engine, crawler, package installer, downloader for arbitrary files,
or authenticated client. No login, cookies, paywall bypass, private APIs or
intranet hosts, form submission, redirect following, subresource loading,
browser scripting, bulk collection, background refresh, or auto-execution of
examples. If a relevant site requires unsupported behavior, use a manually
obtained excerpt rather than relaxing policy for a run.

## Workflow and authority

1. **Prepare locally, with no network effects.** The operator enters a URL
   or reviews a candidate and rationale suggested in conversation. Display
   the exact canonical hostname and path, input limits, and where the result
   will be shown. A suggestion, project file, discovered link, tool output,
   or hosted model response is not approval. Do not derive destinations from
   task files or model output and fetch them automatically. The operator must
   check that the proposed URL does not contain private data, even in its path.
2. **Authorize one retrieval.** A trusted host action, separate from the
   agent loop, confirms the exact URL, policy revision, limits, and
   originating user and project/session scope. The approval is single-use,
   short-lived, inaccessible to the model, and checked before DNS or
   connection. Policy, scope, or URL changes require a fresh confirmation.
   A legitimate headless task cannot depend on this approval: it consumes an
   already supplied reference or reports the missing reference and continues
   or pauses through its usual workflow. No blanket approval, queued callback,
   or agent-mediated prompt will perform the fetch.
3. **Inspect without releasing.** Show a local preview in Blad using a literal
   text view with no live links or remote assets. Keep trusted operation
   metadata and preview text separate in both the display and the data model.
   Acquiring a page does not add it to a conversation, active task, knowledge
   base, or tracked artifact.
4. **Release deliberately.** The operator selects the minimum useful excerpt
   and its recipient or retention scope, bound to the exact snapshot digest
   and selection. Supply it as read-only, untrusted reference data via an
   explicit input, not via automatic propagation from parent or peer
   components. Do not forward it to hosted inference in the initial slices;
   a later design would need separate authorization for the destination and
   exact material to be disclosed. Review before quoting or committing
   material; retain its source and respect applicable licensing and privacy.

The importer does not update requirements, contracts, designs, task queues,
approval state, or canonical evidence. A page may inform an operator decision
or suggest a test; it does not establish that Kvist satisfies a contract or
authorize an edit, command, tool call, or further request.

## Proposed structure

| Responsibility | Proposed boundary |
| --- | --- |
| Operator confirmation and inspection | Krona offers a trusted host confirmation and Blad preview. Local import should also work through `:bark` and direct CLI; network retrieval in either surface requires the same independently qualified exact operator boundary. If that boundary is unavailable, keep retrieval disabled there and accept a manually supplied excerpt. No approval or dispatch endpoint exposed to the model, task broker, inference adapter, or external harness. |
| Policy, supervision, and local state | A narrowly scoped host operation with a typed request and result. It verifies the approval, starts one supervised worker with an empty environment except for declared runtime inputs, checks the bounded result, and owns retention and release. Keep this separate from task dispatch. It never hands the worker a workspace path, output path, credential, or prompt. |
| HTTPS transport, later slice | A short-lived, independently confined process outside Galla, with no project files, user home, credentials, agent sockets, or inherited descriptors other than the required private IPC. Give it only the exact target, budgets, approved resolver, read-only runtime/trust roots, and restricted egress. No listener, general proxy, shell, or host command fallback. |
| Content extraction | One bounded parser for both local and web sources, in a separate no-egress process with no workspace or user-home access. Feed it bytes, not a path or a URL to open. Use a maintained HTML parser and explicit text extraction; never use a browser engine or raw HTML rendering. Return a typed text result, never tool calls or executable markup. |

For a small pilot, prefer an on-demand Rust worker and a single typed private
handoff over a daemon, plugin system, or new public protocol. Resolve ownership
in delivery planning: Maerg is a candidate for scoped host records and policy;
Skott owns Krona presentation and operator interaction. Do not mix transport
into Maerg's protected task broker or Sav's inference adapter. Galla,
Dependencies, and existing task and provider contracts need no new
capability. A host action is not an operator boundary if an unconfined agent
running as the same user can invoke it. Do not expose automatic CLI
confirmation, or claim protection from a compromised or same-privilege host
process. Require an enforceable operator path for the supported deployment or
leave network retrieval disabled.

### Outbound request policy

- Use a real URL parser and accept a conservative, bounded canonical HTTPS
  form: public DNS name, implicit port 443, and exact path as displayed. Reject
  credentials, queries (including empty ones), fragments, explicit ports, IP
  literals, internationalized names in the pilot, control characters, and
  ambiguous path encodings or normalization. Reject rather than silently
  stripping fields to fetch a different resource. The HTTP client must send
  exactly the approved authority and request target, with no interpolation.
- Resolve only via an explicitly trusted resolver. Reject answers containing
  private, loopback, link-local, reserved or other special-use addresses, and
  destinations routing to local infrastructure or cloud metadata. Include IPv6
  and equivalent forms of IPv4 in those checks. Enforce destination policy on
  the actual connection, not just on the hostname or an earlier DNS lookup:
  connect only to a vetted address, without a second independent resolution,
  while verifying TLS and hostname against the approved DNS name. Do not
  follow redirects, alternate services, or alternate routes.
- Enforce network restrictions outside the HTTP client too. The worker's
  effective network policy must restrict DNS to its resolver and HTTPS to the
  vetted destination, with no access to host services or arbitrary public
  hosts. A proxy variable, a hostname string check, or a `curl` wrapper is not
  confinement. If independent egress enforcement or required TLS validation
  is unavailable, fail closed rather than running an unconfined fetch.
- Send one `GET`, no body, with fixed minimal headers. Do not send cookies,
  authorization, referrers, provider or project identifiers, or caller-supplied
  headers. Disable ambient proxies, credential lookup, and client-side retries.
  No cache revalidation, redirect, or link traversal follows a request. Even a
  failed or cancelled operation may have contacted the remote service.

### Extraction, limits, and records

- For a local import, accept pasted text or one explicitly selected regular
  file under the operator's authority. The host reads it under the same
  byte limits as a response; it does not follow links, open special files,
  recursively import directories, or resolve a supplied source URL.
- Accept successful full-document `text/html` or `text/plain` responses in
  UTF-8 initially. Check status, media type, encoding and actual bytes without
  sniffing for alternate formats. Reject compressed HTTP bodies in the pilot
  and disable implicit decompression; any later compression support needs
  independent wire and decoded bounds. Do not open PDFs, archives, images,
  downloads, or embedded documents.
- Extract useful headings, paragraphs, lists, table cells and code blocks,
  preserving meaningful indentation. Discard script/style, comments, hidden
  elements recognizable from markup, forms, embeds and link targets. Do not
  evaluate CSS or claim browser-visible fidelity. Escape terminal escapes,
  unsafe controls and misleading bidirectional overrides, including in
  metadata and plain text. Do not reinterpret text as Markdown, role markers,
  commands, or tool messages. Display transformations and omissions honestly.
- Bound headers, received and decoded bytes, parser depth/work/memory, output,
  concurrency, and the full DNS-to-extraction deadline. Starting limits for
  evaluation, not measured defaults: one in-flight request per operator
  scope, 16 KiB of headers, 2 MiB of body, 64 KiB of extracted text, and a
  15-second total deadline. Count streamed bytes even without a declared length.
  Abort hard-limit failures, close the connection and reap workers on
  cancellation, and publish no partial artifact on failure. If complete
  extraction exceeds the display bound, return an explicitly truncated,
  UTF-8-safe preview; omitted text cannot establish absence. Refreshing is
  a new retrieval and approval, not a pagination mechanism.
- Record the operation ID and scope, outcome, whether network activity began,
  approved URL for a retained web snapshot (or operator-supplied source for a
  local one), retrieval or import time, extractor version, output size,
  truncation/warnings, and digest of the normalized preview. Identify a
  retained excerpt by its own digest and its source preview's digest.
  Neither authenticates the author, factual accuracy, or page completeness.
  An import timestamp is not a claim of when a local source was retrieved.
- Keep previews ephemeral by default. If the operator retains one, write
  only the selected data and provenance atomically to approved scope-aware
  storage, with private permissions and no link following or caller-chosen
  worker path. Honor project/XDG routing rather than adding an implicit
  global cache. Define expiration, deletion and access rules before adding
  persistence. Keep raw bodies, paths from proposed URLs, response text,
  identifiers from remote headers, and approval material out of normal logs
  and transcripts. Report bounded, actionable policy, transport, format,
  parser, timeout, cancellation and retention errors. Distinguish a blocked
  attempt from one that may have reached the site, and do not silently retry
  either.

## Residual risk and decision criteria

An operator can approve a bad URL, a trusted publisher can be compromised, and
an accepted public endpoint can track, deceive, or act on the request. TLS
authenticates the connection's hostname, not the advice or the page's author.
Extraction can omit caveats, damage formatting, or retain deceptive
instructions. No label or excerpt review removes these risks. Keep the fetch
worker isolated, keep action authority independent of reference text, and
verify consequential claims against the intended upstream version and local
evidence. Where even disclosure of a hostname or path is unacceptable, do not
fetch. Sites requiring JavaScript, redirects, sign-in, unusual formats or
oversized responses will be less useful; that is an intentional trade-off.

The target is **bounded public-reference lookup with explicit human consent**,
not safe arbitrary browsing. Prefer the local-only workflow if the online
slice's benefit is marginal or its confinement cannot be independently
demonstrated.

## Deferred delivery and verification

1. **Local-only slice.** Define the typed result, preview and retention/release
   contract before implementation. Qualify extraction on representative
   static documentation fixtures and hostile or malformed inputs, including
   fake tool instructions, terminal controls, misleading links, and size and
   nesting limits. Verify plain-text display, no networking or hidden provider
   sends, isolation from task and approval state, and reproducible reviewed
   snapshots. Compare usefulness and operator effort with manual excerpts.
2. **Optional HTTPS slice.** Before adding online retrieval, qualify exact
   scope and stale/replayed approval refusal; no DNS before approval; address
   classification and connection binding; TLS failures; redirects, credentials
   and ambient proxy refusal; and bounded timeout, cancellation and recovery.
   Use deterministic transport fixtures for normal checks and separately
   authorized, controlled outer-Linux fixtures for actual worker confinement
   and egress. Demonstrate that a Galla run cannot use the importer or reach
   external or host endpoints and that no worker can read workspace or user
   files. A mock pass is not native containment evidence. Do not require live
   Internet, a hosted model, or an account in ordinary tests.
3. **Pilot and rollout decision.** If independently qualified, run a small
   explicitly authorized pilot using only public documentation and no project
   data in requests. Compare useful excerpts, extraction failures, time and
   operator effort against local import. If confinement or authority checks
   fail, keep the network slice disabled; retain local-only use. No subsequent
   agent-facing network capability follows from success.

Before approving delivery, settle supported deployments and the enforceable
operator-confirmation mechanism, the worker's independent egress backend and
maintenance cost, the precise byte/time budgets and format coverage, and
retention scope and ownership. These are delivery choices, not permission to
relax the offline requirement.

If the operator later chooses to pursue this through
[Forma](forma.md), review and accept the exact proposal revision
before preparing separate delivery approvals. Record an ADR before introducing
the new host egress boundary, then preview the affected architecture and
component intent, interface definitions, and ordered tasks. Use the
[root contract](../../ROOT_CONTRACT.md#change-and-compliance-rules) for advisory
intent review, implementation with white-box tests, independent public
contract tests, source review, security audit, and source-blind compliance
comparison against a separately derived `IMPL.md`. This draft does not record
acceptance, schedule work, retire an existing queue item, or approve any fetch.
