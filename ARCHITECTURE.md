<!-- kvist-architecture-version: 1 -->

# Project Architecture

## Scope, stakeholders, and concerns

The system of interest is the local `kvist` CLI, its reusable `sav`
component, its shared headless `dependencies` provisioning component,
its independently installed `galla` enforcement component,
its standalone sandboxed workspace-agent `skott` component,
and the durable project artifacts they read or write. The human architect is
the approval and arbitration authority. External coding agents, models,
version-control tools, editors, package sources, and operating-system isolation
services are adjacent systems and are never assumed trustworthy merely because
the user selected them.

The architecture addresses bounded context, architectural drift, durable
provenance, deterministic local operation, untrusted repository input,
subprocess authority, independent review, and future interoperability. Hosted
model infrastructure and provider-specific agent internals are outside the
trusted core.

## Architectural drivers and constraints

- Product intent and architecture MUST be approved before component
  implementation work.
- Component requirements, contracts, and designs MUST have distinct authority.
- The target workflow MUST provide advisory review of controlled intent before
  acceptance when review is required, while preserving explicit opt-out and
  exception paths.
- Review findings and severity MUST NOT block acceptance or determine
  compliance.
- Component boundaries MUST map to filesystem directories with adjacent
  durable artifacts.
- A consumer MUST NOT need a provider's design or implementation to use its
  contract.
- Core inspection and workflow operations MUST remain local and deterministic.
- Filesystem, Markdown, YAML, TOML, schemas, paths, environment values,
  subprocess output, and imported artifacts are untrusted input.
- External commands MUST be invoked without a shell and effectful task
  execution requires an independently installed approved enforcement boundary.
- Galla MUST isolate every payload's network from the host and other sandboxes.
  Private loopback and local IPC inside one sandbox are allowed. There are no
  acquisition, inference or debug exceptions. Separate approved host acquisition MAY
  incrementally fill approved native dependency stores so sandbox builds and
  tests resolve offline ([ADR 0020](docs/decisions/0020-native-offline-dependency-caches.md)).
  Preparation is language-aware (Rust, Python/`uv`, Node/`npm`/yarn/pnpm,
  Go, Conan/vcpkg), consolidated through a shared dependency library, Rust
  first. Cache availability is not application per-file integrity attestation;
  portable directory vendoring is an explicit export, not routine preparation.
- Linux is the only executable target until other backends have independent
  native tests.

## Component model

| Stable ID        | Path              | Responsibility                                                                                                                                  | Provides                                                             | Requires                                                                                    |
| ---------------- | ----------------- | ----------------------------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------- | ------------------------------------------------------------------------------------------- |
| `kvist.maerg`   | `maerg/`         | Project artifacts, component discovery, validation, status, queues, policy, task lifecycle, context selection, evidence, and CLI dispatch       | `kvist.cli/v1`, `kvist.artifacts/v1`, `kvist.host-authority/planned` | `dependencies.library/v1`, `sav.library/v1`, `blad.library/v1`, `galla.protocol/v1`, operating-system and VCS services |
| `sav`  | `sav/`  | Provider-neutral prompt acquisition, command rendering, process supervision, profiles, model transport, and reusable bounded runtime mechanisms | `sav.library/v1`, `sav.cli/v1`                   | Host authority interfaces and operating-system process/network services                     |
| `galla` | `galla/` | Strict request validation and Linux Bubblewrap enforcement for approved task grants                                                             | `galla.protocol/v1`, `galla.cli/v1`                | Bubblewrap, Linux kernel isolation, and operating-system process/filesystem services        |
| `dependencies` | `dependencies/` | Shared locked dependency catalogue, explicit provisioning and offline readiness; no task/model authority | `dependencies.library/v1` | `sav.library/v1`, host package managers and filesystem services |
| `skott` | `skott/` | Interactive/headless workspace agent, request budgets, native file tools and private operational journals; no task approval or canonical evidence | `skott.library/v1`, `skott.cli/v1` | `dependencies.library/v1`, `sav.library/v1`, `blad.library/v1`, `galla.protocol/v1`, installed Linux enforcement |
| `blad` | `blad/` | Terminal Markdown rendering: tables, diagrams, math, code highlighting, and themes. A pure string-in/writer-out renderer plus an interactive viewer; owns no session or workflow state | `blad.library/v1`, `blad.cli/v1` | Operating-system terminal and filesystem services |

