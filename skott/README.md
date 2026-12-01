# skott

A first-class, interactive agent shell. `skott` lets you talk to an AI coding
agent in a modern terminal UI while the agent does real work, in the style of
`gemini` or GitHub `copilot`. Every tool the agent runs executes inside the
independently installed Bubblewrap sandbox, so it never asks for per-action
permission — the tools, working directory, and authority boundaries are
declared once, in configuration.

It is a standalone binary (`skott`) that is independent of the `kvist` CLI:
it is driven by its own TOML configuration and needs no Kvist project. It
shares the `sav` bounded mechanisms and the `galla` enforcement
boundary, so it can also be launched from Kvist (`kvist prompt` runs the same
shell). Its Markdown rendering is provided by the `blad` library, so the
transcript you see in skott is the same rendering `blad` uses to display
sessions afterwards.

## Prerequisites

**Building.** Rust **1.95** (MSRV) on Linux. `skott` is a workspace member, so
`cargo build -p skott` at the repository root builds it together with its
dependencies (`kvist-roetter`, `sav`, `galla`, `blad`). No other tools are needed to build or
run the test suite.

**Running.** An interactive terminal and a TOML configuration (see
[Configuration](#configuration)). At least one reachable model provider — a
`llama-server` or `Ollama` endpoint — must be configured. For sandboxed work
(the default) a verified `galla` and a Bubblewrap backend must be
installed; skott fails closed rather than falling back to host execution.
Rust builds use available native Cargo registry/Git data from explicit
`CARGO_HOME`, otherwise `HOME/.cargo`. Missing external sources must be
provisioned explicitly on the host; dependency-free Rust needs no cache data.

## Quick start

```
skott --init-config         # create a starter without overwriting existing files
skott                       # open the UI in the current directory
skott --config ./cfg.toml   # use a specific configuration
skott -m ollama "explain this repo"   # pick a model and submit a prompt
skott --list-models         # print configured models and exit
skott --setup               # shared discover/test/configure wizard; no config needed
skott --setup --registry ./providers.toml
skott --registry ./providers.toml -m local-coder
skott --vendor --cwd /path/to/project    # explicit missing-only native cache provisioning
skott --vendor --check                  # cheap catalogue or offline native source admission
skott --vendor --offline                # reuse only existing Cargo cache
skott --vendor --offline --force        # explicit cached-only reconciliation
```

Interactive execution requires a terminal; use `--headless` for unattended
native workspace execution.

## Offline dependencies

From an ordinary Rust workspace with an existing `Cargo.lock`, run
`skott --vendor`, optionally use `skott --vendor --check`, and start Skott normally.
If the lock is absent, resolve it explicitly on the host first. `--cwd`
selects the workspace; `--config` and model/run flags are deliberately
incompatible with this operation, so another project's config cannot redirect
dependency writes.

Provisioning is a human/operator host capability, **not a model tool or a
sandboxed install**. It may read host Cargo configuration and acquire the
exact locked packages. `--offline` restricts Cargo to its existing cache; it
does not promise OS network isolation of the host command. Toolchain/component
installation, lock resolution and sandbox networking are not enabled by this
command. Package-manager failure stops without automatic retries or fallback.

Skott uses the headless `kvist-roetter::rust::cache` backend. Complete
native material is reused without project vendor trees, source copies or file
inventories. Canonical `--check` is a cheap process-free catalogue observation,
not source integrity or origin attestation. Git/alternate-source mappings use
explicitly disclosed bounded host Cargo metadata (`--offline --locked`): it may
update Cargo administration or extract cached sources, but never acquires missing
dependencies, compiles, changes the project lock or mints a receipt. Source
admission failures do not gate live workspace resources or independent tools.
Your project Cargo configuration
is not overwritten and host configuration/credentials are not mounted.

Agent execution stays network-denied. Available registry and Git roots are
mounted read-only at `/rust/cargo-registry` and `/rust/cargo-git`; only sandbox
links expose them through private writable `/tmp/cargo-home` administration.
Portable directory vendoring is a separate explicitly selected shared-provider
export capability, not `skott --vendor` or the workspace default.
Cargo locks and global-cache usage writes stay in sandbox scratch. No whole
host Cargo home, credential store or configuration is exposed. Host edits remain
live, and root changes refresh on the next tool without restart or a receipt
gate. Workspace Cargo is offline but may resolve its writable lock; explicit
`--locked` remains available. Missing sources affect dependency-using commands,
not the installed compiler or independent tools. No automatic fetch or host
fallback occurs.
Availability does not guarantee that arbitrary
build scripts, system libraries, or out-of-workspace path dependencies work.
The shared backend and Skott command support **Rust first**. Other languages
still need deliberately tested offline provisioning and sandbox resource
wiring; installing their system compiler alone is not dependency support.

The prompt is editable immediately while model/toolchain discovery and context
setup run in the background. You can submit before startup finishes; prompts
wait for validated tools and model readiness. Without `--model`, Skott reuses
the default provider's already-loaded model, including llama-server router
mode. A manual model choice is never overwritten by late discovery.

Startup shows a short toolchain list, Rust selection/native-cache status, and model
context budget. Exact resource identities stay in private session logs rather
than cluttering the live transcript. **Ctrl+Q** restores the terminal first,
cancels initialization or active provider work, and then joins owned workers;
queued prompts do not start during shutdown.

## Prompt steering

When you submit a prompt while an autonomous task is already running, the
submission is treated as steering guidance for the active task rather than a
replacement task. The original objective, conversation context, completed
filesystem effects, and observed tool results are preserved. Steering is
delivered by appending a user message at the next safe interruption point:
quiet generation and retry waits are interrupted, but executing tools finish.
Provisional generations are discarded and stale tool calls receive explicit
not-executed results. Acceptance, claim and model-context delivery have distinct
statuses. Wall/token/attempt budgets are not reset. A locally submitted prompt
after completion is a new task; late remote guidance is rejected.

## Recovery and failures

Native prompts inspect answer/reasoning repetition and repeated tools, failed
observations and bounded action cycles. Long repeated passages are detected
without waiting for resource exhaustion. New pages and changed file revisions
remain usable; successful no-ops do not count as progress. Each prompt receives
at most two stall corrections, with one intervention per batch. Guidance and
compaction preserve the spent allowance, original goal and completed effects.
These are bounded heuristics, not proof of semantic progress.

Failures show a category, bounded diagnostics and a safe next step rather than
a success checkmark. Explicit limits identify the exhausted resource. When a
tool may have effects, inspect the current files/results before choosing another
action; cancellation and failed recording do not undo completed work. Restore
missing approved local tools/cache resources separately, not by silently
downloading dependencies or expanding permissions.

Sandbox preparation uses the tool's wall-time budget, capped at 120 seconds
(the default), separately from execution. It scans the complete workspace,
including hidden and generated directories, on every call. A timeout names its
effective budget, active stage and total/stage elapsed time; it means the tool
did not execute, not that Git failed or the process ran out of memory.
For unusually large or slow workspaces, select a narrower `--cwd`. Opt-in
`SKOTT_LOG=skott::sandbox=debug` diagnostics report scan counts and preparation
durations without logging command text or output. Cancellation remains available
during preparation; no safety check is bypassed to make a timeout disappear.

For deliberately repetitive native output, use
`--disable-generation-loop-detection`. This explicit exception leaves tool
protection, budgets and sandbox authority intact. External agents own opaque
loops: native detection/steering are unsupported and possibly effectful
invocations are never automatically restarted.

## Headless mode

`skott --headless "..."` runs one prompt without a terminal and requires
durable logging. `--json` emits version-one NDJSON rather than only the final
answer. Native, [hosted](CONTRACT.md#hosted-provider-relay) and [named ACP profiles](CONTRACT.md#named-acp-launcher-profiles)
use the same `--model` and `--cwd`. In both UI and headless modes, effects run
in Galla unless you explicitly add `--allow-host-execution` (full host
privileges). Galla denies outside networking; an ACP profile can opt into a
fixed local or hosted inference relay carrying model input/output, not
general network access. Neither execution scope has a default turn cap;
`--max-results N` optionally ends the invocation after N completed answers.
`kvist prompt` uses the headless path when no terminal is attached.

Headless model selection is deterministic: use `--model`, a sole ACP profile
when no native models exist, a sole default-provider model, or that provider's
configured default. It never switches to whichever model happens to be loaded.

## Live inspection and optional controls

Native prompts print their private `*.events.jsonl` path. Protected
`kvist task run` attempts publish the same journal protocol:

```bash
skott --attach /path/to/run.events.jsonl
skott --attach /path/to/run.events.jsonl --follow  # plain-output follow
```

Attachment loads no providers or tools. At a terminal it opens a scrolling
viewer; otherwise it prints a bounded snapshot. EOF without `run_end` is
incomplete. `q`, Esc or Ctrl+C detaches the viewer without cancelling its owner.
These diagnostic records are not canonical Kvist evidence.

Start native execution with `--allow-control` to enable a private local socket.
For protected tasks use `kvist task run . TASK_ID --allow-control`. Its path is
reported only to the operator, never the model or durable journal:

```bash
skott --attach /path/to/run.events.jsonl --control /private/path/control.sock
skott --attach /path/to/run.events.jsonl --control /private/path/control.sock --guide "Preserve the public API"
skott --attach /path/to/run.events.jsonl --control /private/path/control.sock --cancel-run
```

With a capability, viewer `c` requests cancellation and `g` opens a guidance
composer (Enter queues, Esc discards). Queued does not mean delivered.
Cancellation does not undo effects; controls never grant new tools or
permissions. Skott IPC controls require private logs outside the workspace and
are incompatible with unconfined host execution.

## External coding agents

Shared external profiles are listed by `--list-models`. The same ID selects
the same provider and model in either effect scope:

```bash
skott --model gpt-6.2-sol --cwd "$(mktemp -d)"
skott --model gpt-6.2-sol --allow-host-execution
skott --model gpt-6.2-sol --allow-host-execution --acp
```

The first command requires a pinned effect runtime and a provider-owned
inference service. The [Rust relay](CONTRACT.md#hosted-provider-relay) starts
automatically; only the provider signs in or contacts GitHub. No editor,
password manager integration or local model server is required. **No live
Copilot subscription connector is shipped yet**: without a compatible
provider socket this command fails.

On the host, shared Copilot and Gemini profiles default to prompt mode.
Each submission starts a fresh CLI process using the provider's existing
sign-in, without Galla or the relay. Copilot gets workspace file edits and
specific Cargo commands (`build`, `check`, `clippy`, `fmt`, and `test`),
not blanket approval. Gemini uses its `auto_edit` policy.
These are CLI permission rules, not host isolation; use a trusted workspace.
The prompt is visible to local process inspection as an argument.

Use `--acp` to opt back into ACP on the host. Both transports support the
editor and `--headless`. Named ACP profiles remain ACP. A failure never
switches transport, model, or scope. If an agent requests additional permission over ACP,
Skott denies the request without automatically replaying the prompt. The
transcript and private run journal show the reason and the type of operation
reported by the agent, without raw request payloads. A finished turn does not
mean a denied operation succeeded. In particular, Copilot can report
`Operation cancelled by user` after Skott rejects a permission request, even
when the operator did not cancel. Skott reports this as an incomplete turn.

For interactive **host** work that needs permission prompts, run
`copilot --model gpt-6.2-sol --mode interactive` in the workspace. Copilot owns the
terminal, permissions, session history, and sign-in; there is no Skott
journal or Galla confinement. The Connectors sign-in warning is only about
Connectors, not ordinary model access. Use Copilot's own sign-in only if the
feature you need actually requires it. Skott never switches to this path on
failure or replays a possibly effectful prompt.

Opaque CLIs without session/relay support remain terminal-only
and require explicit host execution; they are not substitutes for ACP.

## Configuration

Configuration is TOML. See [config.example.toml](./config.example.toml) for a
complete, commented example. Key points:

- `schema_version` must be `1`.
- Prefer `[registry] profiles = ["NAME"]` to reference Sav profiles without
  copying facts. Optional `path = "providers.toml"` is relative to this config;
  `--registry PATH` takes precedence. With no explicit path, project
  `.kvist/providers.toml` overrides the user Sav registry. Registry loading is
  filesystem-only; discovery/qualification happens only during explicit setup
  or execution startup. Native and external-agent backends remain distinct.
  Optional `default_model = "NAME"` binds the local fallback to one retained
  native shared profile of `default_provider`, without copying its backend.
- Explicit `models` overrides declare a local provider (`llama-server` or
  `ollama`), base URL, provider model name, and a per-turn deadline. Serving
  context is discovered for the selected model, not assumed to be 8192 tokens.
  Set per-model `context_limit` as a fallback when the server cannot report its actual window
  (including an unloaded Ollama model). `response_reserve` controls the initial
  generation budget; by default it is up to 8192 tokens or a quarter of a small
  window. CLI budget overrides take precedence.
- `sandbox.runner` and `sandbox.backend` point at the `galla`
  executable and the Bubblewrap backend; they default to resolved system paths.
- `tool_policy` exposes the shell denylist and the sandbox write root; the safe
  minimum denylist is always enforced.
- `[tool_profiles]` advertises language tool-chains only against what reaches the
  sandbox: each profile (`python`, `rust`, `javascript`, `go`, `c`) is `on`,
  `auto`, or `off`. `auto` advertises when the interpreter is available; `on`
  fails startup if it is not; `off` never advertises. The `Generic` base is
  always present.

### Using Skott outside Kvist

No Kvist project artifacts are required. Configuration discovery checks
`./skott.toml`, then `$XDG_CONFIG_HOME/skott/config.toml` (default
`$HOME/.config/skott/config.toml`), then system XDG locations. It does not search
ancestor directories. `--config PATH` overrides discovery; `--cwd DIR` selects
the execution workspace, not the configuration search directory.

If no configuration exists:

```bash
skott --init-config
skott --setup
```

Initialization is offline and creates only a private, no-clobber starter.
Setup is a separate, explicit discovery/qualification operation. Set the
starter's `default_provider` to match your configured native profiles, or edit
its commented `[[models]]` example. No model is invented by initialization.
Use `--init-config --config PATH` for another destination; its parent directory
must already exist. Initialization with `--cwd DIR` creates `DIR/skott.toml`
unless an explicit `--config` destination is given.

For quick reuse of an existing native profile, no full-config import is needed:

```bash
cd /path/to/another/project
skott --init-config --model qwen38-27b-q4-turbo \
  --registry /opt/proj/kvist/.kvist/providers.toml
skott
```

This writes only a reference to the selected profile, its absolute registry
source, and a matching fallback/provider selection. It copies no workspace,
sandbox or tool-policy settings, and does not modify the source registry.
Registry edits take effect on the next configuration load; moving/removing
that registry breaks the reference. For project-independent reuse, prefer
`skott --setup`'s user Sav registry at
`$XDG_CONFIG_HOME/sav/registry.toml` (default
`$HOME/.config/sav/registry.toml`), then
`skott --init-config --model NAME`. You can also create a user-wide Skott config
with `--config` at the discovery location above; omit `working_directory` so it
follows each launch directory. Project-local configs still take precedence.

**Reusing a whole config is allowed, but reuses all its settings.** In
particular, `/opt/proj/kvist/skott.toml` pins
`working_directory = "/opt/proj/kvist"`: launching it elsewhere still gives
the agent that workspace unless you pass `--cwd /path/to/another/project`.
Its registry path and custom themes resolve relative to the config file, not
the new workspace; configured runner/backend paths and tool policy also remain
in force. The config file's directory is not automatically writable, but an
explicitly configured workspace is. Prefer the selected-profile reference
above rather than copying another project's whole execution configuration.

Inside the sandbox the selected workspace appears at `/workspace`, regardless
of its host location. The whole selected directory is writable; Skott does not
apply Kvist task-level protected-path authority. Rust projects additionally
need available host native dependency-cache data; referencing provider profiles
does not provision them or authorize dependency downloads.

## Theming

The terminal UI is themed by a single colour table (`tui::theme`): a `Theme`
supplies every surface the shell draws — panels, edges, notes, stats,
scrollbar, menus, and the Markdown style table (headings, inline code, code
blocks, tables).

Themes are **plain TOML files, not compiled into the binary**, so you can add
or edit one without rebuilding. Two built-ins ship, embedded as a fallback:

- **`dark`** (default): black panels with the standard terminal background for
  all output, a muted warm-gray tint for reasoning, and a dark patch under
  highlighted code.
- **`light`**: white panels with the same structural cues recoloured for a
  light terminal, keeping the same contrast structure.

Drop a `themes/` directory next to your `config.toml` to customize: a file
named `dark.toml` or `light.toml` there overrides the matching built-in, and
any other `<name>.toml` adds a new theme, selectable without a rebuild. See
`skott/themes/dark.toml` and `light.toml` for the full, documented
schema — every item lists an explicit colour, and surfaces that paint their
own background (panel, reasoning, scrollbar, menu, code blocks) require one.
Colours may be written as a named colour or numeric RGB interchangeably
(e.g. `"midnightblue"`, `"#1a1b26"`, `"rgb(26, 27, 38)"`), parsed against the
full CSS Color Module Level 4 palette via the `csscolorparser` crate — never
an invented or terminal-palette-dependent list.

Select a theme in the configuration with `theme = "dark"`, `theme = "light"`,
or the name of any file found in your `themes/` directory (unknown names fail
at load with the accepted list). The `--theme` flag overrides the
configuration for one run, the menu's **Theme** item opens a picker listing
every discovered theme, and **Ctrl+S** cycles through all of them live:
existing transcript rows are restyled in place while text and Markdown
highlighting are left untouched. Theme files are re-read from disk when a
theme is selected (the picker re-scans the `themes/` directory when it
opens), so editing a file — or dropping in a new one — applies immediately
with no restart.

Layout cues are theme-independent and keep content scannable: the transcript
and prompt panels carry a single top edge (no side or bottom borders), the
transcript always shows an adaptive right-edge scrollbar whose thumb encodes
the current window into the full transcript, model reasoning renders as
Markdown like the answer — lists, tables, and code fences keep their
structure — and is set apart by a left edge (`▌`/`│`) plus its tint, and
highlighted code keeps its indentation plus the theme's code patch. The
echoed prompt is distinct by its bold prompt foreground alone.

## Session history

Open **Esc -> Session history** and select a session for read-only replay.
**Ctrl+Home / Ctrl+End** jump to the beginning / end; arrows, PageUp/PageDown
and the mouse wheel scroll, and **Esc** returns to the history list. Replay
uses the transcript's themed adaptive scrollbar, with its own reserved column
so wrapped text remains reachable. These boundary keys also work in the live
transcript: Ctrl+Home stops auto-follow, and Ctrl+End resumes it.

History currently displays bounded diagnostic `.log` text, not a structured
Markdown conversation or an executable checkpoint. Files above 5 MiB are not
listed, and individual recorded text items may be truncated at 64 KiB.
The [Markdown transcript proposal](../docs/proposals/agent-runner-markdown-transcripts.md)
describes shared rendering, folding, full re-theming and safe continuation;
those capabilities are proposed, not implemented.

Both sandboxed and explicitly unconfined agents are instructed that results
may use Markdown, including tables, lists, links, references and language-tagged
code fences. Live rendering already supports many CommonMark/GFM constructs;
this is not a claim of complete GitHub Markdown or every extension.

## Tools

The agent is offered a small, robust tool set that maps to sandbox-executed
commands: `shell`, `read_file`, `write_file`, `list_dir`, `find_files`,
`search_files`, and `edit_file`. Writes are confined
to the working directory (the sandbox write root); reading is lenient within the
sandbox view. The shell enforces a safe-by-default denylist over destructive
commands, and advertises only the language tool-chains (`python`, `rust`,
`javascript`, `go`, `c`) that actually reach the sandbox.

Reads use **byte offsets**, not line numbers: pass the returned `next_offset`
to continue. Omitting `offset` deliberately rereads page zero. Search accepts
one regular file or a directory and an optional literal `file_pattern`.
Search/discovery skip generated trees by default; `include_generated=true`
opts in, and coverage fields report skipped/excluded material. Binary process
output is represented by its size and digest rather than injected as escaped
executable bytes into the next prompt.

Compaction begins near 75% of the selected window and retains history according
to available capacity, preserving outstanding user goals and complete tool
groups. A length-limited generation can be regenerated with a larger bound
before any tools execute. Attempts share the prompt's time/token limits; a
truncated proposal or unknown-effect tool call is never replayed.
Summaries are bounded and lossy; older file references may be dropped when
fitting them to the available context. Context estimates are heuristic rather
than a guarantee of exact provider-token accounting. Both Skott views prefer
provider usage and decode timings and mark estimated context with `~`. Context
rejection starts a fresh conversation for the same task, with links between
recorded sessions and bounded observations for the agent. It does not issue
another copy of prior tool calls or reset the task budget. A fresh context
that still cannot fit the task is reported as a blocker.

For Rust, startup resolves an already installed standard rustup toolchain from
the workspace's `rust-toolchain.toml`/`rust-toolchain` pin or the user's default.
The concrete installation and trusted Cargo wrappers are mounted read-only,
without mounting the home directory, rustup configuration or Cargo credentials.
Only native registry/Git data roots are granted read-only; Cargo administration
stays private. Missing tools/components must be provisioned separately.
Normal PATH Cargo forces `--offline`, not `--locked`, and uses native cache
sources without package copies or a vendor receipt prerequisite.
Explicit alternate Cargo paths are not rewritten, and the standalone workspace
remains writable. Pin and native cache root changes refresh at subsequent tools;
host source edits are live. Missing sources require explicit host provisioning,
never automatic acquisition or a session restart.

## Authority and safety

- No per-action prompts: authority is established once in configuration.
- Fail closed: a missing or unverified sandbox runner never triggers host
  execution.
- Unsafe Rust is permitted only where necessary and minimally scoped, with
  documented invariants, targeted verification, and independent review. The
  runtime's two signal-handler installation calls use unsafe; this is not a
  promise that every component is unsafe-free.
- The Authoring phase denies network; package managers are present for offline
  and local use. Networked acquisition is a planned, separate phase.

## Development

```
cargo build -p skott
cargo test -p skott
cargo clippy -p skott --all-targets
```

`skott` renders Markdown through the `blad` library: `blad` is the single
source of truth for Markdown parsing and rendering, and skott converts blad's
ANSI output to ratatui-compatible styled lines for the TUI. See
[`blad/README.md`](../blad/README.md) for the renderer itself.

The component follows the Kvist five-artifact model: [REQUIREMENTS.md](./REQUIREMENTS.md),
[CONTRACT.md](./CONTRACT.md), [DESIGN.md](./DESIGN.md), and [TODOS.yaml](./TODOS.yaml).
