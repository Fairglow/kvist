<!-- kvist-requirements-version: 1 -->

# Galla Requirements

The key words MUST, MUST NOT, REQUIRED, SHALL, SHALL NOT, SHOULD, SHOULD NOT,
RECOMMENDED, MAY, and OPTIONAL in this document are to be interpreted as
described in BCP 14 (RFC 2119 and RFC 8174) when, and only when, they appear in
all capitals.

## Purpose and scope

`galla` is the independently installed Linux sandbox enforcement component for
approved Kvist task grants. The component parses and validates the version-one
probe, request, and session contracts, implements native Cargo data-cache validation
and portable export generation primitives, and enforces approved requests through
Bubblewrap-backed Linux isolation: user, IPC, PID, UTS, cgroup, and network
namespace boundaries, Landlock ABI 9 pathname Unix socket isolation, `prlimit`
resource caps, and process supervision.

Galla serves as the authoritative operating-system enforcement boundary for:

- **Krona (`kvist`)**: The primary multi-tab conversational workspace TUI.
- **Bark (`kvist shell`)**: The deterministic CLI shell.
- **Sovra**: The decision engine subsystem handling paused tasks, choices, and
  deterministic scheduling.
- **Forma**: The proposal lifecycle subsystem handling architectural changes
  via `.kvist/proposals/`.
- **Blad**: The extended polyglot terminal viewer for markdown, code (syntect),
  diffs, and tool inspection, with no vertical scrollbar, used for inspecting
  sandbox outputs.
- **Roles**: Enforces boundaries for `navigator` (front-end guide in Krona),
  `developer` (implementation, tests, defect repair), `architect` (interface
  validation), and `security-reviewer` (boundary qualification).

Unconditional network isolation is enforced for all payload execution. Every
Galla payload has private networking with sandbox-local loopback only; no outside
egress is permitted. Model inference occurs exclusively outside Galla or through
an explicitly granted bounded inference IPC relay. Galla never falls back to
unconstrained host execution and never reports an unconstrained request as
enforced; whenever verified enforcement prerequisites are unavailable, every
request MUST fail closed.

## Stakeholders and concerns

- **Krona and Bark Integrators**: Require a standalone executable boundary that
  agrees on bounded version-one wire contracts for one-shot execution and ACP sessions.
- **Sovra and Forma Subsystems**: Require deterministic task execution and
  sandbox isolation for proposal evaluation and scheduled decision tasks.
- **Security Reviewers**: Require fail-closed isolation, Landlock socket containment,
  and proof that host credentials and network endpoints are never exposed.
- **Operators**: Require an honest distinction between verified enforcement
  capabilities and failed probes, with clear non-secret diagnostics.

## Functional requirements

### SR-REQ-OUTPUT-PRESENTATION

Galla MUST preserve machine protocol output and opaque payload streams. A
Kvist host displaying runner or payload output to an operator MUST use Blad
where it owns presentation: stderr is a log, and stdout follows the host's
known-format, JSON-as-YAML or Markdown path, including supported Mermaid.

### SR-REQ-STANDALONE-LOG-ROUTING

When no usable scoped runner log is available, Galla MUST diagnose the
logging failure on stderr without redirecting logs to the working directory,
writing to protocol stdout, or changing the execution result. Verify this
with missing and invalid standalone state configuration and an unusable log
destination, in addition to successful project and standalone routing.

### SR-REQ-NATIVE-CARGO-CACHE

The native verification profile MUST support offline locked public Rustdoc
generation without granting writes to verification inputs or enabling egress.

Protected Cargo verification MUST resolve native registry index, archives,
expanded sources, and Git data from caller-approved persistent read-only roots,
with denied networking and private writable Cargo administrative state.
Acquisition MUST use the same approved data roots read-write, persist acquired
data directly, and let Cargo acquire only missing locked dependencies. Neither
phase MUST mount an operator home, credentials from `/etc/kvist/providers.toml`
or user XDG paths, ambient Cargo/Git config, copy native data, or invent a
publication destination. Native endpoints MAY be absent for a local graph or
unavailable cache; this MUST NOT select export mode. Verification MUST reject
writable native endpoints; acquisition MUST reject read-only native endpoints.
Present native data origins MUST be ordinary directories. Private administrative
directories and sandbox-only links MUST be created only inside approved scratch
after data binds, without replacing caller-owned conflicting nodes.

### SR-REQ-NATIVE-CARGO-ADMISSION

