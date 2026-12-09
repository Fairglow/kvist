<!-- kvist-contract-version: 1 -->

# Shared Dependencies Contract

`kvist-roetter` is a Linux headless Rust library. It imports no host CLI types.
Sav's process supervisor is an explicitly declared provider (`sav/CONTRACT.md`);
the caller owns execution authority. No command is exposed as an autonomous
model tool.

The key words MUST, MUST NOT, REQUIRED, SHALL, SHALL NOT, SHOULD, SHOULD NOT,
RECOMMENDED, MAY, and OPTIONAL in this document are to be interpreted as
described in BCP 14 (RFC 2119 and RFC 8174) when, and only when, they appear in
all capitals.

## Boundary and ownership

- **Component ID:** `roetter`
- **Contract IDs:** `roetter.library/v1`
- **Owner:** standalone `kvist-roetter` crate
- **Consumers:**
  - **Krona (`kvist`)**: Primary multi-tab conversational workspace TUI.
  - **Bark (`kvist shell`)**: Deterministic CLI shell.
  - **Sovra**: Decision engine subsystem handling paused tasks, choices, and
    deterministic scheduling.
  - **Forma**: Proposal lifecycle subsystem handling architectural changes via
    `.kvist/proposals/`.
  - **Blad**: Extended polyglot terminal viewer for markdown, code (syntect),
    diffs, and tool inspection, with no vertical scrollbar.
  - **Galla**: Independent Linux sandbox enforcement boundary.

The library owns dependency catalogue inspection, native Cargo cache preparation,
offline readiness gates, and directory export primitives. It enforces boundary
invariants for the four core Kvist roles:
`navigator` (front-end guide querying dependency status in Krona), `developer`
(consuming prepared offline caches in Galla sandboxes), `architect` (auditing
dependency graph changes in Forma proposals), and `security-reviewer` (verifying
offline isolation and checksum integrity).

### Configuration and Runtime State Alignment

#### XDG 5-File Configuration Hierarchy

Dependency policies resolve through the standard 5-file hierarchy:

1. `providers.toml`: System (`/etc/kvist/providers.toml`) or user (`$XDG_CONFIG_HOME/kvist/providers.toml`).
   Providers are decoupled from projects and can be shared system-wide. Never committed.
2. `config.toml`: System (`/etc/kvist/config.toml`) or user (`$XDG_CONFIG_HOME/kvist/config.toml`).
3. `kvist.toml`: Project-root repository configuration defining vendor limits and
   dependency acquisition settings. Committed to Git.
4. `.kvist/config.toml`: Project-private developer overrides, local and gitignored.
5. `themes/`: Shared theme definitions (`themes/<name>.toml`) for Krona, Blad, and Bark.

#### Scope-Aware Runtime State Routing

Storage of cache metadata, receipts, and locks routes based on project bounds:

- **Project Scope**: When operating within an identified project root:
  - Cache receipts: `<project>/.kvist/cargo-cache.json`
  - Advisory operation locks: `<project>/.kvist/cargo-cache-operation.lock`
  - Vendored directory exports: `<project>/.kvist/vendored/`
  - Vendor operation locks: `<project>/.kvist/vendor-operation.lock`
  - Logs: `<project>/.kvist/logs/`
  - Sessions: `<project>/.kvist/sessions/`
- **Standalone Scope**: When executing outside a project root:
  - Cache roots: `$XDG_CACHE_HOME/kvist/`
  - Runtime locks and logs: `$XDG_STATE_HOME/kvist/`
  - Session metadata: `$XDG_DATA_HOME/kvist/`
    Standalone executions never create uncoordinated `.kvist/` directories in arbitrary working directories.

## Provided interfaces

### Rust API (`roetter::rust`)

#### Native Offline Cache (Default Mode)

`roetter::state_root(project: Option<&Path>) -> Result<StateScope>` selects
the Kvist-owned `cache` and `state` directories without creating them.
`Some(project)` selects `<project>/.kvist/` for both. `None` resolves separate
XDG cache and state roots, with absolute `HOME/.cache` and `HOME/.local/state`
defaults when the corresponding variable is unset or empty. An invalid
configured root fails rather than falling back to the working directory.
`roetter::cache_receipt(project)` and `roetter::cache_operation_lock(project)`
return the corresponding file paths. These selectors do not select native Cargo
material or grant filesystem access.

