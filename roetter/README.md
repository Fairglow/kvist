# roetter — shared locked Rust dependency acquisition and offline readiness

`roetter` (`kvist-roetter`) is the shared, headless Rust library that provides
reusable dependency catalogue inspection, native Cargo cache preparation, offline
readiness gates, and directory export primitives. It ensures all execution contexts
in Kvist resolve dependencies offline and deterministically without duplicate
authority.

`roetter` is a library crate consumed by:
- **Krona (`kvist`)**: The primary multi-tab conversational workspace TUI,
  checking dependency readiness before dispatching tasks to developer agents.
- **Bark (`kvist shell`)**: The deterministic CLI shell, running explicit
  dependency verification and acquisition commands (`kvist deps check`, `kvist deps fetch`).
- **Sovra**: The decision engine subsystem handling paused tasks (`awaiting-decision`),
  evaluating dependency acquisition choices, and presenting action descriptors
  to Krona and Bark.
- **Forma**: The proposal lifecycle subsystem handling architectural changes via
  `.kvist/proposals/`, auditing locked dependency graph changes.
- **Blad**: The extended polyglot terminal viewer for markdown, code (syntect),
  diffs, and tool inspection, with no vertical scrollbar. Blad formats dependency
  reports, lockfile diffs, and catalogue views across Krona tabs and Bark.
- **Galla**: Mounts prepared native cache data roots (`/workspace/cargo-registry`,
  `/workspace/cargo-git`) into Linux sandboxes for offline locked verification
  (`cargo test --offline --locked`, `cargo metadata --offline --locked`).
- **Roles**: Serves `navigator` (front-end guide in Krona querying dependency readiness),
  `developer` (consuming prepared offline caches in Galla sandboxes), `architect`
  (evaluating dependency additions in proposals), and `security-reviewer` (auditing
  offline invariants and checksum integrity).

## Architecture and Integration

### XDG 5-File Configuration Hierarchy

Dependency policy resolves through Kvist's standard configuration hierarchy:
1. `providers.toml`: System (`/etc/kvist/providers.toml`) or user (`$XDG_CONFIG_HOME/kvist/providers.toml`).
   Providers are decoupled from projects and can be shared system-wide. Never committed.
2. `config.toml`: System (`/etc/kvist/config.toml`) or user (`$XDG_CONFIG_HOME/kvist/config.toml`).
3. `kvist.toml`: Project-root repository configuration defining vendor limits and
   dependency acquisition policies. Committed to Git.
4. `.kvist/config.toml`: Project-private developer overrides, local and gitignored.
5. `themes/`: Shared theme definitions (`themes/<name>.toml`) for Krona, Blad, and Bark.

### Scope-Aware Runtime State Routing

Dependency caching and state tracking follow scope-aware routing:
- **Project Scope**: When operating within an identified project root:
  - Cache receipts: `<project>/.kvist/cargo-cache.json`
  - Advisory locks: `<project>/.kvist/cargo-cache-operation.lock`
  - Vendored directory exports: `<project>/.kvist/vendored/`
  - Logs: `<project>/.kvist/logs/`
  - Sessions: `<project>/.kvist/sessions/`
- **Standalone Scope**: When executing outside a project root:
  - Cache roots: `$XDG_CACHE_HOME/kvist/`
  - Runtime locks and logs: `$XDG_STATE_HOME/kvist/`
  - Session metadata: `$XDG_DATA_HOME/kvist/`
  Standalone runs never create uncoordinated `.kvist/` directories in arbitrary paths.

## Core Capabilities

### Native Cargo Cache Mode (Default)

The default offline preparation mode (`rust::cache`) reuses the operator-selected
native Cargo home's registry index, archives, expanded sources, and Git data:
- **Process-Free Inspection**: `rust::cache::view` inspects canonical crates.io
  sparse namespaces, validates locked checksums, and verifies archive presence
  without executing subprocesses, walking file trees, or performing network I/O.
- **Configured Admission**: `rust::cache::admit_with` verifies locked sources
  via literal offline metadata (`cargo metadata --offline --locked --format-version 1 --all-features`)
  in an authorized sandbox, mapping fixed endpoints (`/workspace/cargo-registry/src`,
  `/workspace/cargo-git/checkouts`) back to host roots.
- **Missing-Only Acquisition**: When dependencies are missing, acquisition runs at
  most once via literal `cargo fetch --locked` under a process advisory lock
  (`.kvist/cargo-cache-operation.lock`), retaining acquired material on failure.
- **Minimal Receipts**: Persists an atomic schema-version and lockfile-digest
  receipt (`.kvist/cargo-cache.json`) without recording producer paths, credentials,
  or host inventories.

### Explicit Directory Export Mode

For environments requiring a standalone vendored source tree:
- **Atomic Publication**: `rust::provision` stages candidate material in private
  scratch, validates the locked graph, verifies the lockfile digest, and publishes
  atomically to `.kvist/vendored/`.
- **Advisory Locking**: Readers acquire shared advisory locks (`rust::read_lease`)
  preventing concurrent writers from modifying the tree during active tool execution.
- **Source Replacement Config**: Generates safe, minimal `[source]` replacement
  tables (`.kvist/sandbox-cargo/config.toml`) retargeted to sandbox paths.

## Building and Testing

`roetter` is a Rust 2024 package with MSRV Rust **1.95**:

```bash
# Build the library
cargo build -p kvist-roetter

# Run tests
cargo test -p kvist-roetter
```

All inspection, parsing, and offline validation tests run hermetically without
requiring external network access.

## Documentation

- [Requirements](REQUIREMENTS.md) — functional requirements and BCP 14 specifications
- [Contract](CONTRACT.md) — public Rust API and behavioral invariants
- [Design](DESIGN.md) — internal module architecture and algorithms
