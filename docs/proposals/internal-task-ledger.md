# Internal Task Ledger: Maerg-Owned Opaque Bookkeeping

**Status:** Proposed architecture specification replacing user-editable
per-component `TODOS.yaml` files. No backwards compatibility with legacy
`TODOS.yaml` is required; this specifies the clean target design.

---

## 1. Problem and Recommendation

Today, Kvist places `TODOS.yaml` directly inside each component directory
alongside human-authored specifications (`REQUIREMENTS.md`, `CONTRACT.md`,
`DESIGN.md`, `IMPL.md`). In practice this created three persistent problems:

1. **Mixed ownership signals:** Because `TODOS.yaml` is readable YAML sitting
   right beside editable Markdown documents, humans are naturally tempted to
   open and hand-edit task statuses, dependencies, or revision hashes—bypassing
   Maerg's invariants, attempt journals, dependency checks, and audit trails.
2. **False security from schema validation:** Plain YAML schema validation
   cannot detect valid-schema manual tampering (for example, flipping a task
   from `blocked` to `completed` or deleting a dependency).
3. **Directory clutter:** Machine bookkeeping state (timestamps, attempt logs,
   revision hashes, lock metadata, revalidation causes) pollutes the component's
   human-facing specification directory.

**Recommendation:**

- **Maerg is the sole owner, reader, and writer** of task queues and project
  acceptance ledgers. Humans and agents interact with tasks **exclusively
  through Kvist's official CLI, Bark, Krona, and read-only MCP projections**.
- **Relocate all bookkeeping into `.kvist/ledger/`** under a dedicated,
  integrity-checked, **compressed binary container format** (`.kvq` for
  component queues, `.kvstate` for project-level root acceptance state).
- **Clean component directories:** Every component directory now contains
  strictly its **4 human-facing artifacts** (`REQUIREMENTS.md`, `CONTRACT.md`,
  `DESIGN.md`, `IMPL.md`) plus its implementation and tests.
- **Complete operator tooling:** Provide first-class inspection, visualization,
  export, verification, and Git diff/merge tooling so no operator ever needs to
  touch raw ledger files.

---

## 2. Storage Layout and Component Boundaries

Component-level isolation is preserved strictly—each component still has its
own independent, component-scoped queue file so changes to one component never
touch or lock another component's ledger:

```text
<project>/
├── VISION.md
├── ARCHITECTURE.md
├── ROOT_CONTRACT.md
├── kvist.toml
├── .gitattributes                 # Optional Git textconv & semantic merge rules
├── .gitignore                     # Ignores runtime .kvist/*, allows proposals/ & ledger/
├── .kvist/
│   ├── proposals/                 # VCS-tracked Forma proposals (human-editable .md + metadata.json)
│   │   └── RFC-0001/
│   └── ledger/                    # VCS-tracked Maerg-owned opaque ledgers (DO NOT EDIT)
│       ├── project.kvstate        # Root acceptance hashes, review receipts, Forma policy receipts
│       └── components/
│           ├── root.kvq           # Queue for single-component root project (when root is a component)
│           ├── maerg.kvq          # Queue for component `maerg`
│           └── crates__core.kvq   # Queue for nested component `crates/core`
└── <component>/
    ├── REQUIREMENTS.md            # Human-editable
    ├── CONTRACT.md                # Human-editable
    ├── DESIGN.md                  # Human-editable
    ├── IMPL.md                    # Generated evidence / implementation record
    └── src/                       # Human-editable source code
```

### Component key mapping

A component's canonical relative path (normalized POSIX separators, no `.` or
`..`) maps deterministically to a filename under `.kvist/ledger/components/`:

- Root component (`.`): `root.kvq`
- Top-level component (`maerg`): `maerg.kvq`
- Nested component (`crates/core`): path segments encoded unambiguously via
  percent-escaping or double-underscore encoding with a canonical `component_path`
  field stored inside the ledger header and verified on load (rejecting path
  mismatch or duplicate mappings).

---

## 3. Binary Container Format (`.kvq` and `.kvstate`)

To make accidental manual edits practically impossible, detect corruption or
external tampering immediately, and keep VCS footprints tiny, Maerg stores
ledgers in a simple, deterministic, self-verifying compressed container:

### Wire layout (little-endian)

```text
+-------------------------------------------------------------------+
| Magic bytes (4 bytes):        "KVQ1" (queue) or "KVS1" (project)  |
| Format version (2 bytes u16): 0x0001                              |
| Flags (2 bytes u16):          bit 0 = compression (1 = zstd)      |
|                               bit 1 = authenticated (0 or 1)      |
| Uncompressed length (8 bytes u64)                                 |
| Uncompressed SHA-256 (32 bytes): SHA-256 of canonical JSON bytes  |
| Payload (remaining bytes):    zstd-compressed canonical UTF-8 JSON|
+-------------------------------------------------------------------+
```

