# galla — the independent Linux enforcement boundary

`galla` is the independently installed Linux sandbox enforcement component for
approved Kvist task grants. It strictly parses and validates version-one probe
and request contracts, implements native Cargo data-cache validation and
export generation primitives, and enforces approved requests through
Bubblewrap-backed Linux isolation: user, IPC, PID, UTS, cgroup, and network
namespace boundaries, Landlock ABI 9 pathname Unix socket isolation, `prlimit`
resource caps, and process supervision.

`galla` owns independent request validation and operating-system enforcement.
It does not authorize grants, transition tasks, promote output, or mint Kvist
evidence. It never falls back to unconstrained host execution and never reports
an unconstrained request as enforced; whenever verified enforcement
prerequisites are unavailable, every otherwise valid request fails closed.

`galla` is a standalone binary (`galla`) that operates independently of the
host CLI. It serves as the authoritative execution boundary across Kvist:

- **Krona (`kvist`)**: The primary multi-tab conversational workspace TUI,
  executing developer tasks and agent tools within sandboxes.
- **Bark (`kvist shell`)**: The deterministic CLI shell, running batch scripts,
  repro commands, and direct tool invocations.
- **Sovra**: The decision engine subsystem handling paused tasks, choices, and
  deterministic scheduling of sandboxed runs.
- **Forma**: The proposal lifecycle subsystem handling architectural changes
  via `.kvist/proposals/`, executing validation checks in sandboxes.
- **Blad**: The extended polyglot terminal viewer for markdown, code (syntect),
  diffs, and tool inspection, with no vertical scrollbar. Blad renders sandbox
  logs, tool executions, and diffs across Krona tabs and Bark.
- **Roles**: Enforces scoped execution for `developer` (implementation, tests,
  defect repairs), `architect` (interface validation), `security-reviewer`
  (boundary auditing), guided by `navigator` in Krona.

## Configuration and Runtime State

### XDG 5-File Configuration Hierarchy

Configuration resolves through a deterministic five-file hierarchy:

1. `providers.toml`: System (`/etc/kvist/providers.toml`) or user (`$XDG_CONFIG_HOME/kvist/providers.toml`).
   Providers are decoupled from projects and can be shared system-wide. Never committed.
2. `config.toml`: System (`/etc/kvist/config.toml`) or user (`$XDG_CONFIG_HOME/kvist/config.toml`).
3. `kvist.toml`: Project-root repository configuration committed to version control.
4. `.kvist/config.toml`: Project-private developer overrides, local and gitignored.
5. `themes/`: Shared theme definitions (`themes/<name>.toml`) for Krona, Blad, and Bark.

Galla sandboxes isolate `/workspace` and standard system trees (`/usr`), preventing
unauthorized exposure of host credentials, ambient configuration, or operator files.

### Scope-Aware Runtime State Routing

All execution logs, transcripts, and session descriptors follow scope-aware routing:

- **Project Scope**: When executing within a project root, runtime state routes to
  `<project>/.kvist/logs/`, `<project>/.kvist/sessions/`, and `<project>/.kvist/transcripts/`.
- **Standalone Scope**: When executing outside a project root, state routes to
  `$XDG_STATE_HOME/kvist/` (logs, locks) and `$XDG_DATA_HOME/kvist/` (sessions, transcripts).

## Cargo Source Modes

Native cached data is the default protected Cargo mode. A present `cache.native`
selects it explicitly:

- Registry index, archives and expanded sources bind read-only at
  `/workspace/cargo-registry`; Git data binds read-only at `/workspace/cargo-git`.
  Acquisition writes directly to approved persistent roots; it does not publish
  a separate copy.
- `CARGO_HOME` is exactly `scratch.destination + "/cargo-home"`, with private
  writable namespace-local administration and sandbox-only links to declared
  data mounts. Absent endpoints receive empty read-only data mounts.
- Test verification is exactly `<cargo> test --offline --locked`, with denied
  network. Acquisition is exactly `<cargo> fetch --locked`, with approved
  package sources and an exact lockfile-before precondition.
- No operator Cargo home, credentials, ambient configuration, or cache copying
  is permitted. Native writer/GC coordination is the shared provider's responsibility.

Portable vendor/export mode is selected when `cache.native` is absent/null and
explicit whole-home endpoints are provided. Verification uses an approved
read-only Cargo home plus fixed Registry `/workspace/vendored` and CargoConfig
`/workspace/.cargo` grants. Acquisition uses a separate writable attempt Cargo
home.

Native source-only admission permits exactly
`<cargo> metadata --offline --locked --format-version 1 --all-features` in the
verification phase with native read-only grants, private admin, and denied
network. It resolves metadata without executing build scripts; stdout is bounded
Cargo JSON for caller validation.

Named registries use native `registries` descriptors
`[{ "name": "alt", "index_origin": "https://registry.example/index/", "protocol": "sparse" }]`.
Protocol is `"git"` or `"sparse"` (defaulting to sparse). Sparse requires a trailing slash
and adds Cargo's `sparse+` prefix; Git preserves the exact HTTPS URL. Galla generates
bounded named registry index entries in private read-only Cargo config without loading
operator configuration. Verification remains offline and network-denied.

## Building

`galla` is a Rust 2024 package with MSRV Rust **1.95**. It builds a library
crate (`galla`) and the `galla` executable:

```bash
# Build the runner
cargo build -p kvist-galla

# Release build
cargo build --release -p kvist-galla

# Run the test suite
cargo test -p kvist-galla
```

The enforcement path requires a verified Bubblewrap executable and Linux namespace
support at run time; the probe reports availability honestly and fails closed
when prerequisites are absent.

## Running `galla`

`galla` accepts one of the protocol modes, or a command line to run inside the
sandbox:

```bash
# Confirm production enforcement capabilities (verified Bubblewrap backend and
# namespace enforcement). Emits a confirmed probe response, or fails closed.
galla --kvist-sandbox-probe-v1

# Read one bounded JSON request from standard input, validate it, and enforce
# it via Bubblewrap-backed Linux isolation.
galla --kvist-sandbox-request-v1

# Launch versioned session mode for agent execution with reserved ACP stdio
# and an optional inference relay IPC channel.
galla --kvist-sandbox-session-v1

# Run a command line inside the sandbox. The current working directory is
# mounted read-write at /workspace and the standard system tree read-only at
# /usr; nothing else is mounted. The explicit `exec` keyword is equivalent.
galla /usr/bin/bash
galla bash -c 'echo hello'
galla exec /usr/bin/ls -la

# Run a Rust command with host Rust installation mounted read-only at /rust/*
# destinations. A writable tmpfs is mounted at /home/<username> with toolchain
# bridges configured in $HOME/.rustup and $HOME/.cargo.
galla --rust /rust cargo build
galla --rust /rust rustc --version
galla exec --rust /rust cargo test --offline

# Run Go, Node, or Python commands with host caches mounted read-only at their
# standard $HOME-relative locations ($HOME/go, $HOME/.npm, $HOME/.cache/uv).
galla --go /root/go go build
galla --node /root/.npm npm install --offline
galla --python /root/.cache/uv uv build

# Combine toolchains in a single shared user home directory tmpfs:
galla --rust /rust --go /root/go bash
```

Nested Galla invocations are rejected with status 3 and a clear diagnostic before
waiting for request input. Detection uses the immutable namespace-local marker
`/.galla-sandbox`.

## Documentation

- [Requirements](REQUIREMENTS.md) — functional and non-functional requirements
- [Contract](CONTRACT.md) — protocol and enforcement semantics
- [Design](DESIGN.md) — internal structure and enforcement path
