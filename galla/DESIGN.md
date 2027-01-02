<!-- kvist-design-version: 1 -->

# Galla Design

## Design overview

Galla enforces isolated Linux execution for approved Kvist task requests. It
operates as the execution boundary for:

- **Krona (`kvist`)**: The primary multi-tab conversational workspace TUI,
  supervising developer tasks, tests, and tool actions.
- **Bark (`kvist shell`)**: The deterministic CLI shell executing batch scripts
  and repro commands.
- **Sovra**: The decision engine subsystem scheduling paused tasks deterministically.
- **Forma**: The proposal lifecycle subsystem validating architectural changes
  in `.kvist/proposals/`.
- **Blad**: The extended polyglot terminal viewer for markdown, code (syntect),
  diffs, and tool inspection, with no vertical scrollbar.

### Unconditional Network Isolation

Galla establishes private user, network, and related namespaces, drops all
capabilities, and disables nested user namespaces for every sandbox. Before
Bubblewrap execution, inherited file descriptors are marked close-on-exec except
declared mount sources and any active session descriptors. Inside the namespace,
a pinned helper scopes pathname Unix socket resolution using Linux Landlock ABI 9
before applying the request environment or launching the payload. This ensures
local IPC remains fully functional while strictly preventing pathname socket
creation on shared or writable filesystem grants; pathname Unix socket creation
is confined exclusively to private `/tmp` and `/run` mounts.

Network isolation is unconditional: `network.mode = "deny"` with no outside
egress. The ACP session mode provides an optional run-private inference socketpair
serving `127.0.0.1:27453` inside the namespace for model inference; this channel
carries only structured inference payloads (e.g., chat completions), never
general network traffic or host command spawning.
diffs, and tool inspection, with no vertical scrollbar, rendering sandbox outputs
across Krona tabs and Bark.

- **Roles**: Enforces boundaries for `navigator` (front-end guide in Krona),
  `developer` (implementation, tests, defect repair), `architect` (interface
  validation), and `security-reviewer` (boundary qualification).

A core library validates version-one protocol types and bounds; `src/enforcement.rs`
constructs isolated Bubblewrap namespaces, applies `prlimit` resource limits
(including the optional `RLIMIT_STACK`, the `ulimit -s` equivalent, set before
the supervisor forks), and supervises processes. Standard system trees (`/usr`, `/bin`, `/sbin`) are bound
live read-only. Ordinary grant nodes are walked with `openat(O_PATH | O_DIRECTORY | O_NOFOLLOW)`
and bound from file descriptors via `--bind-fd` and `--ro-bind-fd`, consuming
descriptors before payload launch.

## Internal structure

The runner does not put a renderer inside the enforcement or relay path.
It emits native protocol frames and forwards payload streams unchanged;
the presenting host routes runner diagnostics and payload stderr to Blad
logs and renders stdout according to its known format. A raw PTY remains
owned by the invoked program.

| Path                   | Responsibility                                                                                                                                                |
| ---------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `src/protocol.rs`      | Closed, `deny_unknown_fields` version-one request, probe, and session types and bounds                                                                        |
| `src/validation.rs`    | Independent size, structural, lexical, and mediated-acquisition semantic validation with actionable errors                                                    |
| `src/origin.rs`        | Strict URL parsing and validated source-aware origin matcher for package endpoints                                                                            |
| `src/cache.rs`         | Portable export generation primitive for descriptor-relative bounded construction and atomic publication of immutable Cargo-home generations                  |
| `src/probe.rs`         | Verified capability probe testing kernel namespaces, Landlock ABI 9 socket isolation, and Bubblewrap availability                                             |
| `src/enforcement.rs`   | Bubblewrap execution, namespace boundaries, `prlimit` resource caps, Landlock socket isolation, and execution supervision                                     |
| `src/session.rs`       | Versioned session mode: bounded launch metadata on a dedicated descriptor, stdio reserved for ACP, IPC capability for inference relay, and process-group reap |
| `src/lib.rs`           | Module surface and status constants                                                                                                                           |
| `src/main.rs`          | Command boundary for probe, request, session, and exec protocol modes                                                                                         |
| `schema/*.json`        | Non-normative JSON Schema 2020-12 aids mirroring `src/protocol.rs`                                                                                            |
| `tests/conformance.rs` | Accepted shape, canonical serialization, malformed/oversized/unknown rejection, probe, and executable enforcement                                             |
| `tests/scaffold.rs`    | Structural and capability probe evidence                                                                                                                      |

### Native Cargo Data Topology

Admit documentation generation as an exact native verification command, with the
same grant and environment validator as a locked build.

`enforcement/native_cache.rs` checks scratch through its pinned descriptor and
creates private directories:

- `cargo-home`, `home`, and `target` are created under scratch with private permissions.
- Fixed sandbox-only symlinks inside `cargo-home` link `registry` to `/workspace/cargo-registry`
  and `git` to `/workspace/cargo-git`.
- For absent endpoints, empty read-only tmpfs mounts prevent undeclared acquisition data
  from landing in private administration.
- Acquisition checks `Cargo.lock` read-only and no-follow relative to the pinned
  workspace, verifying its SHA-256 matches the before identity before launching Cargo.
- Native verification additionally accepts the seven-element metadata argv:
  `[cargo, "metadata", "--offline", "--locked", "--format-version", "1", "--all-features"]`,
  resolving locked graphs offline without build-script execution.
