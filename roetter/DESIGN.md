<!-- kvist-design-version: 1 -->

# Shared Dependencies Design

## Design overview

`kvist-roetter` provides reusable dependency catalogue inspection, native Cargo
cache preparation, offline readiness gates, and directory export primitives.
It operates as the dependency engine for:

- **Krona (`kvist`)**: The primary multi-tab conversational workspace TUI,
  performing readiness checks before launching developer workflows.
- **Bark (`kvist shell`)**: The deterministic CLI shell, driving non-conversational
  dependency checks and acquisitions.
- **Sovra**: The decision engine subsystem scheduling paused tasks (`awaiting-decision`)
  and presenting dependency acquisition choices to Krona and Bark.
- **Forma**: The proposal lifecycle subsystem reviewing architectural changes via
  `.kvist/proposals/`, validating lockfile stability.
- **Blad**: The extended polyglot terminal viewer for markdown, code (syntect),
  diffs, and tool inspection, with no vertical scrollbar, rendering catalogue
  views and lockfile diffs.
- **Galla**: Independent Linux sandbox enforcement boundary mounting prepared
  native data roots (`/workspace/cargo-registry`, `/workspace/cargo-git`).
- **Roles**: Enforces boundaries for `navigator` (front-end guide in Krona),
  `developer` (consuming prepared offline caches in Galla sandboxes), `architect`
  (evaluating dependency additions in proposals), and `security-reviewer` (verifying
  offline invariants and checksum integrity).

The default preparation backend is `rust::cache`, which reuses the operator's
native Cargo home without copying or hashing package contents. A separate
directory export transaction provides isolated `.kvist/vendored/` trees when
explicitly configured.

## Internal structure

Roetter is library-only; preparation results, typed errors and captured
tool output reach the calling CLI or TUI. That host owns format selection and
Blad rendering. No renderer participates in the native cache, receipt or
admission paths.

| Module               | Responsibility                                                                                                    |
| -------------------- | ----------------------------------------------------------------------------------------------------------------- |
| `src/rust.rs`        | Native cache view, admission, and provisioning workflows; directory export transactions and process orchestration |
| `src/vendoring.rs`   | Consolidates catalogue, report, and manifest types and serialization helpers                                      |
| `src/limits.rs`      | Configurable vendor policy and resource bounds (`VendorLimits`) loaded from project configuration                 |
| `src/publication.rs` | Staged directory publication, recovery preservation, and atomic replacement logic                                 |
| `src/resolver.rs`    | Safe `[source]` replacement table generation and sandbox destination retargeting                                  |
| `src/fs.rs`          | Bounded, descriptor-relative, non-following filesystem traversal and atomic file operations                       |
| `src/integrity.rs`   | Metadata presence checks, locked checksum validation, and archive verification                                    |
| `src/lib.rs`         | Public library API exports and error definitions                                                                  |

### Native Cache Preparation

Record expanded source locations already encountered by the locked catalogue
inspection or successful metadata validation. Registry paths are anchored to
`registry/src`; Git paths are anchored to `git/checkouts` and retain the
checkout revision so workspace siblings and documentation remain readable.
This map is returned in memory only, not written to the cache receipt.

#### Pure Catalogue Inspection

`rust::cache::view` inspects native registry index, archive, and expanded source
directories relative to the operator-selected Cargo home:

- Inspects canonical crates.io sparse namespace metadata records and validates
  SHA-256 checksums from `Cargo.lock`.
- Confirms archive presence, expanded `Cargo.toml`, and `.cargo-ok` markers.
- Never traverses or hashes individual package source files.
- Sources lacking trustworthy cheap mapping yield `UnsupportedCacheSource`,
  preserving honest boundaries without false readiness claims.

#### Configured Admission via Sandboxed Metadata

When cheap mapping is unavailable, `rust::cache::admit_with` verifies locked
sources via bounded native metadata execution in a private Galla sandbox:

- The callback executes literal `cargo metadata --offline --locked --format-version 1 --all-features`.
- Validates each external package name, version, and source against `Cargo.lock`.
- Maps fixed sandbox endpoints (`/workspace/cargo-registry/src`, `/workspace/cargo-git/checkouts`)
  back to host roots with non-following checks.
- Normalizes private administrative Cargo home symlink paths without rewriting
  JSON or accepting arbitrary paths.
- Only an observed Cargo exit 101 with an anchored offline missing-source error
  classifies as `VendoringIncomplete`, permitting one acquisition. Other failures
  propagate as errors without triggering downloads.

