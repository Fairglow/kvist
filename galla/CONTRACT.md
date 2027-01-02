<!-- kvist-contract-version: 1 -->

# Galla Contract

**Network invariant:** all launches use a private network namespace with
sandbox-local loopback. `network.mode = "deny"` and an empty `allowed_sources`
are the only accepted network policy. The only optional session IPC grant
is the inference relay defined below; it conveys model input/output for local
or hosted inference outside Galla, never networking outside the namespace.
ACP stdio and the run-scoped shutdown pipe are not general network transports.
Galla requires Linux Landlock ABI 9 or later for pathname Unix socket
isolation. Sockets can be created on private `/tmp` and `/run` mounts, not
shared filesystem grants. Namespace-local TCP/UDP and abstract Unix sockets
remain available. If any prerequisite is unavailable, no payload runs.

The key words MUST, MUST NOT, REQUIRED, SHALL, SHALL NOT, SHOULD, SHOULD NOT,
RECOMMENDED, MAY, and OPTIONAL in this document are to be interpreted as
described in BCP 14 (RFC 2119 and RFC 8174) when, and only when, they appear in
all capitals.

## Boundary and ownership

- **Component ID:** `galla`
- **Contract IDs:** `galla.protocol/v1`, `galla.cli/v1`
- **Owner:** standalone `galla` crate
- **Consumers:**
  - **Krona (`kvist`)**: Primary multi-tab conversational workspace TUI.
  - **Bark (`kvist shell`)**: Deterministic CLI shell.
  - **Sovra**: Decision engine subsystem handling paused tasks, choices, and
    deterministic scheduling.
  - **Forma**: Proposal lifecycle subsystem handling architectural changes
    via `.kvist/proposals/`.
  - **Blad**: Extended polyglot terminal viewer for markdown, code (syntect),
    diffs, and tool inspection, with no vertical scrollbar.
  - Linux operators.

The component owns independent request validation and operating-system
enforcement. It enforces sandboxed execution for the four core Kvist roles:
`navigator` (front-end guide in Krona), `developer` (implementation and sandbox
tests), `architect` (interface analysis), and `security-reviewer` (boundary
qualification). It does not authorize grants, transition tasks, promote output,
or mint Kvist evidence.

### Configuration and Runtime State Alignment

### XDG 5-File Configuration Hierarchy

Galla enforces isolation while respecting the five-file configuration hierarchy:

1. `providers.toml`: System (`/etc/kvist/providers.toml`) or user (`$XDG_CONFIG_HOME/kvist/providers.toml`).
   Providers are decoupled from projects and can be shared system-wide. Never committed.
2. `config.toml`: System (`/etc/kvist/config.toml`) or user (`$XDG_CONFIG_HOME/kvist/config.toml`).
3. `kvist.toml`: Project-root repository configuration committed to Git.
4. `.kvist/config.toml`: Project-private developer overrides, local and gitignored.
5. `themes/`: Shared theme definitions (`themes/<name>.toml`) for Krona, Blad, and Bark.

Galla mounts only explicitly granted paths into the sandbox. Provider secrets
and ambient configuration are never exposed to sandboxed payloads.

### Scope-Aware Runtime State Routing

Galla processes log and state outputs according to scope:

- **Project Scope**: When operating within an identified project root, execution
  transcripts and logs route to `<project>/.kvist/logs/`, `<project>/.kvist/sessions/`,
  and `<project>/.kvist/transcripts/`.
- **Standalone Scope**: When executing outside a project root, runtime state routes
  to `$XDG_STATE_HOME/kvist/` (logs, locks) and `$XDG_DATA_HOME/kvist/` (sessions, transcripts).
  Arbitrary working directories never receive uncoordinated `.kvist/` trees.
  Runner logs use an absolute `XDG_STATE_HOME`, or `$HOME/.local/state` when
  `XDG_STATE_HOME` is unset, empty, or invalid and `HOME` is absolute. Neither
  root may contain parent-directory traversal. If neither root is usable or
  the scoped log cannot be opened, Galla warns on stderr and continues
  without a log; it does not change protocol stdout, request diagnostics,
  or the exit status. A symlink is not a project marker or a log destination
  within the selected scope.

## Provided interfaces

See the [Galla Rust API](../target/doc/galla/index.html) for protocol types,
validation, and embedding operations. Use validation at the request boundary;
successful parsing or validation does not attest that host isolation was enforced.