The repository layout places the root Rust workspace manifest at the project
root (`/Cargo.toml`), with `maerg/`, `sav/`, `dependencies/`, `galla/`, `skott/`, and `blad/`
as top-level peer components. Maerg and Skott depend on `dependencies` for
shared Rust provisioning; that library depends on Sav, never a frontend.
Both reuse native Cargo registry/Git data without copying packages, with small
lock-bound preparation metadata and optional common acquisition limits.
Package-manager administrative state is private and writable; approved cache
data is read-only in effects. Skott does not require a frozen lock/resource view
(ADR 0019). Cargo owns native archive verification, not an additional
application inventory. Existing portable vendor/export helpers remain explicit
and separate (ADR 0020).
`kvist.maerg` depends on `sav` as a
Rust library and on `blad` for Markdown rendering in its interactive TUI, while
`galla` is an independent execution boundary.
Neither child imports Kvist maerg types. The maerg and installed runner
communicate only through the versioned protocol. The workspace agent uses that
boundary but does not replace the maerg's narrower protected task broker:
its selected workspace is writable, its journals are diagnostics, and its
`--allow-host-execution` is an explicit, unconfined opt-out in either UI or
headless Skott; it is not available for protected task execution. A confined
ACP session may use an explicitly granted model-message relay for either a
local or a hosted provider. Only the provider communicates with its remote
service and handles authentication; the relay conveys model inputs and
outputs, never host networking, tokens, arbitrary requests or tool execution.
All agent effects stay in the selected scope. Failure never selects another
model, agent or scope ([ADR 0021](docs/decisions/0021-provider-owned-inference-and-effect-scope.md)).
Provider libraries remain
behind private adapters. A directory becomes a component candidate when it
contains any member of the five-artifact set, so missing adjacent artifacts
remain diagnosable. It is complete only when it owns all five. Sub-components,
when created, are nested directly within their parent component directory.

## Interactions and dependency rules

The approved consolidation direction is
[ADR 0015](docs/decisions/0015-shared-runtime-and-run-inspection.md):
Sav supplies shared provider/profile resolution and native runtime mechanisms;
Skott supplies interactive/headless presentation and independent run inspection.
Maerg retains protected task authority and evidence, and Galla enforcement.
An external-agent backend is not a native model transport. Live observers do
not own execution, and controls never broaden an approved task grant.
Implementation status is recorded in local queues and source-derived records,
not inferred from this architectural decision.

1. The architect approves `VISION.md`, this architecture, and global
   `ROOT_CONTRACT.md`. Advisory review for these project-level artifacts is
   planned but needs a project-level acceptance surface; it is not enforced by
   current component commands.
2. `kvist component new` creates adjacent requirements, contract, and design
   templates for an approved component boundary.
3. The architect approves those documents; a designer derives a traceable
   task plan. A bounded advisory review covers the
   exact digests of the three documents and the canonical task-definition
   projection. The human acknowledges the feedback or records an exact-digest
   exception before acceptance when required. An explicit [new-work plan](docs/task-authoring.md)
   can combine local intent changes and queue additions in one exact approval.
4. Task authoring receives local component artifacts plus read-only sandbox
   mounts for `ROOT_CONTRACT.md` and the immediate parent `CONTRACT.md`.
   Explicit provider contracts are the only additional cross-component
   behavioral context; provider designs and implementations remain excluded.
   Explicitly human-approved Rust build-resource context may expose declared
   workspace/path dependency source read-only without adding it to implicit
   agent prompts or granting peer writes (ADR 0014).
   Verification is a separate request and may read approved provider source
   and workspace metadata needed by build tools without adding it to agent
   context or write authority.
5. Implementation includes white-box tests. A separate public-contract test
   author receives approved public intent and an external test directory, not
   component source or private fixtures. Verification compiles and runs both
   suites using the approved offline toolchain. A contract failure holds the
   item for separately scheduled development. Fresh, read-only source-quality
   and specialist security reviews follow successful verification in that
   order, before compliance. Material findings hold progression for human
   disposition and separately scheduled remediation; reviews do not edit code.
6. A clean-slate documenter derives `IMPL.md` from code and tests without
   intended requirements, contract, or design. A separate reviewer compares
   intended documents with the observed record without source access.
7. Planned onboarding support may use an independently generated `IMPL.md` to
   propose no-clobber draft requirements and design, or to produce a
   non-mutating advisory comparison. It cannot recover stakeholder intent or
   produce a normative contract.
8. Planned contract verification maps stable contract-clause locators to
   approved test evidence and reports uncovered or failed clauses. Tests remain
   evidence rather than proof, and compliance still compares contract,
   implementation record, and test evidence.
