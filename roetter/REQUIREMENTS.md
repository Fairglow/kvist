<!-- kvist-requirements-version: 1 -->

# Shared Dependencies Requirements

The key words MUST, MUST NOT, REQUIRED, SHALL, SHALL NOT, SHOULD, SHOULD NOT,
RECOMMENDED, MAY, and OPTIONAL in this document are to be interpreted as
described in BCP 14 (RFC 2119 and RFC 8174) when, and only when, they appear in
all capitals.

## Purpose and scope

`kvist-roetter` is the shared, headless Rust library providing reusable
dependency catalogue, provisioning, and offline-readiness mechanics across Kvist.
It provides offline dependency guarantees and native Cargo cache preparation for:

- **Krona (`kvist`)**: The primary multi-tab conversational workspace TUI,
  verifying offline dependency readiness before dispatching tasks.
- **Bark (`kvist shell`)**: The deterministic CLI shell, running non-conversational
  dependency checks and acquisitions.
- **Sovra**: The decision engine subsystem handling paused tasks (`awaiting-decision`),
  evaluating dependency acquisition choices, and presenting action descriptors to
  Krona and Bark.
- **Forma**: The proposal lifecycle subsystem handling architectural changes via
  `.kvist/proposals/`, auditing locked dependency graph changes.
- **Blad**: The extended polyglot terminal viewer for markdown, code (syntect),
  diffs, and tool inspection, with no vertical scrollbar, used for inspecting
  dependency readiness reports and lockfile diffs.
- **Galla**: Mounts prepared native cache data roots (`/workspace/cargo-registry`,
  `/workspace/cargo-git`) into Linux sandboxes for offline locked verification.
- **Roles**: Enforces boundaries for `navigator` (front-end guide in Krona),
  `developer` (consuming prepared offline caches in Galla sandboxes), `architect`
  (evaluating dependency changes in proposals), and `security-reviewer` (verifying
  checksum matches and offline invariants).

The library grants no subprocess, sandbox, model-tool, human-approval, or canonical-evidence
authority of its own. It enforces offline readiness and bounded inspection without
attesting per-file content integrity or source origin.

## Stakeholders and concerns

- **Krona and Bark Consumers**: Require a single authoritative Rust provisioning
  and readiness implementation with no duplicated authority.
- **Sovra and Forma Subsystems**: Require deterministic lockfile evaluation and
  reproducible dependency resolution for paused decisions and proposals.
- **Operators**: Own selected Cargo home and native cache roots; the library must
  never grant or infer host cache paths from receipts or ambient configuration.
- **Security Reviewers**: Require bounded, deterministic, process-free inspection
  and explicit failure semantics so catalogue presence is never mistaken for
  provenance or immutable readiness.

## Functional requirements

### DEP-REQ-OUTPUT-PRESENTATION

Roetter MUST provide preparation results and diagnostics to its caller
without terminal styling. A Kvist host presenting them MUST use Blad:
structured JSON appears as YAML, untyped prose as Markdown (including
supported Mermaid), and stderr as logs. Cache data and receipts retain their
native formats.

### DEP-REQ-RUST

Rust provisioning MUST consume an existing bounded regular non-link `Cargo.lock`,
retain its exact identity, and invoke Cargo with `--locked`. It MUST NOT resolve
or update a new lockfile. Inspection checks MUST be read-only, network-free, and
process-free. Unsupported language inputs MUST fail explicitly.

### DEP-REQ-NATIVE-CACHE

Default Rust offline preparation MUST reuse the operator-selected native Cargo
home's registry index, archives, expanded sources, and Git state without vendoring,
copying, inventorying, hashing, or synchronizing package contents. The selected
home's `registry` and `git` entries MAY link to shared native data directories.
Only those root selectors MUST be resolved to canonical non-root directories before
inspection or returning mount paths; deeper metadata or source links remain
forbidden. A root MUST NOT resolve to the Cargo home or one of its ancestors.
An explicit absolute `CARGO_HOME` takes precedence over absolute `HOME/.cargo`;
neither receipts nor project configuration grants host cache paths. Catalogue
inspection MUST be process-free, write-free, and network-free, bounded to locked
packages and native metadata.
Successful catalogue or resolver validation MUST identify the expanded source
directories of those locked dependencies without enumerating unrelated cache
entries for source inspection.

### DEP-REQ-NATIVE-PROVISION

Native provisioning MUST hold a process-owned project advisory lock at
`<project>/.kvist/cargo-cache-operation.lock`; an unowned lock file MUST remain
reusable. Complete cache material MUST bypass acquisition. Acquisition MUST run
at most once, only for absent or incomplete sources. Failures MUST retain useful
fetched and extracted cache material for recovery. Recheck exact lock identity
before reporting success. Persist only a small atomic schema-version and
lock-digest receipt at `<project>/.kvist/cargo-cache.json`; do not record source
inventories, producer paths, credentials, or checksum attestations. Cargo
acquisition coordinates its own writer/GC locks; the project lock does not freeze
the shared host cache against legitimate host mutation.