Native Cargo verification accepts the fixed `cargo fmt` and offline locked
`cargo clippy --fix` repair forms only with a projected workspace. A writable
repair grant must bind a matching path from the private `quality` tree inside
the scratch source into `/rust/project`; the verification forms do not permit
those grants. Native dependency data remains read-only.
Kvist's whole-workspace forms are `cargo fmt --all --check`,
`cargo clippy --offline --locked --workspace --all-targets -- -D warnings`,
and `cargo build --offline --locked --workspace`. `cargo fmt --all` and
the exact offline locked workspace Clippy fix form use the same private
candidate rule as component fixers.
Native verification also accepts the exact
`cargo doc --offline --locked --workspace --all-features --lib` profile, with the same
read-only verification inputs and private target.

The executable is named `galla`. It provides three protocol modes and an
exec mode:

- `--kvist-sandbox-request-v1` reads one bounded JSON request from standard
  input, strictly parses and independently validates it, and either rejects it
  with an actionable non-secret diagnostic or enforces it via Bubblewrap-backed
  Linux isolation. It never falls back to host execution and never reports an
  unconstrained request as enforced.
- `--kvist-sandbox-probe-v1` confirms production enforcement capabilities.
  When verified Bubblewrap backend, Landlock ABI 9 socket isolation, and Linux
  namespace enforcement are available, it emits a confirmed probe response object;
  otherwise it fails closed with an actionable non-secret diagnostic.
- `--kvist-sandbox-session-v1` operates the session mode for agent execution.
  It reads bounded launch metadata on a dedicated descriptor (`KVIST_SESSION_FD`)
  and reserves the payload's stdio for ACP communication with Krona, Bark, or
  Sav. It enforces the closed version-one namespace, grant, resource, and identity
  contract, plus a bounded session block: reserved stdio, an optional IPC
  capability for the inference relay, and run-scoped cancellation
  (`KVIST_SESSION_SHUTDOWN_FD`). The runner owns and reaps the entire process group.

  Session stdin must be a pipe. With an inference grant, `KVIST_SESSION_RELAY_FD`
  names one end of a connected unnamed Unix socket pair. The runner serves
  `127.0.0.1:27453` inside the session's private network namespace. The socket
  carries length-prefixed JSON requests and responses exclusively for inference,
  never arbitrary network traffic or host command spawning.

- `galla <command> <args...>` (or explicit `galla exec <command> <args...>`) runs
  that command inside the sandbox. The command resolves to a canonical absolute
  path, `/workspace` mounts the current working directory read-write, and `/usr`
  mounts the standard system tree read-only. Denied network, closed system
  toolchain, and standard resource caps are applied.
  When stdin, stdout, and stderr are terminals, debug commands run on a private
  controlling terminal via PTY with live signal propagation. When redirected,
  null payload stdin and separate bounded streams are maintained.
- Toolchain flags (`--rust <root>`, `--go <root>`, `--node <root>`, `--python <root>`)
  mount host toolchain resources read-only and mount `/home/<username>` as a
  writable tmpfs (username from host `USER`).
  - `--rust`: Mounts host Rust installation at `/rust/*`, linking into `$HOME/.rustup`
    and `$HOME/.cargo`.
  - `--go`: Mounts host Go module cache at `$HOME/go`.
  - `--node`: Mounts host npm cache at `$HOME/.npm`.
  - `--python`: Mounts host uv cache at `$HOME/.cache/uv`.

### Enforcement Status

Standard system trees, including sbin paths, are live read-only views. Host
edits are legitimate inputs; executable names do not grant host privileges.
Namespace, capability, Landlock socket isolation, and network grant enforcement
are authoritative. `Resources.max_file_bytes` is an optional positive integer;
omission means no payload file-size cap. Explicit caps restrict payload writes only.
`Resources.max_stack_bytes` is an optional positive integer bounded by
`MAX_STACK_BYTES`; an explicit value applies `RLIMIT_STACK` before the
supervisor forks, making the payload stack rlimit (and the `RUST_MIN_STACK`
remedy) effective. Omission means no explicit payload stack cap.

Granted ordinary source nodes are opened through no-follow descriptor traversal
and bound using Bubblewrap `--bind-fd` and `--ro-bind-fd`. Descriptors are consumed
before payload execution, not exposed to the child. Workspace vendor aliases
(`.kvist/vendored`) are readable but read-only. Private `/tmp` and `/run` filesystems
each enforce `max_scratch_bytes` as a bounded RAM budget.

Writable origins containing the running runner, its installed replacement, host
enforcers, resolved libraries/loaders, active executable mappings, or loader
inputs are rejected. Direct writable file grants are rejected on pinned device/inode
equality. Known code-path ancestor selector slots are protected through canonical
parent origins and symlink targets.

## Required interfaces

None. Galla interfaces directly with the Linux kernel via Bubblewrap and Landlock without cross-component service dependencies.