### Format properties

1. **Deterministic serialization:** Inside the container, the payload is
   **canonical JSON** (sorted object keys, compact UTF-8, normalized timestamps)
   compressed with deterministic `zstd` settings (fixed compression level, no
   timestamps/random salt). Identical logical queue states always produce
   bit-for-bit identical `.kvq` files, preventing spurious Git diffs.
2. **Fail-closed integrity verification:** On every load, Maerg verifies:
   - Non-symlink regular file (`O_NOFOLLOW`) and bounded maximum decompressed
     size (protecting against zip-bomb payloads).
   - Exact magic header (`KVQ1` / `KVS1`) and supported version.
   - Exact decompressed byte length and SHA-256 checksum match.
   - Strict deserialization (`#[serde(deny_unknown_fields)]`) and semantic
     invariants (DAG acyclicity, valid requirement locators, valid state
     transitions, matching `component_path`).
   - Any mismatch fails closed with a clear diagnostic pointing to
     `kvist ledger verify` / `kvist recover`—never silently accepting corrupted
     or hand-patched state.
3. **Atomic persistence:** Writes go through a same-directory `NamedTempFile`,
   `sync_all()`, and atomic rename under the component's exclusive operation
   lock.
4. **Canonical intent projection preserved (ADR-0002):** Advisory review
   (`kvist component review`) still hashes the exact canonical projection of
   task definitions (`id`, `title`, `description`, `context`, `purpose`,
   `expected_outcome`, `kind`, `depends_on`, `requirements`) extracted from the
   `.kvq` payload, excluding runtime status/timestamps/attempt state.

---

## 4. Honest BKM Tradeoff Analysis (Compressed Files in Git)

Using compressed binary files for VCS-tracked workflow state intentionally
departs from the common Git expectation that every committed file is plain
text. Being upfront about this tradeoff—and engineering proper mitigations—is
essential:

| Tradeoff | Impact of compressed `.kvq` in Git | Mitigation built into Kvist |
| :--- | :--- | :--- |
| **`git diff` & PR readability** | Raw `git diff` shows `Binary files a/... and b/... differ` instead of task changes. | Provide **`kvist ledger git-textconv <FILE>`** and configure `.gitattributes` (`*.kvq diff=kvist-ledger`). With one local git config command (`kvist ledger setup-git`), `git diff` and `git log -p` render clean, syntax-highlighted YAML diffs automatically! Also provide `kvist ledger diff <REV_A> <REV_B>` without Git driver setup. |
| **Git branch 3-way merges** | Git's default line-based merge cannot auto-merge two branches that both modified `maerg.kvq`. | Provide **`kvist ledger git-merge <BASE> <OURS> <THEIRS>`** (registered via `merge=kvist-ledger` in `.gitattributes`). Because Maerg understands task IDs, attempt journals, and revision hashes semantically, it merges disjoint task updates cleanly and surfaces true same-task conflicts with structured diagnostics instead of corrupted YAML conflict markers! |
| **Repository growth** | Binary blobs don't delta-compress as well as text in naive storage (though Git packfiles do binary delta compression). | `.kvq` files are tiny (typically 2–20 KB compressed) and change only on discrete workflow transitions; packfile overhead is negligible. |
| **Emergency human inspection** | An operator debugging CI or a broken branch cannot run `cat maerg/TODOS.yaml`. | Provide **`kvist ledger dump <COMPONENT> [--format yaml\|json]`** (read-only, renders via Blad, works even offline with zero config) so inspection is always one command away. |

**Why this tradeoff is worth it for Kvist:** Task queues are *not* human prose—
they are transactional state machines coupled to cryptographic intent digests,
5-phase verification gates, and attempt ledgers. Treating them like Git's own
`.git/index` or Cargo/Bazel binary caches—strictly tool-owned, integrity-checked,
with rich read-only inspection and semantic diff/merge drivers—eliminates an
entire class of accidental state corruption while keeping component directories
clean and focused on human specifications.

---

## 5. Complete Operator & Agent Tooling Surface

Because nobody reads or edits `.kvq` directly, Maerg MUST expose complete,
ergonomic, Blad-rendered commands for every legitimate workflow operation:

Krona reads canonical task projections, not `.kvq` files. Switching the
storage backend must preserve task IDs, selectors, statuses, deterministic
output and approval semantics. Expose new operator commands through
`:bark` and direct CLI, and embed bounded task or graph views through Blad
where useful. Raw exports and Git drivers remain standalone machine
interfaces; they are not navigator tools. Prove parity with the existing
Maerg-backed CLI and Krona views before changing the storage backend.

