# Greenfield Onboarding, Rust Bootstrap, and Project-Level Acceptance

**Status:** Proposed specification extending [Forma](forma.md) and
[Krona](skott-kvist-mcp.md). Addresses the project-level acceptance gap noted
in [ADR 0002](../decisions/0002-advisory-document-review.md) and defines the
complete pre-initialization user journey for new projects—with first-class Rust
ergonomics.

**Available now:** Bare `kvist` opens an offline workspace. `:init` previews
the normal scaffold for a strictly empty directory and requires separate
confirmation. Existing codebases and partial setup keep the `convert`,
`reverse-discover`, `doctor`, and `repair` routes in `:bark` or the direct CLI.
Rust-specific scaffolding flags, project acceptance, and guided Forma
adoption below are targets, not current commands.

---

## 1. Problem and Recommendation

Kvist already has a strong workflow *after* a project and its components exist
(`component accept` → `task plan` → `task run` → sandboxed verification). Two
critical gaps remain at the front of the lifecycle:

1. **No guided design-to-scaffold journey:** Krona can initialize an empty
   directory but does not yet guide the operator from a plain-language idea
   to a coherent `VISION.md`,
   `ARCHITECTURE.md`, `ROOT_CONTRACT.md`, Cargo workspace layout, and
   dependency-ordered component intent.
2. **No project-level acceptance surface:** [ADR 0002](../decisions/0002-advisory-document-review.md)
   defines advisory review and exact hash-bound acceptance for component intent
   (`kvist component accept`), while explicitly deferring acceptance of
   project-level root intent (`VISION.md`, `ARCHITECTURE.md`,
   `ROOT_CONTRACT.md`). Without project-level acceptance, Maerg cannot detect
   root-document staleness or enforce *"Approve `VISION.md` and
   `ARCHITECTURE.md` before detailed component work"* (`ROOT_CONTRACT.md`).

**Recommendation:**

1. Make bare `kvist` (Krona) **pre-init aware**: detect empty directories,
   existing Rust repositories, and initialized Kvist projects cleanly, and guide
   greenfield creation through Forma (`RFC-0001`, `kind: "greenfield_project"`).
2. Add **Project-Level Acceptance** (`kvist project validate`, `kvist project
   review`, `kvist project accept`), recording root artifact hashes and review
   receipts in a Maerg-owned project acceptance record, detecting root
   staleness independently of the UI. The [ledger proposal](internal-task-ledger.md)
   specifies a possible storage backend, not a prerequisite for onboarding.
3. Support **progressive, dependency-ordered component creation** with native
   Rust workspace/crate alignment ([ADR 0003](../decisions/0003-align-rust-workspace-with-components.md),
   [ADR 0008](../decisions/0008-top-level-workspace-peer-components.md),
   [ADR 0011](../decisions/0011-vendored-offline-builds.md),
   [ADR 0012](../decisions/0012-pinned-rust-toolchains.md))—never dumping an
   unreviewable wall of generated files all at once.

---

## 2. Entry States (Before Anything Is Initialized)

When the user runs `kvist` (Krona) or `kvist init` in a directory `DIR`, Maerg
classifies `DIR` deterministically without writing any files:

| Detected directory state | Krona (interactive) UX | Deterministic CLI equivalent |
| :--- | :--- | :--- |
| **Empty directory** (or `.git/` + `LICENSE`/`README.md` only) | Opens Krona in **Pre-Init Mode** with three explicit choices: *(1) Shape a new project with Forma (conversational)*, *(2) Scaffold minimal Kvist project (`kvist init`)*, *(3) Quit*. | `kvist init [--rust [--workspace]]` |
| **Existing Rust project** (`Cargo.toml` + `src/` or workspace members, no `kvist.toml`) | Opens Krona in **Adoption Mode**: offers *(1) Reverse-discover draft intent from existing code*, *(2) Start with a Forma adoption proposal*, *(3) Quit*. Never claims to know original intent without human review. | `kvist convert .` or `kvist reverse-discover .` |
| **Initialized Kvist project** (`kvist.toml` present and valid) | Opens normal Krona workspace; highlights unaccepted root intent or next ready action. | `kvist status` |
| **Partial / broken Kvist state** | Refuses silent initialization; renders diagnostic summary and routes to `kvist doctor` / `kvist repair`. | `kvist doctor` |

