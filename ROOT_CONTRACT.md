<!-- kvist-root-contract-version: 1 -->

# Kvist Root Contract

This contract applies to every component in this project. It is the global
constraint set injected into component work.

## Non-negotiable architecture

- Approve `VISION.md` and `ARCHITECTURE.md` before detailed component work.
- Define and validate a component's requirements, consumer contract, design,
  constraints, acceptance criteria, and verification strategy before
  implementation.
- Keep each component's `REQUIREMENTS.md`, `CONTRACT.md`, `DESIGN.md`,
  `TODOS.yaml`, `IMPL.md`, and implementation adjacent in its directory.
- Persist architecture and workflow state in version-controlled project files.
- Keep component context limited to local artifacts, explicitly required
  provider contracts, the immediate parent `CONTRACT.md`, and this root
  contract. Exclude peer and parent designs and implementations by default.
  Declared local build dependencies are readable to implementation and
  white-box test authors, without adding peer intent to prompts or giving
  authors peer write authority (ADR 0014).
- The user interface architecture consists of Krona (`kvist`), the primary
  multi-tab conversational workspace TUI, and Bark (`kvist bark`), the
  deterministic CLI shell. Krona coordinates conversational navigation,
  multi-tab task supervision, Blad artifact viewing, and operator approvals.
  Bark owns non-conversational command execution, completion, and task
  progress. Skott alone presents agent details. A common workspace frame
  preserves each view's state across focus changes. After a navigator
  invocation ends, Maerg may dispatch a durably admitted handoff through
  Bark; only a correlated result boundary may start a fresh invocation.
  Reopening scoped history never restores authority or starts inference.
  Make public commands reachable
  through Krona. A current explicit user request authorizes the public Kvist
  actions necessary to fulfill it, not just their invocation. Ask only if
  scope or intended effects are unclear; never require a second approval or
  re-entry of Kvist-generated hashes for the same requested effect. Only
  Kvist may perform the requested project effects;
  Krona may inspect project files but has no direct project write or
  arbitrary executable tool. Preserve native approval evidence, execution
  policy, sandboxing, and standalone, headless, and direct interfaces.
- Use Blad wherever a component or its host presents output to an operator.
  Krona interprets JSON command results without displaying their payloads.
  Bark owns command-output inspection and defaults to YAML.
  Use Markdown for otherwise untyped text and designated
  prose fields, preserve known syntax, and render stderr as logs. Prefer
  supported Mermaid diagrams when they clarify a result or design. This is a
  projection: preserve native machine formats, evidence and opaque process
  streams. Blad viewports omit vertical scrollbars.
- Configuration follows an XDG-compliant 5-file hierarchy:
  1. `providers.toml`: Provider endpoints, credential references, and model profiles
     (system `/etc/kvist/providers.toml` or user `$XDG_CONFIG_HOME/kvist/providers.toml`).
     Providers are completely decoupled from projects and can be shared
     system-wide. Never committed to version control.
  2. `config.toml`: User-level preferences, UI bindings, and fallback roles
     (system `/etc/kvist/config.toml` or user `$XDG_CONFIG_HOME/kvist/config.toml`).
  3. `kvist.toml`: Project-root repository configuration binding abstract roles
     to provider profiles, test policies, and sandbox mounts. Committed to Git.
  4. `.kvist/config.toml`: Project-private developer overrides for profiles or
     roles. Local only, gitignored.
  5. `themes/<name>.toml`: Theme definitions shared across Krona, Blad, and
     Bark (system `/etc/kvist/themes/` or user `$XDG_CONFIG_HOME/kvist/themes/`).
- Runtime state uses scope-aware storage routing:
  - Within project bounds: runtime artifacts are routed strictly to
    `<project>/.kvist/logs/`, `<project>/.kvist/sessions/`, and
    `<project>/.kvist/transcripts/`.
  - In standalone runs outside a project root: state routes strictly to XDG
    base directories (`$XDG_STATE_HOME/kvist/` for logs and runtime locks,
    `$XDG_DATA_HOME/kvist/` for session metadata and command history, and
    `$XDG_CACHE_HOME/kvist/` for toolchains and syntax caches). Standalone runs
    must never create `.kvist/` directories in arbitrary working directories.
  - Private UI bookmarks are user state, not project execution state. They
    may live outside a managed checkout in XDG state and must never restore
    approval, execution, or inference authority.
- Model interactions are organized around four explicit, bounded roles:
  - `navigator`: Front-end guide assisting the operator in Krona, driving
    project-level discovery, decision exploration, and proposal formulation.
  - `developer`: Scoped implementation, white-box test generation, and defect
    repair within bounded component sandboxes.
  - `architect`: System-wide design analysis, proposal drafting, contract
    decomposition, and interface validation.
  - `security-reviewer`: Specialist security auditing, boundary qualification,
    and credential/isolation verification.