### Inspection & visualization (read-only)

| Command | Purpose |
| :--- | :--- |
| `kvist task list [COMPONENT] [--status <S>] [--all]` | Concise table of tasks, phases, status, dependencies, and blockers. |
| `kvist task show [COMPONENT] <TASK_ID>` | Full Blad-rendered view of a task's context, purpose, requirements, phases, expected outcomes, and attempt history. |
| `kvist task graph [COMPONENT] [--project]` | Renders the task dependency DAG as a Mermaid diagram via Blad (single component or cross-component projection). |
| `kvist task next [COMPONENT]` | Shows the next ready task(s) and explains why blocked tasks are waiting. |
| `kvist task log [COMPONENT] <TASK_ID>` | Inspects recorded verification and attempt evidence. |
| `kvist ledger dump <COMPONENT> [--format yaml\|json]` | Read-only deterministic projection of the full ledger for debugging, CI artifacts, or archival review. |
| `kvist ledger diff <COMPONENT> <GIT_REV_A> [GIT_REV_B]` | Semantic diff of task additions, status transitions, and revision updates between two Git commits (or commit vs. working tree). |
| `kvist ledger verify [PROJECT_DIR]` | Verifies magic headers, SHA-256 checksums, schemas, and component-path bindings across all `.kvq` and `.kvstate` files. |

### Mutation & lifecycle (guarded Maerg transactions)

All existing Maerg task commands operate seamlessly against `.kvq` without the
user ever knowing or caring about the underlying wire format:

- `kvist task plan` / `kvist task apply --approve <SHA256>` (and Forma delivery slices)
- `kvist task transition <COMPONENT> <TASK_ID> <STATE>`
- `kvist task run` / `kvist task finalize` / `kvist recover`
- `kvist component accept` (records accepted document hashes inside the component's `.kvq`)
- `kvist project accept` (records accepted root hashes inside `.kvist/ledger/project.kvstate`)

### Git integration helpers

- `kvist ledger setup-git` — installs repo-local `.git/config` entries for
  `diff.kvist-ledger.textconv = "kvist ledger git-textconv"` and
  `merge.kvist-ledger.driver = "kvist ledger git-merge %O %A %B"` matching
  `.gitattributes`.
- `kvist ledger git-textconv <PATH>` — decodes a `.kvq` / `.kvstate` file to
  canonical human-readable YAML on stdout (read-only, zero side effects).
- `kvist ledger git-merge <BASE> <OURS> <THEIRS>` — performs deterministic
  3-way semantic merge on task queues; exits `0` on clean merge or non-zero with
  an actionable conflict summary (never leaves corrupted bytes).

---

## 6. Cross-Component Coordination (Derived Projection, Not a Single Queue)

Keeping `.kvq` files **per-component** preserves component autonomy, independent
locking, and ADR-0001 isolation. When a Forma proposal spans multiple
components:

- **Authoritative task definitions** stay in each component's own `.kvq`.
- **Cross-component ordering** is owned by the Forma proposal's
  `delivery_slices[]` (`sequence_order` + `depends_on`) and projected dynamically
  by `kvist task graph --project` / `kvist status`.
- No global mutable `TODOS.yaml` replaces component queues, avoiding a single
  lock bottleneck and cross-component merge contention.

---

## 7. Delivery and Verification

1. **Phase 1 — Container codec & `project.kvstate`:**
   - Implement `maerg::ledger` codec (`KVQ1`/`KVS1` framing, deterministic
     canonical JSON + `zstd` compression, SHA-256 verification, bounded
     decompression, atomic no-symlink writes) and `kvist ledger verify|dump`.
2. **Phase 2 — Switch component queues from `TODOS.yaml` to `.kvist/ledger/components/*.kvq`:**
   - Update `discovery`, `artifacts`, `component_documents`, `task_queue`,
     `init`, `convert`, `reverse_discovery`, `validate`, `repair`, and `ROOT_CONTRACT.md`
     (4 human-facing component docs + internal `.kvq` ledger).
   - Update `.gitignore` to whitelist `!/.kvist/ledger/`.
3. **Phase 3 — Git `textconv` & semantic merge driver:**
   - Implement `kvist ledger diff`, `kvist ledger git-textconv`,
     `kvist ledger git-merge`, and `kvist ledger setup-git`.
   - Verify with unit/integration tests covering corruption detection, truncated
     files, zip-bomb rejection, bit-for-bit determinism, and 3-way semantic
     merges (disjoint task updates merge cleanly; same-task conflicting
     transitions fail closed cleanly).