**Non-interactive & offline rule:** Explicit CLI commands and non-TTY
invocations never launch Krona. Local scaffolding, review-exception handling,
validation and acceptance must not require a configured LLM. Selected
model-backed steps such as advisory review or reverse discovery retain
their own prerequisites. Ship a deterministic command route in each slice
so the operator can also complete it from `:bark`, standalone Bark or scripts.

---

## 3. End-to-End Greenfield Rust User Journey

Consider a developer starting from zero:

```bash
mkdir bookmark-sync && cd bookmark-sync
git init
kvist
```

### Stage 0 — Conversational Discovery (Zero Disk Effects)

1. Krona sees an empty Git repository and offers **Shape a new project with
   Forma**.
2. The `navigator` / `architect` conducts a **short, structured discovery
   conversation** (typically 2–4 focused exchanges, never an endless
   interrogation) covering:
   - **Problem & users:** What problem are we solving, for whom, and what are
     explicit non-goals?
   - **Target stack & topology:** Rust single binary/library crate vs. Cargo
     workspace with peer components (e.g., `core` library + `cli` binary +
     `storage` crate), MSRV / pinned toolchain (`rust-toolchain.toml`), and
     key constraints (offline, `#![forbid(unsafe_code)]`, latency, security).
   - **Initial milestone:** What is the smallest useful v0 slice?
3. Nothing has been written to disk yet. The user can abandon the session at any
   time with zero leftover files.

### Stage 1 — Forma Proposal `RFC-0001` (`greenfield_project`)

1. When the operator explicitly requests a draft, the host offers a typed
   preparation operation (`kind: "greenfield_project"`), disclosing any
   model or storage use. No project MCP server runs before managed scope
   exists; an optional `architect` drafting request is separate from the
   navigator and does not enroll the directory or gain write permission.
2. Krona opens a **host confirmation panel** with a full Blad preview of
   `RFC-0001/proposal.md` (covering Problem/Vision summary, proposed Component
   Topology diagram in Mermaid, Rust workspace structure, non-goals, and
   phased delivery slices).
3. User confirms → Maerg bootstraps minimal `.kvist/proposals/RFC-0001/`
   (`proposal.md` + `metadata.json`), `.gitignore` (tracking
   `!/.kvist/proposals/` and ignoring runtime `.kvist/` state), and `kvist.toml`.
4. **User freedom:** At any point, the user can press the editor shortcut (or
   edit `.kvist/proposals/RFC-0001/proposal.md` in another terminal) to rewrite
   sections directly. Krona detects hash drift immediately and offers one-click
   `kvist proposal sync RFC-0001`.
5. Optional advisory review (`architect` / `security-reviewer`) → user accepts
   direction in the host confirmation panel (`kvist proposal accept RFC-0001
   --revision R --digest H --rationale "..."`).
   - *Still zero living intent docs or Rust files written until explicitly staged
     and confirmed.*

### Stage 2 — Root Intent Generation & Project-Level Acceptance

Accepting `RFC-0001` unlocks **Slice 1 (`kind: "root_documents"`)**:

1. The host requests an exact, validated Maerg preview of:
   - **`VISION.md`** — purpose, target users, principles, explicit non-goals.
   - **`ARCHITECTURE.md`** — system boundaries, component dependency table,
     Mermaid topology diagram, trust boundaries, quality attributes.
   - **`ROOT_CONTRACT.md`** — global invariants (e.g., Rust edition, safety
     rules, testing & verification expectations, offline policy).
   - **Rust root scaffold** (when Rust is selected):
     - `rust-toolchain.toml` (pinned channel per ADR-0012).
     - Root `Cargo.toml` (Cargo workspace with `resolver = "3"` and empty or
       planned `members`, or single-crate manifest if non-workspace).
     - `.gitignore` (standard Rust `/target` + Kvist rules).
2. Krona displays each file as a browsable Blad tab in the confirmation panel.
   User confirms → Maerg writes the files atomically as **unaccepted root
   drafts**.