- Named registry aliases generate deterministic `[registries.<name>].index` entries
  in private `CARGO_HOME/config.toml` via an owned Linux close-on-exec memory file
  handed to Bubblewrap via `--ro-bind-data`.

### Host Code and Ancestor Protection

Before payload launch, `enforcement/host_code.rs` retains close-on-exec `O_PATH`
guards for `/proc/self/exe`, installed replacements, and resolved host enforcers.
It inspects active executable mappings, verifies ELF binary dependencies, and rejects
writable pathname containment or direct device/inode aliases. Ancestor selector
slots along known code paths are protected through canonical parent origins and
symlink targets (up to 16,384 distinct nodes and slots).

### No-Nesting Guard

Galla reserves `/.galla-sandbox` as a read-only tmpfs marker in every execution
phase. Before probe, request, or session handling, Galla checks this marker with
`symlink_metadata`. If present, execution terminates immediately with status 3
and a clear diagnostic that nesting is invalid.

## Interactions and state

Galla operates statelessly: it parses a bounded request, executes it in a
Bubblewrap sandbox, cleans up the process tree, and exits. It integrates with
Kvist's state routing:

- **Project Scope**: When invoked by Krona, Bark, Sovra, or Forma within a project,
  execution logs and session records are stored in `<project>/.kvist/logs/`,
  `<project>/.kvist/sessions/`, and `<project>/.kvist/transcripts/`.
- **Standalone Scope**: In standalone CLI runs, logs route to `$XDG_STATE_HOME/kvist/`
  and session data to `$XDG_DATA_HOME/kvist/`.

Resolve log scope from the nearest regular `kvist.toml` or real `.kvist`
directory. Open Galla-owned directories and the log relative to directory
descriptors without following links, and mirror diagnostics only into a
regular file. Report an unavailable log once and keep ordinary diagnostics
on stderr. The isolated payload helper does not initialize a host log.

### Versioned Session Mode

Session mode (`--kvist-sandbox-session-v1`) provides interactive agent execution:

1. Launch metadata is read on `KVIST_SESSION_FD` (regular-file descriptor).
2. The payload's stdio is reserved exclusively for the Agent Client Protocol (ACP).
3. The session supervisor monitors `KVIST_SESSION_SHUTDOWN_FD` (read end of a pipe);
   data or EOF signals termination.
4. If granted an inference relay, `KVIST_SESSION_RELAY_FD` provides a connected Unix
   socketpair. The runner serves `127.0.0.1:27453` inside the sandbox's private
   network namespace, forwarding length-prefixed JSON inference requests to the
   host-side broker while blocking general network access.
5. On termination or shutdown signal, the supervisor sends `SIGTERM` followed by
   `SIGKILL` to the entire process group, ensuring clean teardown.

### Interactive Debug Commands

Debug execution (`galla <command>` or `galla exec <command>`) runs directly inside
a sandbox. When standard streams are terminals, Galla allocates a PTY slave and
invokes `/usr/bin/setsid --ctty --wait` inside the sandbox to acquire it as the
controlling terminal. The host terminal is set to raw mode while relaying input,
window-size changes (`SIGWINCH`), and job-control signals. When streams are
redirected, null payload stdin and separate bounded streams are maintained.

## Algorithms and decisions

- **Bubblewrap Argument Synthesis**: Bounded linear traversal constructs Bubblewrap
  arguments deterministically, ensuring that read-only masks always precede writable
  overlays.
- **Fail-Closed Validation**: Every request attribute is checked before resource
  allocation; any missing prerequisite or unapproved flag halts execution immediately.

## Failure and recovery

All requests either complete within bounded resources, fail validation with status 2,
or fail closed with status 3 when enforcement prerequisites are missing. Galla creates
no uncoordinated disk artifacts; native acquired dependencies remain directly in
their approved persistent roots. Process-group termination reaps all spawned children
on timeout or signal receipt.

## Security and resource design

- **No Shell Execution**: Payloads and tools are executed directly via `execve`
  with explicit argv arrays.
- **Resource Enforcement**: System call `prlimit` enforces wall time, CPU time,
  address space, maximum file count, maximum output bytes, and maximum processes
  (up to 4096 tasks and threads).
- **Socket Confinement**: Landlock ABI 9 limits Unix domain socket creation to
  sandbox `/tmp` and `/run`.
- **Workspace Vendor Masking**: Writable `/workspace` authoring requests overlay
  existing ordinary `.kvist/vendored` nodes read-only to prevent tampering with
  shared dependencies.

## Verification strategy

Constrain native quality repair in the exact Cargo command validator. For
each candidate grant derive the scratch-source path from its canonical
projection destination and require an exact match. The ordinary projected
and whole-workspace verification paths continue to reject authoring grants.
Match the all-member format, lint, and build profiles by exact argv in
the same validator. Only the formatter and Clippy fix profiles permit
candidate writes.

- **Unit and Scaffold Tests**: Validate protocol parsing, schema conformance,
  canonical serialization, and rejection of malformed or out-of-bound inputs.
- **Host Conformance Tests**: Run via `bash tools/test-galla-host.sh` on an outer
  Linux host with Bubblewrap. Tests verify real namespace boundaries, Landlock
  socket restrictions, `prlimit` enforcement, no-nesting guards, and network denial.
- **Native Cache Trials**: Validate offline locked Cargo metadata and test
  execution against cached crates without network access or host cache writes.
- **Session Mode Trials**: Verify reserved ACP stdio communication, process-group
  reaping on shutdown pipe closure, and inference IPC relay isolation.