Native source-only admission MUST be available as one exact verification
operation: `<cargo> metadata --offline --locked --format-version 1 --all-features`.
It MUST reuse native verification's read-only workspace and data grants, exact
toolchain and endpoint identities, private writable scratch administration,
closed environment, and denied network. It MUST NOT execute build scripts,
mount operator home/config/credentials, or acquire dependencies. Omitted
endpoints remain valid for local graphs. This operation MUST NOT be accepted
for portable exports, authoring, or acquisition, and MUST NOT authorize arbitrary
Cargo verbs or additional flags.

For bounded native Cargo quality repair, only the exact formatter and locked
offline Clippy fix templates MAY bind writable candidate paths. Those paths
MUST be private children of the request's scratch source, not live checkout
paths. Other native commands MUST reject these write grants.
Whole-workspace checks MUST accept exact all-member format, offline locked
Clippy, and offline locked build forms without widening the grant policy.
Whole-workspace format and Clippy fixes MUST use the same private-candidate
write restriction as component fixers.

### SR-REQ-NATIVE-REGISTRY-ALIASES

Native Cargo MUST support explicitly approved named Git-index and sparse registry
aliases without exposing operator configuration. Optional aliases MUST be bounded
to 64 entries, have unique names of 1–64 ASCII letters/digits/`-`/`_` bytes
(Cargo rejects dotted registry names), and canonical HTTPS index origins without
credentials, queries, fragments, or private/loopback origins. The built-in
`crates-io` name MUST NOT be rewritten. Each alias MUST declare `git` or `sparse`
index protocol, defaulting to sparse when omitted. Sparse origins MUST end in `/`;
Git origins need not. Generated Git index settings MUST retain the exact HTTPS
origin, while sparse settings add only Cargo's `sparse+` prefix.
Native acquisition aliases MUST exactly match every additional approved
CargoRegistry source's name and index origin. Native verification remains
network-denied. The backend MUST generate only deterministic bounded
`[registries.<name>].index` settings in private Cargo administration.

### SR-REQ-UNCONDITIONAL-NETWORK-ISOLATION

Every Galla payload MUST have private networking, including working sandbox-local
loopback and local IPC. No mode permits cross-boundary networking through TCP, UDP,
filesystem Unix sockets, or inherited descriptors. Missing kernel enforcement MUST
fail closed. Networked acquisition is an explicit host operation, not a Galla
sandbox mode.
Pathname Unix sockets MUST be restricted via Linux Landlock ABI 9 or later:
socket creation is permitted exclusively on private `/tmp` and `/run` mounts,
never on shared or writable filesystem grants, preventing host-to-sandbox socket
binding. Abstract Unix sockets and namespace-local TCP/UDP remain available.

### SR-REQ-ONE-WAY-ISOLATION

Standard system trees, including `/sbin`, `/usr/sbin`, and `/usr/local/sbin`,
MUST be read-only and usable without host modification. Namespace/capability,
network, and explicit grant enforcement remain authoritative.
`Resources.max_file_bytes` MUST be optional; absence means no payload file-size
quota. An explicit cap MUST apply to payload writes, never host files present
in writable grants. `Resources.max_stack_bytes` MUST be optional and bounded by
`MAX_STACK_BYTES`; an explicit value MUST apply as `RLIMIT_STACK` (the `ulimit -s`
equivalent) before the supervisor forks, so the rlimit is inherited by the
payload and the `RUST_MIN_STACK` compiler thread-stack remedy is effective.
Enforcement MUST NOT scan or delete operator files. Host
edits to read-only mounted material MUST be live and visible.

Source-origin protection MUST remain independent of content stability. Ordinary
grant nodes MUST be opened through no-follow, descriptor-relative traversal and
kept alive until descriptor-backed binds are consumed by Bubblewrap. Host
directory capabilities MUST NOT be passed to the payload. Writable grants MUST NOT
include the running runner inode, its installed replacement, backend, process-limit
launcher, or their resolved transitive loader/dependency closure. Direct writable
file grants MUST also be checked by pinned device/inode identity. Writable
origins MUST NOT contain selector slots along known code paths.

### SR-REQ-NO-NESTING

Every sandbox MUST contain an immutable namespace-local marker at `/.galla-sandbox`.
Request and probe invocations inside that sandbox MUST fail promptly with status 3,
empty stdout, and a diagnostic explaining that nesting is invalid. Detection MUST
survive environment clearing and precede request stdin reads. Grants MUST NOT
cover the reserved marker.

### SR-REQ-TEST-LANES

Ordinary component verification MUST run portable tests without starting a
sandbox to exercise host-native behavior. Tests requiring an outer Linux host
MUST be explicitly unrun in the ordinary suite, not reported as passing through
early returns. A dedicated host lane MUST run those assertions with real
enforcement and fail if selected without the required environment. Current-source
portable and outer-host evidence MUST be recorded separately. The outer-host lane
MUST demonstrate read and write denial through links to ungranted host paths and
denial of network ingress and egress across the sandbox boundary.