- Decision management is governed by Sovra, the decision engine subsystem.
  Sovra discovers paused tasks (`awaiting-decision`), analyzes comparative
  choices, presents revision-locked action descriptors to Krona and Bark, and
  enforces deterministic scheduling. Only the human operator can approve a
  decision choice.
- Architectural and public-contract changes are governed by Forma, the proposal
  lifecycle subsystem. Any material change to public interfaces, system
  topology, architectural direction, or component boundaries must be drafted,
  reviewed, and accepted via `.kvist/proposals/` before changes to component
  intent or TODO queues are permitted.
- Treat agent configuration, prompts, and output as untrusted input. External
  commands must be resolved without a shell and covered by an explicit,
  human-approved execution policy before they run. A one-off host command may
  use an explicit invocation acknowledgement that states its authority and
  scope; sandboxed task execution requires separately persisted policy
  approval.
- Keep authoring, dependency acquisition, verification, and promotion as
  distinct authority phases. Authoring receives only approved writable paths.
  Galla never permits cross-sandbox networking, including during acquisition.
  An explicitly declared inference-only IPC capability can carry structured
  model messages through a fixed host broker. This is data IPC, never a
  network exception. Local and hosted providers are independent of effect
  scope: provider communication is outside Galla; only agent input and output
  cross the relay. The selected provider alone owns authentication. Kvist
  neither acquires, reads, stores, nor forwards model credentials. Never
  substitute the selected agent, model, or execution scope on failure.
  Networked dependency acquisition must be an explicitly authorized host
  operation, separate from Galla, limited to approved dependency sources and data.
  Shared dependency mechanics reuse native caches and acquire missing locked
  material incrementally (ADR 0020, Rust first; application authority remains
  separate). Rust uses Cargo.lock; Python/uv, Node/npm/yarn/pnpm, Go and
  Conan/vcpkg retain their native locked artifact/environment semantics.
  Protected implementation and white-box test agents must be able to inspect
  the locally provisioned sources of their locked dependencies read-only for
  every supported language. Give them the locations in their initial
  instructions, not in task briefs. Keep source-blind phases isolated and
  verify this boundary under
  [REQ-OFFLINE-LANGUAGE-SUPPORT](maerg/REQUIREMENTS.md#req-offline-language-support).
  Verification denies networking and uses read-only approved dependency data
  with private writable package-manager administrative/build state, never a
  mounted user home or credentials. No routine source copy or application
  per-file checksum inventory is required. Agents must not write queues, intent,
  implementation records, approval state, or canonical evidence.
- Protected maerg verification uses its approved `--offline --locked` policy.
  Skott workspace Cargo remains offline but may resolve the writable project
  lock. Live installed tools and available native cached sources do not require a
  frozen lock digest, application receipt or session restart (ADR 0019).
  Acquisition remains separate from network-denied workspace execution.
- Workspace isolation protects the host from unapproved sandbox effects, not
  the sandbox from host edits. Read-only mounts are live inputs; legitimate
  external changes must not be classified as breaches or global tool blockers.
  No general file-size quota is imposed on workspace files. Use bounded streaming,
  working memory, result pages and process budgets; never enforce payload limits
  by scanning or deleting operator-owned files. Exact mutation matching and
  optional explicit preconditions may prevent lost user edits without freezing
  ordinary reads. Privileged command names are not authority; OS confinement is.
- Prefer safe Rust. Unsafe is not categorically prohibited, but each use must
  be necessary, minimally scoped, and justified by documented safety
  invariants, targeted verification, and independent review. Existing
  crate-level unsafe guards must not be broadly relaxed to bypass this rule.
- Native model transport runs on the host and is not exposed to the effect
  sandbox. An agent process inside Galla may use sandbox-local services and the
  explicitly declared inference-only IPC capability above. Never forward host
  credentials into the sandbox.
- Support executable agent workflows on Linux only until independently tested
  platform backends exist. Keep operating-system enforcement behind explicit
  interfaces so deferred platforms do not leak conditional behavior through
  provider, policy, or workflow code.

## Safeguards and operational limits

- Every limit must protect a concrete correctness, security, authority, or
  resource invariant. Do not impose a limit merely because an input or workflow
  is unusual, or because a smaller value is convenient to handle.
- Prefer actual capacity, streaming, pagination, and scoped degradation over
  fixed rejection thresholds. Where a fixed safeguard is necessary, document
  what it protects and leave ample headroom for legitimate outliers. Block
  only the operation or portion that cannot safely proceed; preserve valid
  results and independent progress wherever possible.
- Distinguish a safeguard from a command or workflow failure. Say what was
  blocked or omitted, why, and how to access retained results or proceed when
  possible. Verify that legitimate outliers pass and that exceeding a
  safeguard does not disable unrelated operations. Preserve authorization,
  isolation, and accounting requirements.

## Change and compliance rules

- Before target-workflow acceptance, give each controlled local component
  intent bundle an advisory AI review opportunity or record an explicit
  exception. The bundle is `REQUIREMENTS.md`, `CONTRACT.md`, `DESIGN.md`, and
  the canonical task-definition projection of `TODOS.yaml`; generated intent
  drafts are included even when an agent produced them.
- Treat review feedback as nonbinding input. Findings may be incorrect or
  overly exacting and never require a document change, block acceptance by
  severity, or determine compliance. When project review is required,
  acceptance requires review plus explicit human acknowledgement, or a
  deliberate exception bound to the exact bundle digests. A persistent project
  opt-out may disable the per-bundle gate but must be visible and explicit.
- Material architectural direction changes and agent-staged public-contract or
  topology changes must be governed through Forma proposals in
  `.kvist/proposals/RFC-XXXX/`. A proposal must complete drafting, revision
  freezing, advisory review, and explicit human acceptance before derived
  intent edits or task queue insertions are applied. Humans may still edit
  human-facing documents directly outside Kvist; Kvist detects hash drift and
  requires explicit validation and acceptance before execution continues.
- Keep `component accept` deterministic and local. When component intent
  review is required, validate the acknowledgement of a current `component
  review` receipt or record a deliberate exception before recording revisions.
  Project-level acceptance (`VISION.md`, `ARCHITECTURE.md`, `ROOT_CONTRACT.md`)
  remains distinct and coordinated through Forma and Sovra.
- `TODOS.yaml` orders new work as implementation with white-box tests,
  independent public-contract tests, independent source-quality review,
  specialist security audit, then independent compliance review. Each task
  has one public identity; its serial phases are not individually schedulable.
  Public-contract tests are authored outside the component from its contract
  and public interface, without access to its implementation. For Rust,
  publish the public API reference alongside the contract. Use generated
  Rustdoc for exported items, signatures, item-level usage, and
  applicable errors, panics, and safety preconditions. `CONTRACT.md` links the
  reference and explains how to compose the API, what consumers may rely on,
  and which features, policies, and external boundaries matter. Do not copy
  declarations or item inventories into the contract. Build and check API
  docs during implementation, before independent contract tests; documenting
  the API is not a separate lifecycle phase. Give protected Rust tasks a
  read-only HTML view with no implementation source pages. The clean-slate
  implementation observer still receives only source and test evidence. A
  failing contract test holds acceptance until separately scheduled development
  fixes the behavior; do not weaken the test's assertions to make it pass.
- Paused tasks (`awaiting-decision`) are processed through Sovra. Sovra yields
  exact decision plans without unreviewed mutations; applying a choice unblocks
  dependent tasks for deterministic scheduling.
- Every task must pass the approved component test suite before completion.
  An expected failure, an ignored named test, or a compile failure is not a
  successful verification result.
- Requirements state what must be achieved, contracts state what consumers may
  rely on, and designs state how a component intends to satisfy them. Do not
  duplicate normative facts across these artifacts.
- `IMPL.md` describes observed implementation behavior and is not copied from
  intended requirements, contracts, or designs. Human-facing user and
  integration documentation belongs under `/docs/`.
- Generated evidence—`IMPL.md`, compliance and review reports, status, and
  attempt logs—is exempt from the advisory document-review gate.
- A clean-slate documenter and a separate compliance reviewer must verify
  implemented behavior before it is declared compliant.
- Record intent-to-implementation discrepancies for explicit arbitration;
  do not silently alter either artifact.
- Do not treat external process success as human acceptance. Supervised
  execution records a reviewable attempt, and ambiguous interrupted attempts
  remain fenced until explicit recovery and disposition.
- A component run may execute dependency-ready tasks without per-task human
  scheduling. Successful execution is not human acceptance. Policy-controlled
  local item checkpoint commits may precede final component approval; they
  must preserve unrelated changes, never push, and retain exact evidence.
  A decision holds dependent work; ambiguous effects or commit failures stop
  execution.
- Keep acceptance distinct from VCS publication. An explicit commit option may
  create a local commit containing only the exact accepted paths and
  maerg-written evidence. It must preserve unrelated worktree and index state,
  never push, and retain accepted state for explicit recovery if commit
  creation fails.