## Data and schemas

The canonical request and probe shapes are version 1, defined by the runner's
typed Rust parser in `src/protocol.rs`. The closed request models:

- Disjoint execution phase (`authoring`, `verification`, or `dependency-acquisition`)
- Bounded argument vector and canonical absolute working directory
- Portable environment allowlist
- Network profile (`deny` with no allowed sources)
- Bounded resource caps (wall time, output, processes, files, scratch bytes, cache bytes)
- Approval-bound identities and typed mount grants
- Toolchain (`system` or `cargo`)
- Mediated dependency cache (`native` data endpoints or export-mode whole-home endpoints)
- Scratch destination

Cargo phases enforce exact allowlisted environments, exact argv, and exact
toolchain/grant/cache topology. Source identities are derived as SHA-256 labels
over domain-separated strings:

- Registry: `kvist/cargo-registry/v1\0` + `name` + `index_origin` + `download_origin`
- Git: `kvist/cargo-git/v1\0` + `repository` + `revision`

Non-normative JSON Schemas are published in:

- `schema/kvist-sandbox-request-v1.schema.json`
- `schema/kvist-sandbox-probe-v1.schema.json`

## Behavioral guarantees

Galla's protocol frames and payload streams are native bytes, never terminal
projections. A Kvist host presenting captured output owns Blad formatting;
Galla does not format a payload's stdio or change its runner log record.

### Native Cargo Source Mode

`Cache.native: Option<NativeCache>` explicitly selects native mode:

- `Cache.registry` is exactly `/workspace/cargo-registry`.
- `Cache.git` is exactly `/workspace/cargo-git`.
- Data grants are read-only during verification and read-write only during acquisition.
- `Cache.cargo_home` and `CARGO_HOME` are exactly `scratch.destination + "/cargo-home"`.
  No whole-home endpoint or promotion is permitted; acquisition writes directly to
  approved data roots.
- Test verification is exactly `<cargo> test --offline --locked` with denied network.
- Acquisition is exactly `<cargo> fetch --locked` with an exact lockfile-before
  identity match.
- Private administrative state is created under scratch, with sandbox-only links
  to declared data destinations. Absent endpoints receive empty read-only mounts.

### Native Named Registry Aliases

`NativeCache.registries: Option<Vec<NativeRegistryAlias>>` supports up to 64
unique named registry aliases (ASCII letters/digits/`-`/`_`, excluding `crates-io`
and dotted names) with canonical HTTPS index origins. Protocol is `Git` or `Sparse`.
The backend generates deterministic `[registries.<name>].index` entries in private
`CARGO_HOME/config.toml` via an owned close-on-exec memory descriptor. Verification
remains strictly offline and network-denied.

### Native Cargo Metadata Admission

Verification with `Toolchain::Cargo` and `Cache.native` accepts the seven-element argv:
`[cargo, "metadata", "--offline", "--locked", "--format-version", "1", "--all-features"]`.
It executes offline with read-only workspace and data grants, private scratch
administration, and denied network. stdout is bounded Cargo JSON for caller
validation; build scripts are not executed.

### Bounded Package-Source Transport (Host Acquisition)

When dependency acquisition is performed by authorized host services, connection
admission, headers (16 KiB limit, 5s deadline), upstream establishment (5s deadline),
and inactivity (30s deadline) are strictly bounded. Transport failures close
streams cleanly without payload plaintext injection.

## Errors and failure semantics

Galla reserves `/.galla-sandbox` as a read-only namespace-local marker in every
execution phase. Inside a marked sandbox, all protocol modes return status 3
without reading stdin or probing Bubblewrap, emitting a diagnostic that nesting
is invalid.

A rejected or invalid invocation writes a concise non-secret diagnostic to stderr,
emits nothing on stdout, and exits nonzero:

- Parse, validation, or usage failures exit status 2.
- Valid requests with unavailable enforcement prerequisites exit status 3.
- Process-limit termination exits status 3 with `galla: process count limit exceeded`.

## Security and authority

The runner is a separate trust boundary. It validates all request input
independently and must be installed as a regular non-link file outside the
project root. It exercises process, namespace, and Landlock authority exclusively
via Bubblewrap according to validated request constraints. Host credentials,
ambient configurations, and network endpoints remain inaccessible to sandboxed
payloads.

## Compatibility and verification

- `cargo test --offline --locked -p kvist-galla` runs portable test suites.
- `bash tools/test-galla-host.sh` runs the mandatory host conformance lane on
  an outer Linux host, verifying real Bubblewrap namespace isolation, Landlock
  socket containment, resource limits, and nesting guards.