### SR-REQ-BIN-ONLY-SYSTEM

Standard system trees MUST remain readable and executable read-only, including
merged-directory aliases. Executable names MUST NOT substitute for namespace,
capability, network, or filesystem authority. Authoring PATH MAY select canonical
sandbox directories; it does not authorize host paths or effects. Explicit
authoring environment values (such as `LD_PRELOAD`, language paths, and Git
configuration paths) MAY affect the isolated payload but MUST NOT be inherited
by host runner, process-limit, or backend launchers.

### SR-REQ-PROTOCOL-BOUNDARY

The component MUST build as a Rust 2024 package, expose one `galla` executable,
and strictly parse and independently validate the bounded version-one
`kvist-sandbox-request-v1` request: exact protocol identifier and version, typed
phase (`authoring`, `verification`, or `dependency-acquisition`), bounded argument
vector, canonical absolute working directory, typed environment, network capability
(`deny` with no sources), resource limits (including optional `max_cache_bytes`,
`max_file_bytes`, and `max_stack_bytes`), approval-bound identities, typed path grants, a `system`
or `cargo` toolchain, and explicit dependency cache and scratch descriptors.
Every path field and `argv[0]` MUST be canonical (no duplicate `/` separators, no
trailing `/` except root, and no `.`/`..` components). The runner MUST reject
unknown fields, malformed digests, oversized input, out-of-bound resource limits,
and overlapping or traversal destinations.

### SR-REQ-SESSION-MODE

The runner MUST provide an explicit versioned session mode
(`--kvist-sandbox-session-v1`) alongside the one-shot v1 request. It MUST read
bounded launch metadata on a dedicated descriptor (`KVIST_SESSION_FD`) and MUST
reserve the payload's stdio for ACP communication with agent runtimes (used by
Krona, Bark, and Sav). It MUST enforce the closed version-one namespace, grant,
resource, and identity contract, plus session controls: reserved stdio, optional
inference IPC capability, and run-scoped cancellation (`KVIST_SESSION_SHUTDOWN_FD`).
The runner MUST own and reap the entire process group.

The inference relay MUST cross the boundary exclusively through the explicitly
granted IPC capability: a run-private relay on sandbox loopback (`127.0.0.1:27453`),
with no host loopback sharing, general HTTP proxy, host socket directory, or host
filesystem grant. The channel carries only inference payloads (e.g. chat
completions), never arbitrary HTTP, command spawning, or credentials.

### SR-REQ-WORKSPACE-VENDOR-MASK

For authoring requests with a writable `/workspace` grant, the runner MUST make
an existing ordinary workspace `.kvist/vendored` node readable read-only in the
sandbox. Overlaying MUST NOT change host content or permissions, hide sibling
`.kvist` files, or relax grant-overlap validation.

### SR-REQ-INTERACTIVE-EXEC

The debug command-line interface MUST support an interactive prompt, terminal
line editing, and foreground job interruption. It MUST NOT expose operator
terminal descriptors to the sandbox or broaden filesystem, network, or namespace
authority. Wall-time, process, and output limits MUST apply. Redirected commands
and protocol modes MUST retain null payload stdin and separate bounded output
streams.

## Quality requirements and constraints

- **Language and Platform**: Rust stable edition 2024 with MSRV 1.95. Linux-only
  execution.
- **Safety**: Safe Rust is preferred. Necessary unsafe blocks for Linux system
  calls (`nix`, `libc`, `rustix`) must satisfy strict safety invariants.
- **Decoupling**: The component MUST NOT import Kvist host, Krona, or Bark types.
- **Bounded Inputs**: All protocol inputs and filesystem structures are untrusted
  and bounded before parsing.
- **Minimal Dependencies**: Restricted to `nix`, `rustix`, `serde`, `serde_json`,
  `sha2`, and `hex`. No background daemons, credential stores, or shells are used.

## Acceptance and traceability

Acceptance is established by passing local test suites, independent public-contract
tests, security verification, and compliance review:

1. Protocol tests verify strict schema parsing, canonical serialization, and
   fail-closed rejection of invalid inputs.
2. Host conformance tests verify real Bubblewrap namespace creation, Landlock ABI 9
   socket isolation, resource limits, and network denial.
3. Native cache trials verify offline locked resolution without network access
   or host cache writes.
4. Session mode tests verify reserved ACP stdio, process-group reaping, and
   inference IPC containment.