`rust::cache::home() -> Result<PathBuf>` selects explicit absolute `CARGO_HOME`,
otherwise absolute `HOME/.cargo`. Invalid explicit selection fails rather than
falling back. These paths are operator authority, never receipt-derived grants.

`rust::cache::view(project, home, cancellation) -> Result<CacheView>` performs
bounded, process-free, write-free, and network-free native catalogue inspection.
`CacheView` exposes `cargo_home: PathBuf`, `registry: Option<PathBuf>`,
`git: Option<PathBuf>`, `locked_sources: LockedSources`, and
`report: VendoringReport`. `LockedSources` returns only observed locked crate
directories (relative to `registry/src`) and Git revisions (relative to
`git/checkouts`), not a per-file inventory or independent filesystem authority.
Registry and Git paths are
the selected home's canonical native subdirectories. The `registry` and `git`
selectors may be symbolic links to shared native data. Returned data paths are
canonical directories suitable for no-follow mounts in Galla sandboxes.
Filesystem root, the selected Cargo home, and its ancestors are refused as data
targets. Inspection beneath a selected data root rejects links. Absent data roots
or an absent home below a safe parent are valid catalogue observations: external
entries are missing and local-only graphs require no external cache.

`rust::cache::admit(project, home, &ProvisionOptions, cancellation) -> Result<CacheView>`
is an explicitly process-authorized current readiness check: canonical catalogues
remain process-free, while otherwise unsupported source mapping uses bounded
native `metadata --offline --locked --format-version 1 --all-features`. Exact
locked source identities and manifest locations in selected native roots are
validated. It does not acquire missing sources or mint receipts; a returned
missing report is not readiness.

`rust::cache::sources(project, home, cancellation) -> Result<SourceView>` returns
safe runtime data selection without processes or writes, even with no lock.
`SourceView` contains `cargo_home`, optional `registry`/`git`, optional
`lockfile_digest`, catalogue `locked_sources`, and `admission: SourceAdmission`:

- `Catalogue(VendoringReport)`: Current canonical catalogue observation.
- `CargoOfflineRequired { recorded_lock_admission: bool }`: Requires actual
  offline Cargo resolution and never claims current presence.
- `NoLock`: Delegates runtime locking to Cargo.

`rust::cache::admit_with(project, home, cancellation, validate) -> Result<CacheView>`
provides configured admission without host fallback. The once-only callback
receives the selected home and returns actual bounded native Cargo metadata
stdout from an independently authorized private-admin invocation in Galla.
Metadata paths must use fixed `/workspace/cargo-registry/src` or
`/workspace/cargo-git/checkouts`; these are mapped only to the selected home's
corresponding native data roots. The callback executes literal offline locked
metadata argv with project policy budgets.

`rust::cache::provision_with_validation(project, home, cancellation, force, acquire, validate) -> Result<CacheView>`
supplies the configured validator to preparation. Both callback roots exist
before validation or acquisition. `validate: FnMut(&Path) -> Result<Vec<u8>>`
returns native sandbox metadata; an explicitly classified `VendoringIncomplete`
offline lookup failure permits the once-only acquire callback, after which
metadata is verified again. Warm reuse invokes neither callback. Absent required
native directories (`registry/index`, `registry/cache`, `registry/src`, `git/db`,
`git/checkouts`) establish missing external sources without a speculative failed
metadata call.

`rust::cache::classify_metadata_failure(project, failure: ProcessFailure, exit_code: Option<i32>, stderr: &[u8], cancellation) -> Error`
is the configured callback failure adapter. It applies exclusively to an
independently observed native `metadata --offline --locked --format-version 1 --all-features`
invocation. Only `ProcessFailure::Exit`, Cargo exit 101, and an anchored offline
missing registry package or exact locked Git URL/revision chain yield
`VendoringIncomplete`. Diagnostic inspection is bounded to 64 KiB.

`rust::cache::normalize_metadata_paths(project, cargo_home, stdout, cancellation) -> Result<Vec<u8>>`
normalizes only the exact private administrative Cargo home from the approved
request, mapping its `registry/src` and `git/checkouts` manifest prefixes to fixed
native sandbox endpoints. Unrelated aliases, traversal, and over-budget output fail.

`rust::cache::provision_with(project, home, cancellation, force, acquire) -> Result<CacheView>`
passes the live selected Cargo home to a once-only `FnOnce(&Path) -> Result<()>`
callback only when material is missing or incomplete. Complete warm material
bypasses it. `force` refreshes the native receipt, not otherwise complete cached
packages.