#### Descriptor Anchoring and Advisory Locking

- Projects and Cargo homes are anchored with non-following descriptors (`O_PATH | O_DIRECTORY | O_NOFOLLOW`).
- `registry` and `git` selectors in the Cargo home may be symlinks to shared native
  data; only those root selectors are resolved to canonical directories before
  returning mount paths to Galla. Targets must not be filesystem root, Cargo home,
  or its ancestors.
- Native provisioning acquires `<project>/.kvist/cargo-cache-operation.lock` via
  process advisory locking (using `flock` / `nix::fcntl`).
- On successful validation or acquisition, writes an atomic minimal receipt to
  `<project>/.kvist/cargo-cache.json` containing only `schema_version` and `lockfile_digest`.

### Explicit Directory Export

When directory export is configured:

1. `rust::provision` acquires an exclusive operation lock at
   `<project>/.kvist/vendor-operation.lock`.
2. Candidate material is populated in a private staging directory on the same filesystem.
3. The staged directory is validated against `Cargo.lock`, checking package metadata
   and source configuration against loaded `VendorLimits`.
4. The lockfile identity is rechecked before atomic directory replacement to
   `<project>/.kvist/vendored/`.
5. Atomic per-file updates replace the minimal receipt (`.kvist/vendor.json`) and
   the generated resolver configuration (`.kvist/sandbox-cargo/config.toml`).
6. Readers acquire shared advisory locks via `rust::read_lease`, preventing
   concurrent replacement while tools or builds are active.

## Interactions and state

Roetter aligns with Kvist's scope-aware storage routing:

- **Project Scope**: When operating within an identified project root:
  - Cache receipts: `<project>/.kvist/cargo-cache.json`
  - Advisory locks: `<project>/.kvist/cargo-cache-operation.lock`
  - Vendored tree: `<project>/.kvist/vendored/`
  - Logs: `<project>/.kvist/logs/`
  - Sessions: `<project>/.kvist/sessions/`
- **Standalone Scope**: When executing outside a project root:
  - Cache storage: `$XDG_CACHE_HOME/kvist/`
  - Locks and runtime logs: `$XDG_STATE_HOME/kvist/`
  - Session data: `$XDG_DATA_HOME/kvist/`

Configuration resolves through the standard 5-file XDG hierarchy, loading vendor
limits from project `kvist.toml` or `.kvist/config.toml`.

## Algorithms and decisions

- **Checksum verification**: Sparse crates.io registry files are validated against
  `Cargo.lock` SHA-256 digests.
- **Atomic replacement**: Staged vendor directories are finalized using atomic rename
  operations under exclusive locks.

## Failure and recovery

- **Explicit Errors**: Missing lockfiles, malformed metadata, unsafe paths,
  lock drift, and busy operation locks return typed errors.
- **No Uncoordinated Deletion**: Failed acquisitions or interrupted stages retain
  valid fetched material in the native cache or staging directory for inspection.
- **Lock Recovery**: Process-held advisory locks automatically release if the
  owning process terminates unexpectedly; unowned lock files remain reusable.
- **Atomic State**: Receipts and resolver configurations update atomically;
  intermediate multi-file inconsistencies fail readiness checks cleanly.

## Security and resource design

- **Untrusted Inputs**: All lockfile, metadata, and filesystem entries are treated
  as untrusted. Paths are checked for traversal and symbolic links are rejected
  beneath data roots.
- **Configurable Budgets**: `VendorLimits` enforces upper bounds on package counts,
  tree bytes, path lengths, directory depths, and execution timeouts.
- **Subprocess Confinement**: Host Cargo invocations use literal argv without
  shell execution, supervised by Sav with bounded time, memory, and output captures.
- **Minimal Metadata**: Receipts record only schema version and lockfile digest;
  host file paths, timestamps, credentials, and source inventories are excluded.

## Verification strategy

- **Unit Regressions**: Validate sparse crates.io catalogue inspection, TOML
  source-replacement generation, path normalization, and limit parsing.
- **Advisory Lock Conformance**: Verify exclusive and shared locking semantics,
  preventing concurrent writer corruption and verifying reader exclusion.
- **Metadata Classification**: Test error parsing across Cargo exit codes,
  verifying that only genuine missing-source diagnostics trigger acquisition.
- **End-to-End Offline Execution**: Verify that Galla sandboxes run offline locked
  tests (`cargo test --offline --locked`) successfully against native data roots
  prepared by Roetter.
