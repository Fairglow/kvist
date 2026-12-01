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
  Explicitly approved Rust workspace/path-dependency build resources may expose
  source read-only for authoring builds, without adding peer intent to prompts
  or any peer write authority (ADR 0014).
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
  Verification denies networking and uses read-only approved dependency data
  with private writable package-manager administrative/build state, never a
  mounted user home or credentials. No routine source copy or application
  per-file checksum inventory is required. Agents must not
  write queues, intent, implementation records, approval state, or canonical
  evidence.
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
- Keep `component accept` deterministic and local. When component intent
  review is required, validate the acknowledgement of a current `component
  review` receipt or record a deliberate exception before recording revisions.
  Project-level acceptance remains separate and planned.
- `TODOS.yaml` orders new work as implementation with white-box tests,
  independent public-contract tests, independent source-quality review,
  specialist security audit, then independent compliance review. Each task
  has one public identity; its serial phases are not individually schedulable.
  Public-contract tests are authored outside the component from its contract
  and public interface, without access to its implementation. A failing
  contract test holds acceptance until separately scheduled development fixes
  the behavior; do not make the test pass by weakening its assertions.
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
- Record intent-to-implementation discrepancies for explicit
  arbitration; do not silently alter either artifact.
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