### DEP-REQ-NATIVE-ADMISSION

Native preparation and explicit readiness admission MUST support locked registry
and Git sources through actual bounded offline and locked Cargo resolution when
process-free catalogue mapping is unavailable. CLI readiness MUST have current
catalogue or actual resolver evidence, not merely a historical receipt. Configured
admission MUST use only caller-approved native data endpoints and private
administrative configuration, with no host-config fallback.
Failed configured metadata MUST permit acquisition only on an observed Cargo exit 101
and a recognized offline missing-source diagnostic tied to the locked graph;
arbitrary nonzero exits, timeouts, I/O errors, configuration, and lock failures
MUST NOT be reclassified as missing dependencies. Request-bound private-home path
aliases MAY be normalized to fixed native endpoints, never inferred from subprocess output.

### DEP-REQ-PUBLICATION

Explicit directory export MUST stage candidate material separately, validate it,
recheck the lock, and publish without exposing partial material as ready.
Concurrent library writers MUST be excluded by a project-local operation lock
at `<project>/.kvist/vendor-operation.lock`. Interruption or failure MUST retain
the last published registry and report recovery state truthfully. Publication
across registry, resolver, and receipt is not a multi-file atomic transaction:
intermediate states MUST fail readiness rather than appear complete. State MUST
remain inspectable and compatible with `<project>/.kvist/vendored/`.

### DEP-REQ-VALIDATION

Filesystem and protocol inputs MUST be treated as untrusted. Catalogue identities,
package names and versions, metadata paths, and regular files MUST be validated
with explicit bounds. Traversal, symbolic links, and special files MUST fail
without following links during provisioning and metadata inspection. Explicit
export readiness MUST bind the locked graph to the receipt and resolver, reject
operation fences and missing package metadata, and distinguish missing, stale,
and malformed state. It MUST NOT traverse or hash package contents.

### DEP-REQ-SHARED-AREA

Directory export consumers MAY safely reuse one project `<project>/.kvist/vendored/`
tree without per-session copying. Readers MUST hold shared advisory locks
(`rust::read_lease`) preventing publication from replacing or deleting the tree
while in use. Idle sessions MUST NOT hold reader locks. Sandboxed write exclusion
MUST remain enforced by Galla.

### DEP-REQ-LIMITS

Vendor package, tree, byte, path, depth, and metadata limits and acquisition
output and time budgets MUST be configurable through project policy (`kvist.toml`
or `.kvist/vendor.toml`) with deterministic defaults. Invalid or unknown settings
MUST fail explicitly. Ready export material and native material with trustworthy
cheap source mapping MUST be reused without invoking Cargo or scanning source files.
The receipt MUST contain only schema version and lock digest, not host paths,
timestamps, or per-file checksums.

### DEP-REQ-EXECUTION

Host provisioning is an explicitly authorized acquisition capability, not a
sandbox. It MUST use literal argv, bounded supervised output, time, and cancellation
via Sav's process supervisor. Offline provisioning MUST instruct Cargo to resolve
offline; this flag is not OS-level network isolation. Host configuration and source
policy remain the operator's authority. Raw subprocess output MUST NOT leak into
diagnostics without caller-controlled redaction.

### DEP-REQ-CONSUMERS

Kvist subsystems MUST share one Rust provisioning and readiness implementation:

- Krona and Bark for interactive and scriptable task preparation.
- Sovra for decision evaluation of missing dependencies.
- Forma for architectural proposal review.
- Galla for sandbox cache mounts.
- Blad for artifact inspection without vertical scrollbars.

Tests MUST cover failed publication, concurrent writers, malicious inputs,
metadata failures, configurable bounds, reader/writer exclusion, lock drift,
process failures, and native offline consumers.

## Quality requirements and constraints

- **Language and Toolchain**: Rust stable edition 2024 with MSRV Rust 1.95.
- **Deterministic and Bounded**: Inspection MUST be bounded, deterministic, and
  process-free, write-free, and network-free.
- **Fail-Closed Semantics**: Missing locks, malformed metadata, unsafe paths,
  and lock drift MUST fail explicitly without silent fallback.
- **Safe Traversal**: Traversal and symbolic links MUST NOT be followed during
  provisioning or metadata inspection.
- **Minimal Dependencies**: Relies on `sav` for supervised execution, `serde`/`serde_json`
  for parsing, `sha2`/`hex` for identity hashing, `toml` for parsing, and `nix`
  for safe descriptor and file locking operations.

## Acceptance and traceability

Acceptance is established by test suite coverage and verified offline behavior:

1. Warm native cache is reused without acquisition or subprocess execution.
2. Missing sources trigger at most one locked acquisition under project advisory lock.
3. Lock drift, traversal paths, and unsafe roots fail explicitly.
4. Galla executes offline locked tests against the prepared native cache.
5. Directory export publication enforces atomic replacement and reader exclusion.