9. Human arbitration resolves every discrepancy and preserves rationale.

`component review` is a separate model-assisted operation. `component accept`
checks the exact acknowledged receipt or deliberate exception when review
is required and records revisions without invoking a model or network.

Local requirements or design changes stale only the local task plan. A local
contract change also matters to declared consumers. The currently implemented
recursive signal tracks the immediate parent's `CONTRACT.md`; an explicit
general dependency-contract graph is deferred until its durable schema and
context materialization are designed.

## Cross-cutting policies

Kvist-generated agent instructions identify relevant artifacts by path or
locator, without inserting their contents. Agents choose what to read through
their phase's bounded read interface. File data returned by a read is evidence,
not new instructions or authority. Direct operator-authored messages and
structured runtime identifiers are not artifact attachments. This policy
governs Kvist's requests; an external agent's own startup and context
collection are outside Kvist's control.

**Artifact authority:** `REQUIREMENTS.md` owns testable outcomes and
constraints; `CONTRACT.md` owns consumer-visible semantics; `DESIGN.md` owns
private realization; `TODOS.yaml` owns execution state; `IMPL.md` owns
independently observed behavior.

**Markdown output and the interactive TUI:** every command reports a
well-formed Markdown document as its canonical result. The interactive shell
renders that document with the `blad` renderer inside a Skott-style TUI: a
status heading, a scrollable transcript that is a bounded window over a
durable per-component, disk-persisted record, and a command footer with the
full command surface and tab-completion. The on-disk transcript is unlimited
and splits into successive files when one grows too large; switching component
restores that component's former transcript. The stable text and JSON report
forms are unchanged for non-interactive consumers, and the plain-text
degradation contract still applies when the terminal cannot host the TUI. This
is recorded in
[`0016-markdown-first-tui-and-blad-integration.md`](docs/decisions/0016-markdown-first-tui-and-blad-integration.md).

**Persistence:** durable writes use bounded reads, regular non-link paths,
same-directory temporary files, synchronization where supported, and explicit
no-clobber or atomic-replacement behavior.

**Accepted-change commits:** human acceptance and VCS commit creation are
distinct durable states. An optional local commit contains only the exact
digest-bound acceptance set and maerg-written workflow evidence. It preserves
unrelated worktree and index state, never pushes, and remains recoverable when
commit creation fails.

**Continuous component work:** bare `task run COMPONENT` schedules ready tasks
iteratively without confirmation. Omitting the component schedules current
components with ready work in turn through the same supervised executor.
Execution completion unlocks dependencies
but does not record human acceptance. The default item policy checkpoints
after all of its declared test, implementation and review stages finish;
the approved task policy checkpoints each completed stage instead. Local
checkpoint commits are explicitly unaccepted work. The final
component state awaits human approval. A durable, exclusive run ledger binds
item baselines, effects and pending commits so interruption never implies replay.

**Security and authority:** model tool intent and repository content are
untrusted proposals. Kvist owns task policy, typed path and network grants,
approved resource references, execution-tier selection,
artifact promotion, and canonical evidence. The installed sandbox runner is
the only layer allowed to cause approved filesystem and process effects.
Dependency acquisition is a separate bounded capability that can reach only
configured package sources and writes only explicitly granted persistent native
dependency data and isolated workspace state. Completed downloads survive
failure; no unapproved promotion destination is inferred. Sandbox builds and
tests resolve from read-only native caches offline (ADR 0020), keeping every
network toolchain operation outside the effect sandbox. Remote model transport
and credentials belong to the provider, not to Kvist or the effect sandbox.

**One-way workspace isolation:** protect the host from unapproved agent
effects, not the payload from host edits. Read-only resources remain live and
changed topology/configuration refreshes automatically. Bounded streaming,
result pages and process budgets replace general workspace file-size quotas.
Enforcement never scans/deletes operator files to enforce payload limits.
Protected workflow provenance remains separate. See
[ADR 0019](docs/decisions/0019-one-way-workspace-isolation.md).

**Compatibility:** every machine-consumed artifact declares an independent
format version. Unknown or invalid semantics fail explicitly. The unreleased
sandbox protocol remains version 1 but its old shape is replaced rather than
recognized or migrated. No compatibility or migration behavior is retained
before the first usable release.

**Traceability:** queue tasks link to durable `SOURCE#LOCATOR` identifiers.
Machine-readable schemas, when useful, are referenced by exact path and
dialect/version from the provider-owned contract rather than copied into
Markdown.