3. The user may freely edit `VISION.md`, `ARCHITECTURE.md`, or
   `ROOT_CONTRACT.md` in their own editor.
4. **Advisory review & Project-Level Acceptance:**
   ```bash
   kvist project validate        # structural & link validation (local, fast)
   kvist project review          # optional/configured advisory AI review (ADR-0002)
   kvist project accept          # records canonical root digests
   ```
   - `kvist project accept` binds the exact SHA-256 digests of `VISION.md`,
     `ARCHITECTURE.md`, and `ROOT_CONTRACT.md` (plus the review receipt or
     explicit `--exception "<REASON>"`).
   - From this moment onward, any later human edit to `VISION.md`,
     `ARCHITECTURE.md`, or `ROOT_CONTRACT.md` marks the project root **`stale`**
     (visible in `kvist status`, `kvist validate`, and Krona's header),
     requiring explicit re-acceptance before downstream delivery proceeds.

### Stage 3 — Progressive Component Design & Rust Crate Bootstrap

Rather than generating all components in one overwhelming batch, Forma
sequences **Slice 2 (`kind: "component_bootstrap"`)** **one component at a
time, in topological (provider-first) order**:

For example, in a workspace with `core` (library) → `cli` (binary):

1. **Bootstrap `core` first (provider before consumer):**
   - A host-only delivery preview stages:
     - `core/Cargo.toml` + `core/src/lib.rs` (minimal compiling stub) + update
       to workspace `Cargo.toml` `members`.
     - `core/REQUIREMENTS.md` (testable requirements & acceptance criteria).
     - `core/CONTRACT.md` (public Rust API behavior, errors, invariants, linking
       generated Rustdoc rather than duplicating signatures).
     - `core/DESIGN.md` (private data structures, module strategy, failure
       handling).
     - `core/IMPL.md` (initial empty implementation record).
     - An empty task queue initialized through Maerg's active queue backend.
2. **Iterative refinement per component:**
   - The user can accept all three docs together, OR refine progressively
     (`REQUIREMENTS.md` first → `CONTRACT.md` → `DESIGN.md`), editing any file
     in `$EDITOR` at will.
   - `kvist component validate core` → `kvist component review core` →
     `kvist component accept core`.
   - Accepting `core` freezes `core/CONTRACT.md`'s revision hash.
3. **Bootstrap `cli` next (consumer sees `core/CONTRACT.md` only):**
   - Because `core/CONTRACT.md` is now accepted, `architect` drafts `cli`'s
     intent referencing `core/CONTRACT.md` (never `core/DESIGN.md` or
     `core/src/`, preserving ADR-0001 context isolation!).
   - User reviews, edits if desired, and runs `kvist component accept cli`.

### Stage 4 — Rust Environment Readiness & Task Scheduling

Before the first `developer` sandbox runs:

1. **Host Rust readiness check** (guided cleanly by Krona or CLI):
   - `kvist toolchain` — verifies and provisions the pinned toolchain from
     `rust-toolchain.toml` (ADR-0012).
   - If external crates are declared in `Cargo.toml`: `cargo generate-lockfile`
     (operator-confirmed) followed by `kvist vendor` / native offline cache
     acquisition (ADR-0011 / ADR-0020) so sandboxed builds run `--offline
     --locked` with zero network access.
   - `kvist task approve-policy` — operator signs effective sandbox/test policy.
2. **Task delivery slice (`kind: "component_delivery"`):**
   - A host-only delivery preview stages a `NewWorkPlan` for `core` (then `cli`),
     showing ordered 5-phase delivery items (implementation + white-box tests,
     independent public-contract tests, source review, security audit,
     compliance review) traced to `REQUIREMENTS.md` locators.
   - Operator confirms → Maerg records the tasks through the active queue backend.
3. **Execution & RFC Closure:**
   - Operator runs `kvist task run core` in `:bark` or directly. Native
     launch and live observation depend on Krona's separately qualified
     run ownership and control routes.
   - Once all slices of `RFC-0001` are completed and verified, operator closes
     `RFC-0001` via `kvist proposal close RFC-0001 --summary "..."` (`status:
     delivered`).

---

## 4. Project-Level Acceptance Specification

To close the gap deferred in ADR-0002, Maerg provides a first-class `kvist
project` command group mirroring `kvist component`:

| Command | Behavior |
| :--- | :--- |
| `kvist project status` | Shows root document revisions (`VISION.md`, `ARCHITECTURE.md`, `ROOT_CONTRACT.md`), acceptance state (`unaccepted` \| `current` \| `stale`), and exact staleness causes. |
| `kvist project validate` | Local deterministic validation: version headers, required sections, valid Markdown, component-table topology consistency with workspace directories, non-symlink checks. |
| `kvist project review` | Runs scoped advisory review (`architect` and optionally `security-reviewer`) over the exact canonical root bundle (`VISION.md`, `ARCHITECTURE.md`, `ROOT_CONTRACT.md`) and stores a hash-bound receipt. |
| `kvist project accept [--proposal <RFC-XXXX>] [--exception "<REASON>"]` | Local, deterministic operator acceptance. Validates root bundle, verifies review receipt acknowledgement (or records explicit exception when `[review] required = true`), enforces `[forma]` policy if configured, and records exact SHA-256 digests. |

### Root Staleness Propagation Rules

- Changing `VISION.md`, `ARCHITECTURE.md`, or `ROOT_CONTRACT.md` marks the
  **project root** `stale` immediately.
- Downstream component task execution checks root acceptance state:
  - Changing **`ROOT_CONTRACT.md`** halts new component dispatches until the
    updated root contract is re-accepted (`kvist project accept`), because
    `ROOT_CONTRACT.md` is injected into every component's authority boundary.
  - Changing **`VISION.md`** or **`ARCHITECTURE.md`** flags root staleness in
    `status` and requires `kvist project accept` before staging new Forma
    delivery slices or bootstrapping new components; existing unaffected
    component tasks explicitly warn and may be held per policy.

---

## 5. UX Design Principles (Avoiding Friction & Surprise)

1. **Progressive disclosure, never a wall of generated text:** One proposal →
   root docs → one component at a time. Each confirmation shows a human-sized,
   reviewable diff in Blad.
2. **Never trap the user in conversation:** At every stage, show the exact
   equivalent `kvist ...` CLI command and allow editing any Markdown or Rust
   file directly in `$EDITOR`.
3. **No hidden network or toolchain magic:** Toolchain provisioning
   (`kvist toolchain`) and crate acquisition (`kvist vendor`) are always
   explicit, visible steps—never silent background downloads during `init` or
   chat.
4. **Honest about prerequisites:** If no model profile is configured, Krona
   pre-init mode tells the user upfront and offers either `kvist agent setup` or
   offline manual scaffolding (`kvist init --rust`), never silently failing.
5. **Fast single-crate Rust default, seamless upgrade to workspace:** A simple
   Rust CLI or library does not need a 5-crate workspace on day one. Support
   both **single-crate root projects** (root directory is both project and sole
   component) and **multi-crate Cargo workspaces** cleanly, with Forma's
   `topology_change` slice handling later crate extraction cleanly.

---

## 6. Delivery and Verification

1. **Gate 1 (Foundation):** Implement `kvist project validate|status|accept`,
   Maerg-owned root acceptance storage, root staleness
   detection, and `kvist init --rust [--workspace]` deterministic scaffolding.
2. **Gate 2–3 (Krona Pre-Init):** Teach bare `kvist` / Krona to detect empty
   and non-Kvist Rust directories and present Pre-Init / Adoption modes cleanly.
3. **Gate 4 (Forma Integration):** Wire `root_documents` and
   `component_bootstrap` slice staging into Maerg's deterministic operations
   and Krona's host confirmation panels.
4. **Gate 5 (End-to-End Verification):** Automated fixture test exercising the
   full greenfield Rust journey from an empty temp directory → `RFC-0001` →
   root acceptance → provider crate + consumer crate bootstrap → offline
   verification → passing tests → `RFC-0001` closed `delivered`. Exercise
   the same lifecycle without inference through Bark and direct CLI,
   and check that cancellation before confirmation writes no scaffold.