`rust::cache::populate(project, home, &ProvisionOptions, cancellation) -> Result<()>`
runs bounded literal native `cargo fetch --locked`, adding `--offline` when
selected and setting only operator-owned `CARGO_HOME`.

`rust::cache::provision(project, ProvisionOptions, cancellation) -> Result<CacheView>`
is the host-authorized native entry point for `vendored_dir: None`.

`rust::cache::acquisition_lease(home, cancellation) -> Result<AcquisitionLease>`
is an optional Linux host guard holding Cargo's retained native `.package-cache-mutate`
then `.package-cache` locks exclusively, in native order. It coordinates cooperating
native writers/GC during that interval.

Native provision holds `<project>/.kvist/cargo-cache-operation.lock` by process
advisory ownership, not file existence, and never deletes the retained lock file.
`<project>/.kvist/cargo-cache.json` contains only `schema_version` and
`lockfile_digest`.

### Explicit Directory Export

`rust::check(project, cancellation)` returns a lightweight coherent Rust
readiness report without reading application configuration or starting subprocesses.
`rust::check_catalogue(project, vendor, cancellation)` checks package and
native-metadata presence against `Cargo.lock` in a supplied view.

`rust::check_view(project, vendor, cancellation)` returns the lightweight readiness
report and optional safe source resolver for a caller-owned immutable read-only
vendor view.

`rust::read_lease(vendor, cancellation)` opens a non-link directory and holds a
shared advisory lock until its returned owner drops. Readers retain the read
owner through mount preparation and subprocess completion. Publication takes
an exclusive lock before replacement.

`rust::provision(project, options, cancellation)` performs directory host Cargo
vendoring. `rust::provision_with(project, destination, cancellation, force, populate)`
provides the same transaction to caller-owned acquisition backends; `populate`
receives the private staged vendor path and returns Cargo's source-replacement TOML.

`rust::populate(project, destination, options, cargo_home, cancellation)` exposes
the bounded Cargo-vendor process for an explicit acquisition adapter.

Common host paths are `<project>/.kvist/vendored/`, `<project>/.kvist/vendor.json`,
`<project>/.kvist/sandbox-cargo/config.toml`, and `<project>/.kvist/vendor-operation.lock`.
The receipt (`VendorManifest`) contains only `schema_version` and `lockfile_digest`.

## Required interfaces

None. Roetter inspects local filesystem caches and invokes Cargo toolchain commands without cross-component service dependencies.

## Data and schemas

- `CacheView`: Encapsulates paths to `cargo_home`, optional registry, and git cache directories.
- `VendorManifest`: JSON receipt with `schema_version` (1) and `lockfile_digest` (sha256).

## Behavioral guarantees

Inspection is bounded, deterministic, process-free, write-free, and network-free.
Catalogue presence is not content integrity, immutable readiness, or source
provenance attestation. Missing locks, malformed or unsupported metadata, unsafe
paths, lock drift, occupied operation locks, and failed processes are explicit
errors, never a successful empty registry. Readiness is bound to the locked graph.

## Errors and failure semantics

The `Error` type provides distinct domains:

- `UnsupportedCacheSource`: Returned for sources whose native identity cannot be
  established cheaply.
- `VendoringIncomplete`: The classified offline missing-source diagnostic permitting
  the once-only acquisition callback.
- `NativeCargo`: Subprocess execution failure with exit code and safe guidance.
- `Cancelled`: Cooperative operation cancellation.

Unknown exits, timeouts, I/O errors, configuration, and lock failures are never
reclassified as missing sources.

## Security and authority

Model and filesystem input is treated as untrusted. Catalogue identities,
package names and versions, metadata paths, and regular files are validated
with explicit bounds; traversal, symbolic links, and special files fail without
being followed. Filesystem root, the selected Cargo home, and its ancestors are
refused as data targets. The library does not grant host configuration or
source authority to agent execution; sandbox command authority remains strictly
with Galla.

## Compatibility and verification

Contract verification is enforced by the component's Rust test suite:

- Unit tests verify pure catalogue inspection, TOML parsing, and path normalization.
- Conformance tests verify process advisory locking, reader-writer exclusion,
  minimal receipts, and lock drift rejection.
- Offline trials verify that a prepared cache satisfies Galla sandbox execution
  under `cargo test --offline --locked`.