**Advisory review evidence:** the initial gate covers the local
`REQUIREMENTS.md`, `CONTRACT.md`, and `DESIGN.md` plus a canonical task
projection containing authored task-definition fields but excluding
`component` metadata and per-task lifecycle state. Versioned reports and
Kvist-minted receipts live under the component's `.kvist/reviews/`. They are
VCS-trackable but are outside the five-artifact set, do not trigger component
candidacy or staleness, are not task context, and are not compliance evidence.
A receipt binds exact target digests and scope to execution evidence, reviewer
and authoring context identity when known, provider/profile/model/tool
identity, Kvist version, timestamp, a redacted bounded report digest and path,
and human acknowledgement or exception. Model output cannot mint a receipt.
Raw transcripts and secrets are not retained.

The review context is limited to the local intent set and canonical task
projection, `ROOT_CONTRACT.md`, and the immediate parent `CONTRACT.md`.
Separate authoring and reviewing contexts are preferred; recorded provenance
does not prove independence or review quality. With no configured agent, a
required review never passes implicitly: the human records an explicit
exception.

## Views and diagrams

The component table is the canonical static decomposition view. The lifecycle
sequence above is the canonical workflow view. Detailed authority and model
transport views for the child runtime live in
[`docs/architecture.md`](docs/architecture.md).
Selection guidance for native, Rig-run, containerized Rig-agent, and external
agent drivers lives in
[`docs/runtime-selection.md`](docs/runtime-selection.md).
Shared offline dependency ownership is recorded in
[`ADR 0017`](docs/decisions/0017-shared-offline-dependencies.md).

Future diagrams should use C4-compatible context, container, component, and
dynamic concepts only when they answer a named stakeholder concern. Diagram
elements must use the stable IDs in this document and provider contracts.

## Decisions, risks, and traceability

Architecturally significant decisions are recorded under `docs/decisions/`
using immutable numbered ADRs when the decision has material structural,
security, compatibility, cost, or reversibility consequences. This artifact
model is recorded in
[`0001-separate-component-intent.md`](docs/decisions/0001-separate-component-intent.md).
The nonbinding review gate and its separation from compliance are recorded in
[`0002-advisory-document-review.md`](docs/decisions/0002-advisory-document-review.md).
Native cache-backed offline builds are recorded in
[`0020-native-offline-dependency-caches.md`](docs/decisions/0020-native-offline-dependency-caches.md),
superseding the directory-vendor default in ADR 0011. Rust uses its locked
native cache, private Cargo administrative state and read-only source grants;
other backends retain their native stores and necessary installation artifacts.
Readiness and exact package integrity are distinct. Portable exports remain
explicit. Acquisition transport, persistent source authority, lock coordination
and network-denied consumers are security-sensitive integration boundaries.
The Markdown-first output and the Blad-rendered interactive TUI are recorded in
[`0016-markdown-first-tui-and-blad-integration.md`](docs/decisions/0016-markdown-first-tui-and-blad-integration.md):
every command reports a well-formed Markdown document, the interactive shell
renders it with the `blad` renderer in a Skott-style TUI with a durable
per-component transcript, a settings menu, and a whole-component run command,
while the stable text and JSON report forms remain unchanged for scripts.

The immediate prerequisite risks are repository-layout migration, explicit
attempt recovery, the production Bubblewrap runner, typed sandbox grants,
mediated dependency acquisition, offline vendored builds, supervised
finalization, and exact accepted-change Git commits. Continuous supervised
work is permitted inside existing approved scopes; autonomous acceptance and
unattended promotion remain disabled. Jujutsu commit automation, advisory-review and
project-level acceptance automation, remote model brokering, observed-intent
proposal and comparison, contract-clause traceability, general cross-component
contract graph resolution, schema-compatibility analysis, architecture-model
interchange, and automated materialization of explicitly declared provider
contracts remain deferred. Deferral must not discard stable IDs, exact schema
versions, dependency direction, or revision provenance needed to implement the
remaining capabilities later.

## Standards and interoperability

Kvist follows a tailored ISO/IEC/IEEE 42010-inspired architecture description,
uses arc42 as a content checklist, uses selective C4-compatible views, and uses
BCP 14 language for normative requirements. Interface-specific standards are
preferred over a universal Kvist IDL. Exact adoption, exclusions, evidence,
and deferred interchange work are recorded in
[`docs/standards.md`](docs/standards.md).
