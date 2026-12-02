# maerg — the `kvist` CLI and workflow engine

`maerg` is the root component of Kvist. It builds the `kvist` executable — the
command-line interface and headless workflow engine that is the primary way to
drive the project. It owns project initialization, component-document
validation, bounded discovery, project status, durable task queues, the task
lifecycle, Kvist-specific role and policy selection, sandbox integration,
context selection, import/conversion, and durable execution evidence.

`maerg` owns the project and component artifacts and the CLI dispatch. It does
not own model-provider wire protocols, generic command supervision, or reusable
provider profiles — those belong to the `sav` component, which `maerg` consumes
as a Rust library. It speaks to the `galla` enforcement boundary only through
the versioned sandbox protocol; it never imports `galla` types and never
executes an agent or verification command directly.

This README documents the `kvist` command-line surface, its configuration,
sandboxed task execution, and the artifact and queue formats it manages. The
authoritative command design lives in
[`docs/command-set.md`](../docs/command-set.md); the component's intent and
realization are in [`REQUIREMENTS.md`](REQUIREMENTS.md),
[`CONTRACT.md`](CONTRACT.md), and [`DESIGN.md`](DESIGN.md).

## Building

`maerg` is a Rust 2024 package with MSRV Rust **1.95**. The package name is
`kvist`, and it builds the `kvist` binary:

```bash
# Build the CLI
cargo build -p kvist

# Release build
cargo build --release -p kvist

# Run the test suite
cargo test -p kvist
```

The package is the workspace default member, so a plain `cargo build` at the
repository root builds `kvist`. No external services are required to build or
test the read-only workflow commands; the supervised `task run` and `prompt`
paths additionally require a separately installed `galla` and a
Bubblewrap backend (see the sandboxed task execution section below).

## Running

`kvist` resolves its context from the working directory: the project root is
found by walking upward to the nearest `kvist.toml` (like `git`), and component
commands act on the component containing the current directory unless a
`COMPONENT_DIR` argument is given. Bare `kvist` opens the Markdown workspace
at the resolved project (or current directory before initialization).
With redirected input/output it prints a finite project overview or guided
help outside a project.

```bash
kvist init                 # create the root artifacts in the current directory
kvist                      # Markdown TUI, with command input and tab-completion
kvist status               # "where do I stand?" — states, progress, next action
kvist tree                 # render the component hierarchy
kvist doctor               # read-only inspection and recovery guidance
kvist component new <dir>  # create REQUIREMENTS/CONTRACT/DESIGN templates
kvist task next            # select the first ready task
kvist prompt "..."         # run a prompt in the skott shell
kvist help                 # guided tour and topics
```

The complete, authoritative command set is documented in
[`docs/command-set.md`](../docs/command-set.md).

### Markdown workspace

The transcript renders command, agent and tool Markdown through Blad, including
decoded JSON `report` bodies, tables, highlighted code and Blad's supported math
and diagrams. The input footer retains the CLI grammar and dynamic Tab
completion. Use `cd COMPONENT` or F2 to focus a component; its argument is
inserted into the editable command rather than hidden from you.

Esc or F2 opens the workspace menu; F1 opens shortcut help. Esc first dismisses
completion, otherwise goes back one level, restoring the parent selection/filter
and command draft. Pickers highlight and independently mark `[current]` values.
PageUp/PageDown and the mouse wheel browse history; Ctrl+Home reaches the oldest
page and Ctrl+End resumes following. The scrollbar navigates all pages.
Ctrl+C cancels the owned command, preserving observed effects for normal
review/recovery. Ctrl+D with empty input sends EOF to a command (exits when idle);
Ctrl+Q and the Quit menu item share idle exit and active-work cancellation
confirmation/reaping. During commands, input answers
stdin and is masked, never retained.

Use **F2 → View** to select **Kvist only**, **Skott only**, or **Split: Kvist +
Skott**, even while work runs. F3 cycles views; F4/F5 select either pane and F6
switches input focus in split view. Skott uses its standalone multiline prompt
(Ctrl+Enter or Enter twice to send). In a native `task run`, it shows live model
output and accepts steering through the supervised runner; independent reviews
reject guidance. Kvist shows the current turn on one line and saves the task
totals. After the run, F7 switches between the last task and your independent
Skott conversation, which uses the project's `skott.toml`.

Canonical Markdown history is private local diagnostic state under each scope's
`.kvist/transcript/`, with numbered block-aligned pages (1 MiB target, 16 MiB
maximum individual block) and bounded command recall. Older pages are not
deleted automatically. Switching focus restores that scope's history.
An individual page is a Markdown document; cross-page reference links and
footnotes do not resolve across the complete history. History is not workflow
evidence. Model/effort settings use normal role configuration and do not approve
changed execution policy.

Components and models have searchable lists. Components offers up to 12 pinned
and 12 recent shortcuts (Ctrl+P toggles a pin), not a tab per component.
Role assignments show developer, architect and security-reviewer defaults,
provider/model, effective reasoning effort and source, with project/user editing.
Default/inherit removes a role effort override; explicit `none` is different.
Settings do not modify an active command's pinned execution configuration.
All persisted settings changes, including appearance and pins, require an idle
command; read-only inspection and transcript navigation remain available.

The model library offers Add, Details, Check, Enable/Disable and Remove.
Opening it performs filesystem-only inspection. Add/check require explicit
bounded host discovery/qualification acknowledgement and may incur provider
charges. Profile mutations identify their exact source/revision, refuse stale
or referenced definitions and warn about shared consumers or newly exposed
fallbacks. Qualification never authorizes protected tasks.

Independent RGB dark/light palettes give the canvas, raised panels and selected
entries distinct surfaces. Built-in text and meaningful-edge contrast are
measured; the same palette supplies Blad, menus and terminal chrome.

Small/unsupported terminals and disabled styling use the line-oriented
fallback. Explicit `--json`, `status --format text|json`, completion scripts
and internal effect protocols retain their native formats.

## CLI contract

Commands resolve their context from the working directory: the project root
is found by walking upward to the nearest `kvist.toml` (like `git`), and
component commands act on the component containing the current directory
unless a `COMPONENT_DIR` argument is given. Bare `kvist` opens the workspace on
an interactive terminal and remains finite when redirected. The full
design lives in [`docs/command-set.md`](../docs/command-set.md).

| Command                                                      | Contract                                                                                                                                                                                                                |
| ------------------------------------------------------------ | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `kvist` / `kvist shell [PROJECT_DIR]`                         | Open the Markdown workspace; the explicit form selects another project. |
| `kvist status [COMPONENT_DIR] [--project PROJECT_DIR] [--details] [--format overview\|text\|json]` | One compact row per component by default; a component argument shows its details, and `--details` expands project scope. `text`/`json` are stable script forms. |
| `kvist init [PROJECT_DIR]`                                   | Initialize the Kvist root artifacts in `PROJECT_DIR`, defaulting to the current directory.                                                                                                                              |
| `kvist convert <PROJECT_DIR>`                                | Generate no-clobber draft onboarding artifacts for an existing Rust project.                                                                                                                                            |
| `kvist doctor [PROJECT_DIR]`                                 | Read-only inspection of the root artifact state and recovery guidance.                                                                                                                                                  |
| `kvist repair [PROJECT_DIR] [--dry-run]`                     | Apply the only defined rewrite — sorting and deduplicating TODO-queue set lists and writing the canonical queue — and report every artifact it does not define a rewrite for.                                           |
| `kvist tree [PROJECT_DIR]`                                   | Render the component hierarchy rooted at the resolved project.                                                                                                                                                          |
| `kvist component new <COMPONENT_DIR>`                        | Create no-clobber `REQUIREMENTS.md`, `CONTRACT.md`, and `DESIGN.md` templates.                                                                                                                                          |
| `kvist component validate [COMPONENT_DIR]`                   | Validate all three component intent documents without rewriting them.                                                                                                                                                   |
| `kvist component accept [COMPONENT_DIR] [--commit]`          | Structurally validate and record local intent and immediate-parent contract revisions as the new baseline.                                                                                                              |
| `kvist component commit <ACCEPTANCE_ID>`                     | (Re)perform the isolated index commit for a pending acceptance.                                                                                                                                                         |
| `kvist task next [COMPONENT_DIR]`                            | Select the first ready task without changing durable state.                                                                                                                                                             |
| `kvist task transition [COMPONENT_DIR] TASK_ID STATUS`       | Persist one legal task-state transition with append-only attempt evidence.                                                                                                                                              |
| `kvist task run [COMPONENT_DIR [TASK_ID|N]]`               | Run ready work across the project, scope it to a component, or select one exact task (N selects the Nth ready task). Decisions hold dependent work; execution errors stop the run. |
| `kvist decision COMPONENT_DIR [show\|options\|discuss\|plan\|apply\|actions\|do]` | Inspect/discuss a pause, stage changes, then use tab-completable numbered responses for exact choice/approval without copying hashes. |
| `kvist task log [COMPONENT_DIR] TASK_ID`                     | Print the most recent bounded, redacted agent log for a task.                                                                                                                                                           |
| `kvist task approve-policy [PROJECT_DIR]`                    | Record approval of the complete effective execution policy.                                                                                                                                                             |
| `kvist prompt [PROMPT] [--allow-host-execution]`             | Run a sandboxed prompt; the workspace embeds headless Markdown, while standalone terminal invocation opens Skott. Global `--json` selects headless NDJSON. |
| `kvist agent setup [--force]`                                | Discover or reuse a shared profile, qualify new profiles, and persist a role/profile reference. |
| `kvist agent list`                                           | List all configured and standalone model profiles with their active role assignments.                                                                                                                                   |
| `kvist agent show <MODEL_NAME> [--registry PATH]`            | Inspect offline model details, capabilities, references, source revision and fallback without displaying credentials. |
| `kvist agent enable\|disable <MODEL_NAME> --registry PATH --expected-revision DIGEST` | Change exactly one registry definition; disabling refuses known role references. |
| `kvist agent remove <MODEL_NAME> [--registry PATH --expected-revision DIGEST] [--global]` | Remove an unreferenced definition from its explicit registry, or a config-local definition when no registry is specified. |
| `kvist agent remove --all [--global]`                       | Reset the selected local agent configuration, not shared registry definitions. |
| `kvist agent role [list]`                                    | Inspect current role assignments (developer, architect, security-reviewer).                                                                                                                                             |
| `kvist agent role set <ROLE> <MODEL> [--thinking-effort EFFORT \| --inherit-effort] [--global]` | Bind a model and optionally set/reset only this role's effort override. Existing overrides are preserved unless changed explicitly. |
| `kvist agent role clear <ROLE> [--all]`                      | Clear role assignment(s).                                                                                                                                                                                               |
| `kvist agent check [--global]`                               | Live-verify configured model profiles behind an explicit acknowledgement; remove or ignore failures.                                                                                                                    |

Registry mutations require the exact digest from `agent show`; re-inspect after
another write. Config-local removal and role set/clear also accept
`--expected-revision DIGEST`. Role selection can additionally pin
`--profile-source PATH --profile-revision DIGEST`. The TUI supplies these pins
automatically. Shared profiles may serve other projects; unknown external
consumers cannot be enumerated. Changing settings never approves execution.

Delivery is organized into phases. The completed, current, and planned phase
scope, context, and acceptance criteria are maintained in
[`TODO.md`](../TODO.md). The Phase 1 foundation and Phase 2
queue, status, task-transition, skott, and test-verification mechanics
are implemented. `task run` requires an approved external sandbox runner and
enforces the documented timeout, output, redaction, and lifecycle-lock bounds.

Decision support separates deliberation from authority:
`decision DIR options` creates stable advisory options; `discuss MESSAGE`
persists follow-up conversation; `plan --option ID` or `plan --guidance TEXT`
stages all intent/scheduling effects. A separate bounded intent review is
recorded unless the human supplies `--review-exception REASON`.
Inspect the complete Markdown preview, then use its short
`decision DIR do NUMBER` response; apply-only and apply-and-continue have separate
numbers. `actions` lists response descriptions and exact command expansions,
including existing authenticated plans; Tab offers component-scoped numbers.
Choices prepare only; numbered approval invokes the exact frozen command.
Numbers are not reassigned, and changed inputs still refuse execution.
The advanced `decision DIR apply PLAN_ID --approve SHA256 [--continue]`
interface remains available.
Apply performs no inference and no Git publication; changed inputs refuse it.
The manual route is `plan --import draft.json --review-exception REASON`,
using the same strict draft schema in [CONTRACT.md](CONTRACT.md).
See [GUIDE.md](../GUIDE.md#decisions-and-blockers) for examples and withdrawal
semantics. Existing attempt fences remain binding; never delete evidence to
make a plan eligible.

## Configuration and platform policy

Core project configuration is read from `kvist.toml` in the selected project
root; the project root is resolved by walking upward from the working
directory (an explicit path argument always wins). Agent
configuration is resolved in this order: `[agent]` in `kvist.toml`,
`.kvist/config.toml` in the project, the per-user configuration path, then the
system configuration path, then a built-in default. This behavior is limited
to agent settings; it does not select a project root. The resolver records the
selected source identity and SHA-256 digest. It never creates a user
configuration as a side effect.

### Per-role model selection

Role policy binds shared Sav profile names; model/provider facts have one home:

```toml
[agent.registry]
path = "providers.toml"

[agent.roles.developer]
profile = "local-coder"
timeout_seconds = 7200
max_output_bytes = 16777216
```

Paths are relative to the containing configuration. An empty `[agent.registry]`
uses `.kvist/providers.toml` and the standard user registry. Whole named
definitions resolve explicit > project > user; names are case-sensitive.
Disabled, unknown and malformed profiles fail closed. Registry reads never
probe processes or endpoints. Selected typed backend data and source digests
are pinned at load time; a loaded interactive model cannot change a task role.
External coding agents cannot author protected tasks.

Protected roles default to two hours per task and 16 MiB per HTTP response,
sandbox-effect stdout/stderr capture, and retained agent log. HTTP response
bytes include streaming JSON/SSE overhead and reasoning, not just visible text;
`response_reserve` is a separate generated-token allowance. Explicit smaller
limits remain effective. Shared native profiles default to a two-hour request
deadline and accept `deadline_secs` through 86400; task time still clips requests.
Changing role limits or registry settings requires policy review and
`kvist task approve-policy` again. See
[runtime limits and recovery](../docs/runtime-selection.md#response-byte-limits-and-slow-local-models)
for existing configurations and failed attempts.

Protected runs report a private `*.events.jsonl` path on stderr as execution
starts. Inspect it independently with `skott --attach PATH`; detachment never
stops the task. `task run . TASK_ID --allow-control` additionally reports a
private local socket. Pass it with `skott --attach PATH --control SOCKET` to
request cancellation (`c`) or supplemental guidance (`g`). Queue acceptance is
not delivery, guidance does not expand approved grants, and executing effects
finish before steering. Explicit cancellation terminates an owned sandbox
effect; acquisition/verification phases retain their existing bounded
timeout/signal behavior. No control implies rollback or automatic replay.
Model deltas are journaled live when `task run --stream` is enabled; otherwise
request, completed-turn, broker and effect progress remain inspectable live.
Automatic model-requested dependency fulfillment currently fails closed: exact
request-to-lock binding is not implemented.
There is no host package-manager fallback; explicit human `kvist vendor`
remains available separately. Independent review records this unmet target.

Agent settings come from one selected source; they are not merged across the
paths above. `[agent]` in the project `kvist.toml` wins when present. Otherwise
the first existing project-local, user, or system agent configuration is used,
then the built-in defaults. Omitted fields in the selected configuration retain
their built-in values. When present, `command_template` updates the built-in
`default` model when that model list has not been replaced.

On Linux, the user path is
`$XDG_CONFIG_HOME/kvist/config.toml`, falling back to
`$HOME/.config/kvist/config.toml`, and the system path is
`/etc/kvist/config.toml`.

Model commands use a deliberately limited shell-free argument template.
Single and double quotes group arguments and may quote executable paths, but
no shell is started. For normal models, `{prompt}` and
`{target_directory}` are substituted in an argument, `{prompt_json}` emits a
complete escaped JSON string value, and an argument containing
`{context_files}` is emitted once for each declared context path. Shell
operators, redirections, and pipelines are not supported.
Protected authoring makes a nonempty `system_prompt` available through
`read_file` as `MODEL_GUIDANCE.txt`. Optional language-specific guidance is
available as `AUTHORING_GUIDANCE.txt`. Neither is prefixed to the prompt.

Selecting the model whose **entry name** is `none` takes a separate raw path:
its command is only split into a program and whitespace-delimited arguments.
Kvist does not interpolate placeholders or add `system_prompt` in this mode.
It still executes an external program through the approved sandbox runner;
`none` is not a no-op, a manual-execution mode, or a way to bypass approval.

Model selection is part of the effective agent profile covered by
`kvist task approve-policy`. Changing the selected source, profile, model
list, command, or prompt requires a fresh approval before `task run`.

### Custom prompts and model setup

`kvist prompt` accepts operator-authored text as a positional argument, from
standard input, or from the editor. Name existing files rather than passing
them as prompt material:

```bash
kvist prompt "Review this component contract"
kvist prompt "Read CONTRACT.md and explain the acceptance rules"
printf '%s\n' "Review this component contract" | kvist prompt
```

`kvist prompt` always runs the standalone `skott` shell: at an
interactive terminal Kvist opens the shell and prefills the model, thinking
effort, and prompt; the agent does real work under Kvist's supervision. Without
a terminal the same shell runs headless (`skott --headless`) with Markdown
output; explicit `kvist --json prompt ...` retains the NDJSON event stream.
Work is sandboxed (Bubblewrap-protected) and multi-turn by default; `--allow-host-execution`
opts out of the sandbox so the agent runs with the invoking user's host
privileges, and is then single-turn unless `--multi-turn` allows more turns.
The host-execution opt-out is interactive only: headless execution is
sandbox-only and rejects the flag.

Use `--file -` to select standard input explicitly. Use `--editor` to author a
multiline prompt with `$VISUAL`, `$EDITOR`, or `vi`. If no source is supplied,
redirected standard input is read automatically; at an interactive terminal
Kvist offers to open the editor. These input modes are mutually exclusive,
limited to 1 MiB, and must produce nonblank UTF-8 text.

Prompt acquisition, command rendering, and host-process supervision are
provided by the independently usable `sav` workspace package:

```bash
cargo run --locked -p kvist-sav --bin sav -- run \
  --allow-host-execution \
  --command "local-agent --prompt '{prompt}'" \
  'Read CONTRACT.md if relevant'
```

Create a reusable provider profile interactively, then use it by name:

```bash
cargo run --locked -p kvist-sav --bin sav -- setup
cargo run --locked -p kvist-sav --bin sav -- run \
  --allow-host-execution \
  --profile copilot-coder \
  "Review this change"
```

Send a text-only request through the shared direct Ollama or llama-server
transport:

```bash
cargo run --locked -p kvist-sav --bin sav -- model \
  --provider ollama \
  --endpoint http://127.0.0.1:11434 \
  --model qwen3-coder \
  --stream \
  "Explain Rust's ownership model"

cargo run --locked -p kvist-sav --bin sav -- model \
  --provider llama-server \
  --endpoint http://127.0.0.1:9931 \
  --model Qwen3.8-9B-Q4_K_M \
  "Summarize the supplied prompt"
```

The direct transport accepts loopback HTTP only, has no proxy or
credential support, and exposes no tools through this command. The library API
additionally supports canonical tool descriptors and returns tool calls as
untrusted `ToolIntent` values; it never executes them.

```bash
cargo run --locked -p kvist-sav --bin sav -- model \
  --provider ollama \
  --endpoint http://127.0.0.1:11434 \
  --model qwen3-coder \
  --output-schema '{"type":"object","properties":{"answer":{"type":"string"}},"required":["answer"],"additionalProperties":false}' \
  "Explain Rust's ownership model"
```

Provider-native schema enforcement is a generation constraint; callers still
parse and validate the returned content. There is no alternate Rig transport
or automatic transport fallback.

List provider-advertised model IDs without running inference:

```bash
cargo run --locked -p kvist-sav --bin sav -- models \
  --provider ollama
cargo run --locked -p kvist-sav --bin sav -- models \
  --provider copilot \
  --allow-host-discovery
cargo run --locked -p kvist-sav --bin sav -- models \
  --provider gemini \
  --allow-host-discovery \
  --json
```

Ollama and llama-server use bounded numeric-loopback HTTP catalogs at
`/api/tags` and `/v1/models`. Copilot and Gemini use their account-aware ACP
catalogs. ACP discovery starts the selected CLI with the caller's host
authority but sends no model prompt, so standalone use requires
`--allow-host-discovery`. Text output is one model ID per line; `--json`
returns the ordered descriptors and advertised current model.
`llama-cli` and custom wrappers have no provider inventory; `models` reports
that capability as unsupported and their setup paths remain manual.

During `sav setup`, each catalog-capable provider presents numbered
choices and uses its advertised current model, or first model, as the default.
Manual entry is available only through the final `Other model ID...` choice.
If discovery fails visibly, setup offers the provider fallback (`auto` for
Copilot and Gemini, `default` for llama-server, or `llama3.1:8b` for Ollama)
and the custom choice. The reusable profile name is selected separately from
the provider model ID.

Shared profiles are stored at
`$XDG_CONFIG_HOME/sav/registry.toml`, falling back to
`$HOME/.config/sav/registry.toml`. Schema one stores typed backend facts:

```toml
schema_version = 1

[profiles.local-coder.backend]
kind = "native"
provider = "ollama"
base_url = "http://127.0.0.1:11434"
model = "qwen3-coder"
```

The library crate is named `sav`. Its outcomes and constraints,
consumer boundary, and private realization live in
[`sav/REQUIREMENTS.md`](../sav/REQUIREMENTS.md),
[`sav/CONTRACT.md`](../sav/CONTRACT.md), and
[`sav/DESIGN.md`](../sav/DESIGN.md).
The layered runtime decision is documented in
[`docs/architecture.md`](../docs/architecture.md),
the current runtime choices in
[`docs/runtime-selection.md`](../docs/runtime-selection.md),
the rejected Rig experiment is recorded in ADR 0009; no Rig dependency or
adapter remains.
The current host mode is a reliability aid, not a sandbox. `fakeroot`, retry
notices, and backups likewise do not restrict an agent's authority.

Setup probes the conventional `llama-cli`, `gemini`, or `copilot` executable
with `--version`. If that fails, it asks for a direct executable or compatible
wrapper while retaining the selected provider. It automatically qualifies the
exact generated command with the fixed prompt `Reply with exactly: OK` before
saving; `--force` is required to retain a failed qualification. Maintained
Linux templates are:

```text
llama-cli --model /path/model.gguf --prompt '{prompt}' --single-turn \
  --simple-io --no-display-prompt --predict 4096
gemini --prompt '{prompt}' --output-format text --approval-mode yolo \
  --skip-trust --model MODEL
copilot --prompt '{prompt}' --silent --allow-all-tools --no-ask-user \
  --model MODEL
```

The Gemini `yolo` and Copilot `--allow-all-tools` options make noninteractive
agent work possible; they are not sandbox controls. For a response-only Gemini
check, use `--approval-mode plan`. For a response-only Copilot check, restrict
the available tool set, for example with `--available-tools=`, while retaining
`--allow-all-tools` to satisfy noninteractive permission handling.

`llama-cli` itself is an inference process, not a coding agent: it cannot read
declared context files, edit a workspace, or invoke tools. A wrapper may prepare
its runtime environment, but must preserve argument boundaries:

```sh
#!/bin/sh
# Set provider-specific environment here.
exec /path/to/llama-cli "$@"
```

Do not forward with unquoted `$*`; that splits a prompt containing spaces into
multiple CLI arguments. The model path remains part of the generated
llama-cli profile, unless the editable wrapper intentionally owns model
selection. Explicit wrapper and GGUF paths are stored as canonical absolute
paths so later working-directory choices cannot change what is executed.

`kvist agent setup` reuses shared discovery, qualification and persistence or
selects an existing shared profile without qualification. It asks which role
should reference the profile and where that binding should be stored. Only
the registry path and profile reference are persisted in Kvist; provider facts
and commands are never copied. Execution approval binds the exact resolved
source bytes. Shared and copied local definitions cannot be mixed; setup
refuses rather than silently migrating or deleting existing definitions.
Existing project-local and user-global Kvist TOML is updated atomically:
unrelated settings, models, and comments are retained.

### Sandboxed task execution

`task run` never executes an agent or verification command directly. Each
project must opt in with this versioned, project-local configuration:

```toml
[sandbox]
schema_version = 1
runner = "/absolute/path/to/separately-installed-galla"
backend = "/absolute/path/to/bubblewrap-executable"
network = "deny"
environment_allowlist = ["PATH"]
mount = "component"
```

`runner` must be an absolute path to a regular, non-symlink executable outside
both the project root and the selected Git/jj worktree root. `backend` must
likewise be an absolute path to a regular, non-symlink enforcement-backend
(Bubblewrap) executable outside the project root and worktree; its content
digest is approval-bound. Repository-controlled runners or backends, including
siblings of a nested Kvist project, are forbidden even when they self-attest.
Kvist refuses execution if it cannot resolve the selected worktree root. The
runner is spawned without a shell. It must answer `--kvist-sandbox-probe-v1`
with the closed `kvist-sandbox-probe-v1` JSON object reporting its runner
identity and the enforcement backend kind, path, and digest, and accept one
JSON request on stdin when passed `--kvist-sandbox-request-v1`. The probe must
report the approved runner digest and the exact configured backend identity,
and the backend bytes are rehashed and revalidated immediately before
execution. Request version 1 is a closed, typed value with an explicit phase,
argument vector, a `/workspace/component` working directory, denied network
(or exact package sources during mediated acquisition), allowed environment,
resource bounds, approval-bound identities, and typed grants. An authoring
request grants read-write access only to the component's explicit
implementation and test roots and mounts each intent and record document
read-only at a disjoint destination; the component root is never writable.
`ROOT_CONTRACT.md` is materialized at `/workspace/context/ROOT_CONTRACT.md`; a
child component's nearest ancestor component contract is materialized at
`/workspace/context/PARENT_CONTRACT.md`. The runner must enforce those values
and proxy its sandboxed child result. Missing configuration, an unavailable
runner, or a failed probe refuses `task run` before any task transition; Kvist
never falls back to host execution. A version-1 sandbox cannot run a
`test_policy` with `working_directory = "project"`.

### Installing the sandbox runner

The `[sandbox] runner` value is a machine-local absolute path, so a fresh host
or a fresh checkout has no runner at that path until it is installed. The
runner is the `galla` enforcement binary, built from the `kvist-galla` package
and copied to the configured path. The tracked `kvist.toml.example` uses
`/opt/target/release/galla-runner`; set `runner` in your local `kvist.toml` to
your own absolute, user-owned destination outside the project root and the
selected VCS worktree. The host needs working Bubblewrap and Linux Landlock
ABI 9 or later.

```bash
# Build the runner from the `kvist-galla` package (release build).
cargo build --release -p kvist-galla

# If [sandbox] runner names ~/.kvist/bin/galla as an absolute path:
install -d "$HOME/.kvist/bin"
cp "${CARGO_TARGET_DIR:-target}/release/galla" "$HOME/.kvist/bin/galla"
```

The installed runner must be a regular, non-symlink file outside the project
root and worktree, and it must answer `--kvist-sandbox-probe-v1` with the
approved runner digest and the exact configured backend identity. Kvist never
trusts a syntax-only digest claim: the runner identity is derived from the
on-disk bytes, and on Linux each probe and request launches a private
descriptor-bound copy of the freshly verified runner bytes, so replacement
after validation cannot alter what executes. Installing the runner therefore
does not weaken the approval-bound, descriptor-bound validation that follows
it; it only provides the bytes that validation binds. An absent configured
runner fails closed with a diagnostic that names this installation step and
the configured `[sandbox] runner` path.

Mediated Cargo dependency acquisition is configured, per project, under
`[sandbox.acquisition]`. The canonical crates.io source is built in and is
never listed. Additional registries and Git sources are explicit, exact, and
bounded, and are validated with the same rules the sandbox runner enforces:

```toml
[sandbox.acquisition]
# Optional cache-promotion bounds; each defaults conservatively and may never
# exceed the runner's safe maxima.
max_cache_files = 65536
max_cache_file_bytes = 268435456
max_cache_bytes = 2147483648

# Zero or more additional registries. Production origins must be exact
# canonical HTTPS with no credentials, query, fragment, percent aliases, or
# private/link-local/loopback literal address, and must not impersonate crates.io.
[[sandbox.acquisition.registry]]
name = "private"
index_origin = "https://registry.example.invalid/index/"
download_origin = "https://registry.example.invalid/crates/"

# Zero or more Git sources pinned to an immutable 40-hex revision on an exact
# canonical HTTPS repository. Moving branches are rejected.
[[sandbox.acquisition.git]]
repository = "https://git.example.invalid/dependency.git"
revision = "0123456789abcdef0123456789abcdef01234567"
```

No credential or token belongs in this configuration. Acquisition is exactly
`cargo fetch` (without `--locked`), so new or changed dependencies can resolve
in a real attempt-local writable `CARGO_HOME` and an isolated writable lockfile
workspace without mounting the user's Cargo home. Its lockfile before/after
identities and derived source identities are bound to its immutable cache
generation result. Verification is exactly `cargo test --locked`, offline
(`CARGO_NET_OFFLINE=true`), with an approved immutable Cargo-home generation
mounted read-only and separate target scratch. The maerg plans and runner
validates these semantics; OS mounts, process execution, network transport,
DNS/address pinning, redirects, live task wiring, and final project-cache
generation selection remain deferred, so requests still fail closed.

Before `task run` probes a runner or changes a task, run
`kvist task approve-policy`. It atomically writes a versioned, deterministic,
non-secret record in
user-owned state outside the repository. A persistent cryptographically random
user secret authenticates that record and binds it to canonical project and
worktree identities, so a repository cannot forge approval by replacing its
configuration and hashes. Repository-contained and legacy approval records are
rejected. The record covers both effective agent templates, token limits,
timeouts, combined-output caps, and redaction policies,
the selected agent-config source path and digest, the exact bounded
`ROOT_CONTRACT.md` digest, parsed sandbox configuration, canonical runner path
and digest, canonical enforcement-backend path and digest, test policy
(including absence), and relevant schema/protocol versions. Any missing,
malformed, or changed input causes `task run` to refuse
without probing, host fallback, or task mutation. On Linux, each probe and
request launches a private descriptor-bound copy of freshly verified runner
bytes, so replacement after validation cannot alter what executes. Platforms
without a descriptor-bound launch mechanism fail closed.

Kvist targets current stable Rust on Linux. Non-Linux builds fail explicitly.
Portable contracts remain free of Linux-specific policy assumptions, while
platform process and isolation implementations are kept behind replaceable
boundaries for possible future restoration.

## Toolchain and quality gates

Kvist's MSRV is Rust **1.95**. Edition 2024 itself is available from Rust 1.85,
but the interactive shell's reedline 0.51 integration raises the floor to 1.95.
CI tests Rust 1.95 and current stable on Linux.
`Cargo.lock` is committed and every CI build/test command uses
`--locked`. Kvist's own repository dogfoods the component model: the root Rust
workspace lives at the repository root (`Cargo.toml`), with `maerg/`,
`sav/`, and `galla/` as complete top-level component boundaries. The
[`galla` intent](../galla/REQUIREMENTS.md) is present, and
its package now validates the version-one protocol and mediated-Cargo plan
semantics, independently derives source identities, and builds immutable
Cargo-home cache generations with descriptor-relative Linux operations. It
still fails closed for every execution request: Bubblewrap mounts and process
enforcement, network transport/DNS/address pinning/redirect enforcement, and
final project-cache generation selection are later work. Newly initialized
projects retain their configured component root and currently default to
`src/`.

The portable default quality gate uses only Cargo:

```bash
cargo fmt --check
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
cargo test --locked --workspace --all-features
cargo build --locked --workspace --release --all-features
```

`just` is an optional wrapper for these commands; `just all` runs the same
gate, and `just msrv` runs all-feature tests with Rust 1.95.0. Dependency updates must be
small, intentional changes with a stated purpose, lockfile update, and passing
MSRV and stable CI.

For nextest, use `cargo nextest run --offline --locked --workspace --all-features`.
The checked-in `.config/nextest.toml` runs the repository-wide Skott sandbox
trial exclusively while leaving other tests parallel. Process-local `#[serial]`
locks do not coordinate nextest's separate test processes; see
[native test scheduling](../docs/sandbox-toolchains-and-vendoring.md#native-test-scheduling).

### Filesystem threat model

Read-only discovery supports ordinary local checkouts and malformed or
untrusted **static** workspaces: it bounds reads, reports malformed layouts,
and refuses link-like paths it directly inspects. It is not a sandbox, does not
establish canonical containment, and makes no guarantee if another process
changes the filesystem between metadata checks and use (TOCTOU). Do not treat
`init`, `doctor`, `status`, `tree`, or component-document validation as
authorization to run repository code. The execution boundary still requires a
separately documented trusted-workspace policy and explicit execution
authorization.

On Linux, symbolic links are link-like. Link-like project, configuration, and
component paths are refused, while a link-like required artifact is invalid.
Discovery refuses link-like non-artifact descendants rather than following or
silently traversing them. These direct checks reduce accidental traversal only;
they do not remove the TOCTOU limitation above.

## Language and toolchain support

Every sandbox phase (authoring and verification) is network-denied. The runner
mounts the host system layout read-only (`/usr`, `/lib`, `/lib64`, `/bin`,
`/sbin`) plus the component (read-write `src`/`tests` for authoring, read-only
for verification), with writable `/tmp` and `/run` tmpfs. Any toolchain
installed as a host system package is therefore visible inside the sandbox;
anything installed under the user's home (`rustup` homes, `~/.m2`, `~/.npm`,
`~/.cargo`) is not implicitly exposed. Rust authoring selectively mounts
validated installed toolchains read-only, not the user's home/settings.

### Current state

| Language                  | Authoring (agent)                                                                | Verification (`kvist task verify`)                                                                                                                                                                  | Vendoring                                                                                                                                                                                                      |
| ------------------------- | -------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Rust**                  | Installed toolchains and native Cargo data read-only; private administrative/selection state | Closed native offline Cargo topology, `cargo test --offline --locked`; explicit portable exports remain separate | Incremental native cache reuse, small lock-bound receipt, no source copies or per-file inventory |
| **C/C++**                 | System `gcc`/`cc` available                                                      | **First-class** for vendored projects: shared offline language topology, `make` network-denied against the mounted Conan home or vendored vcpkg root, validated end-to-end (`language_offline_e2e`) | Automated: `kvist vendor` runs `conan install` (Conan) or `vcpkg install` (vcpkg) into the project-local package-manager root                                                                                  |
| **Go**                    | System `go` available                                                            | Native read-only module cache, `go test -mod=readonly ./...`, private build cache, network/proxy/sumdb off, local toolchain | Reuse selected native `GOMODCACHE`; acquire only missing modules without a routine `vendor/` copy |
| **Python**                | System `python3` available                                                       | **First-class** for vendored projects: shared offline language topology, `python3 -m unittest` network-denied against the mounted provisioned venv, validated end-to-end (`language_offline_e2e`)   | Automated: `kvist vendor` downloads the locked wheels and provisions an offline virtualenv                                                                                                                     |
| **JavaScript/TypeScript** | System `node` available                                                          | Read-only project modules/cache, `node --test` network-denied | Reuse project-native npm/yarn cache; pnpm uses a frozen lock and direct `.kvist/vendored-js` store, never a whole global-store copy; `node_modules` installation remains useful work |
| **JVM / Ruby**            | System `java`/`ruby` available                                                   | Zero-dependency projects only; `~/.m2`/Gradle home/Gem state are not visible                                                                                                                        | Not supported                                                                                                                                                                                                  |
| **Shell / scripts**       | Available                                                                        | Available                                                                                                                                                                                           | n/a                                                                                                                                                                                                            |

"Generic test-command path" means the approved per-component command from the
`[test_policy]` configuration runs in the network-denied sandbox against host
system toolchains, with no vendored mounts. **Vendored** non-Rust projects
instead verify through the shared offline language topology (ADR-0013):
vendoring is enforced, the language's vendored material is mounted read-only,
one writable scratch is granted, the network is denied, and the language's
canonical offline test command runs (C/C++ uses the approved `[test_policy]`
`command). `kvist vendor`dispatches per detected strategy (Go, JavaScript for
npm/yarn/pnpm, Python, C/Conan and vcpkg); per-language end-to-end evidence is tracked in`maerg/TODOS.yaml` and gates the vendored-supported claim.

### Intended support order and evidence

1. **Rust** (installed-only offline authoring and pinned verification).
2. **Go and JavaScript** (complete with end-to-end evidence; the easy
   languages): their offline stories fit the shared language topology with
   little new machinery (Go native module cache; Node project-native cache/modules).
3. **C/C++** (the important language): provisioning, profile, and
   end-to-end evidence are complete; it is claimed as vendored-supported.
   **Python** is also complete with end-to-end evidence.

Support is never claimed without executable evidence: every supported language
requires an end-to-end integration test that vendors (or otherwise provisions)
a small real project on the host and runs its real build/test offline inside
the Bubblewrap sandbox, asserting a successful run. The existing Rust e2e is
`maerg/tests/offline_cargo_verification_e2e.rs`; per-language e2e tests
follow the same shape and self-skip on hosts without the live sandbox.

Declared limitations for currently supported languages:

- **Rust**: verification builds from read-only native data with the pinned
  host toolchain; dependency build scripts/procedural macros run within the
  isolated build, never during fetch acquisition. The
  authoring sandbox uses the validated host inventory, private selection state,
  and offline Cargo (protected wrappers additionally locked). Dependencies must
  already be available offline. Protected
  maerg authoring automatically exposes declared workspace/path-dependency
  build resources read-only (ADR-0014), excluding provider intent/state.
  It never grants peer writes or adds peer implementations to the prompt.
- **Go**: requires selected native module-cache material for the unchanged
  `go.mod`/`go.sum`; verification mounts it read-only at `/workspace/go-modules`
  and uses private writable administrative/build state.
- **C/C++**: requires the Conan home (`.kvist/vendored-conan`) or vendored vcpkg
  root (`.kvist/vendored-vcpkg`) to be provisioned by `kvist vendor`, depending
  on the detected package manager; the project build system consumes the
  generated toolchain, so the approved test command must point at it (for
  example `make`). The vcpkg path vendors the whole root (the vcpkg tool plus
  the installed ports), which must already be a provisioned vcpkg
  installation. C/C++ dependencies that are not resolvable via Conan or vcpkg
  must be host system packages (see the host-packages limitation).
- **Host system packages (all languages)**: dependencies that are not
  resolvable through the vendored mounts remain non-offline; stdlib/system
  packages only.

### Rust toolchain handling

The offline Cargo topology mounts an immutable toolchain read-only. The
selected toolchain is pinned in the project's `rust-toolchain.toml`
(or `rust-toolchain`) when present, and falls back to the rustup default
otherwise. `kvist toolchain [PROJECT_DIR]` is the host-side step
(ADR-0012): it runs outside the sandbox, installs the pinned toolchain via
`rustup` when absent (this is how upgrades and downgrades are performed),
validates the toolchain layout, and records a durable manifest under
`.kvist/` that verification re-checks, failing closed on drift. Builds never
install or modify toolchains: toolchain changes are a visible, host-authorized
step, never an in-build side effect.

Rust authoring uses read-only System/Toolchain resources without changing
the closed Cargo verification protocol. Skott and maerg expose the complete
validated standard-layout installed inventory. The project pin takes precedence;
otherwise the host default is preserved. `rustup default stable` works offline
when stable is installed, changing only the current invocation's private
settings. Installations and host settings remain unchanged. Ordinary,
non-ignored native tests verify inventory/default parity, installed-target
compilation, offline builds and host non-mutation; missing prerequisites fail.
Maerg's read-only `/rust/project` build view preserves workspace inheritance
and path dependencies. Formatting and newly authored tests use the writable
component source/test roots; provider sources and root Cargo metadata stay
read-only. Declared providers inside writable component roots are rejected.
See [sandbox toolchains and vendoring](../docs/sandbox-toolchains-and-vendoring.md).

### Explicitly unsupported

- **Container-based builds** (Docker/Podman): the daemon, overlay
  filesystem, and nested-namespace model conflict with the single
  enforcement boundary. Not supported by design.
- **Toolchains with no offline/locked mode**: the model requires an exact
  locked catalogue plus a reproducible offline build; dynamic build-time
  resolution without a lockfile or vendored mode does not fit.
- **Toolchains that require ambient home/global mutable state** with no
  supported offline cache: the sandbox exposes no `$HOME` by design.
- **GPU/accelerator toolchains** (e.g. CUDA SDKs): no device passthrough in
  the minimal `/dev`.

## Root artifact templates

`kvist init` creates the following deterministic, UTF-8 templates.

| Path                  | Version and required defaults                                                                    | Purpose                                                                           |
| --------------------- | ------------------------------------------------------------------------------------------------ | --------------------------------------------------------------------------------- |
| `VISION.md`           | `<!-- kvist-vision-version: 1 -->`                                                               | Approved product direction.                                                       |
| `ARCHITECTURE.md`     | `<!-- kvist-architecture-version: 1 -->`                                                         | Approved system decomposition, dependency direction, and cross-cutting decisions. |
| `kvist.toml`          | configuration schema `1`; `component_root = "src"`; `vcs.kind = "auto"`; `llm.provider = "none"` | Project-local configuration with VCS and opt-in external LLM settings.            |
| `ROOT_CONTRACT.md`    | `<!-- kvist-root-contract-version: 1 -->`                                                        | Global architectural and compliance constraints for every component.              |
| `src/REQUIREMENTS.md` | `<!-- kvist-requirements-version: 1 -->`                                                         | Root outcomes, constraints, acceptance criteria, and verification obligations.    |
| `src/CONTRACT.md`     | `<!-- kvist-contract-version: 1 -->`                                                             | Consumer-facing interfaces and observable semantics.                              |
| `src/DESIGN.md`       | `<!-- kvist-design-version: 1 -->`                                                               | Private structure, algorithms, state transitions, and recovery design.            |
| `src/TODOS.yaml`      | `schema_version: 1`                                                                              | Versioned, traceable execution plan with ordered lifecycle tasks.                 |
| `src/IMPL.md`         | `<!-- kvist-implementation-record-version: 1 -->`                                                | Independently observed implementation record.                                     |

These formats have independent version markers. This pre-release artifact
split is a clean break: retired component files, commands, and queue fields
are not recognized or migrated, and the split does not bump the project
version. Kvist never silently rewrites user-authored artifacts. Initial
templates contain no credentials, configured provider, copyright notices, or
license terms.

`[discovery]` may configure bounded tree traversal. Omitted values use the
defaults below; values must be positive integers and may not exceed their hard
maximum, otherwise `doctor` classifies the project invalid and `init`/`tree`
refuse it.

| Key                         | Default | Hard maximum | Meaning                                                        |
| --------------------------- | ------: | -----------: | -------------------------------------------------------------- |
| `max_depth`                 |      64 |          256 | Levels below `component_root`.                                 |
| `max_directories`           |  10,000 |      100,000 | Directories whose entries are scanned, including the root.     |
| `max_components`            |  10,000 |      100,000 | Recognized components, including the root.                     |
| `max_entries_per_directory` |  10,000 |      100,000 | Entries read from one directory.                               |
| `max_relative_path_bytes`   |   4,096 |       32,768 | Platform-encoded bytes in a path relative to `component_root`. |

`kvist init` detects an uninitialized Rust project containing `Cargo.toml` and
`src/`, then creates draft onboarding artifacts under `.kvist/` without changing
the manifest, source, tests, or benchmarks. `kvist convert <PROJECT_DIR>` exposes
that same conversion explicitly. Conversion validates the generated requirements, contract, design, and queue
before writing them, refuses link-like paths, and never overwrites an existing
`.kvist/` directory. Source-derived intent is explicitly draft rather than
inferred truth and must be reviewed before task execution.

Otherwise, `kvist init` creates a missing target directory, rejects a link-like root or
artifact parent, and writes each artifact through a same-directory temporary
file with no-clobber persistence. It writes only an **uninitialized** project
and reports **already initialized** only after every required artifact validates
as current. It refuses partial, invalid, and unsupported-version projects
without overwriting them.

`kvist doctor [PROJECT_DIR]` is the read-only recovery guidance surface. It
classifies a project as `uninitialized`, `current`, `partial`, `invalid`, or
`unsupported-version`, listing each required artifact and an actionable
diagnostic. `partial` means one or more, but not all, valid root artifacts are
present. `invalid` covers malformed content, incorrect filesystem types, and
symbolic links; `unsupported-version` has precedence when any artifact has a
well-formed version this binary does not support. Kvist has no automatic
repair, backward-compatibility interpretation, or migration for the retired
artifact model, and `kvist repair [PROJECT_DIR] [--dry-run]` is the single
explicit exception: it sorts and deduplicates TODO-queue dependency and
requirement lists and writes the canonical queue atomically, touches nothing
else, and reports — without guessing — unparseable, fenced, and non-queue
defects. Preserve user content, use `doctor` (or the `status` diagnostics) to
inspect it, and update the project explicitly to the current model.

## Project status reports

`kvist status` displays a compact Markdown table: one row per component with
state, artifact health, task progress and a next command. Use `kvist status
COMPONENT_DIR` for that exact component's details, or `kvist status --details`
for every component's artifacts, revisions and complete blocker reasons.
`--only-documents` and `--only-impls` imply details; `--unfinished` filters
non-current components. Component selection remains effective with these flags
and native `--format text|json` or global `--json`.

The nearest `kvist.toml` identifies the project. Positional project directories
remain supported; literal `.` selects the root component. Use `--project DIR`
to select a project explicitly or combine it with a component argument.
Unknown components fail instead of silently displaying the project.
Global project problems remain visible in component-scoped output.
Inspection never writes files.

In the workspace, `status` visibly prefills the selected component, even
without a trailing space. Edit or delete it to override the scope. `cd` never
prefills its destination: `cd COMPONENT` changes focus, and bare `cd` (or
`cd -`) returns to project-level status and transcript/history. `--details`
expands the chosen scope; return to project scope for all-component details.

It reports
`unsupported-version`, `invalid`, `missing`, `stale`, `blocked`, and `current`
component states in precedence order. `--only-documents` filters the report to
document state. Valid queue records are compared against exact SHA-256 digests
of local `REQUIREMENTS.md`, `CONTRACT.md`, and `DESIGN.md` and, for a child,
its immediate parent `CONTRACT.md`; each mismatch is attributable and is never
persisted by inspection.

A non-current project state is never shown bare: every format lists each
non-valid root artifact with its exact reason, any project-root diagnostic and
discovery error, and the concrete next action (`kvist init` for uninitialized
projects, `kvist repair` when the only defect is an unsorted or duplicated
TODO-queue set list).

Text output begins with `status-format-version: 1`, followed by
`root-artifact:` and, when present, `root-diagnostic:` and `Next Step:`
lines; JSON output is a compact object with `format_version`,
`project_path`, `project_state`, `component_root`, `root_artifacts`,
`root_diagnostic`, `guidance`, `components`, and `discovery_error`. Both are
deterministic and report the same configured component root, ordered
components, and adjacent `REQUIREMENTS.md`, `CONTRACT.md`, `DESIGN.md`,
`TODOS.yaml`, and `IMPL.md` states. Dynamic text fields escape ASCII control
characters. JSON path strings are lossy display text and are not persistent
file identifiers. A completed inspection exits successfully regardless of
reported project state; I/O failures exit nonzero.

## Version-control policy

Before task execution, durable artifacts (`VISION.md`, `ARCHITECTURE.md`,
`ROOT_CONTRACT.md`, and each component's `REQUIREMENTS.md`,
`CONTRACT.md`, `DESIGN.md`, `TODOS.yaml`, and `IMPL.md`) must be tracked in a
supported VCS. The machine-local `kvist.toml` must exist and be valid, but it
holds local endpoint and toolchain settings and is not a VCS-tracked durable
artifact. `kvist doctor` inspects root and discovered artifacts without
staging or committing.

`[vcs].kind` defaults to `"auto"`, which selects the one detected VCS. Set it
to `"git"` or `"jj"` for a colocated checkout containing both. Git inspection
uses Git's index and native ignore rules, so an ignored required artifact is
reported as `ignored`. jj inspection uses `--ignore-working-copy` and the
saved working-copy snapshot, avoiding an automatic jj snapshot or other
mutation. A required file absent from that snapshot is reported as not tracked
and may be ignored, excluded by `snapshot.auto-track`, or newer than the saved
snapshot; Kvist does not run a mutating jj command merely to distinguish those
cases. Transient logs, locks, raw provider data, and credentials remain
untracked.

VCS tracking is advisory for read-only commands. Task selection, transitions,
component acceptance, and task execution require a complete tracking
inspection.
Git and jj queries are batched below an 8 KiB argument budget; an individual
durable path that cannot fit in that budget is reported with unavailable
tracking status rather than causing the entire inspection to fail.
CI installs jj 0.44.0 in its dedicated VCS job; local environments without jj
continue to receive Git/no-repository diagnostics, while the jj fixture is
skipped.
Kvist intentionally does not apply VCS ignores to component discovery:
discovery remains deterministic and its own directory policy is independent of
tracked-state semantics.

## Component discovery policy

The discovery model is read-only and accepts an explicit component-root
directory (the initial configuration uses `src`). The root is always a
component; a descendant is recognized for diagnosis when at least one of
`REQUIREMENTS.md`, `CONTRACT.md`, `DESIGN.md`, `TODOS.yaml`, or `IMPL.md`
exists beside it. This prevents ordinary source directories from becoming
components while retaining incomplete layouts for diagnosis.

Directories without component artifacts are transparent namespaces. A
recognized descendant's immediate parent component is its nearest ancestor
with component artifacts, which may be separated by one or more transparent
directories.

Each artifact must be a regular file. Missing artifacts produce an incomplete
status; directories, symbolic links, and other filesystem objects at required
artifact paths produce an invalid status. Content validation is performed by
the component-document and task-queue validators.

Traversal skips `.git`, `.hg`, `.jj`, `node_modules`, and `target` directories,
visits paths in lexical order, and reports the exact configured limit rather
than silently truncating.

Permission failures are reported as filesystem errors with the operation and
path. The automated suite does not alter permissions: root and privileged CI
accounts can bypass those checks, making such tests flaky. Permission behavior
is exercised in supported-platform release/manual testing with an unprivileged
account, a directory that denies enumeration, and a required artifact that
denies metadata/read access; each case must produce a nonzero command result
without writes.

`kvist tree` reads only the selected project's `kvist.toml`, renders plain
ASCII with no terminal capability detection, and never writes project files.
Its first line identifies the configured component root; every subsequent line
reports a component's relative path and complete, incomplete, or invalid
artifact layout. Invalid output lists both malformed and missing artifacts.

## Component document format

Each intent document starts with its independent version marker and uses exact,
ordered, unique, nonempty level-two sections:

| Artifact          | Authority                                       | Required sections                                                                                                                                                                               |
| ----------------- | ----------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `REQUIREMENTS.md` | Outcomes, constraints, acceptance, verification | Purpose and scope; stakeholders and concerns; functional requirements; quality requirements and constraints; acceptance and traceability                                                        |
| `CONTRACT.md`     | Consumer-visible semantics                      | Boundary and ownership; provided interfaces; required interfaces; data and schemas; behavioral guarantees; errors and failure semantics; security and authority; compatibility and verification |
| `DESIGN.md`       | Private realization                             | Design overview; internal structure; interactions and state; algorithms and decisions; failure and recovery; security and resource design; verification strategy                                |

`CONTRACT.md` references any useful native machine-readable schema by exact
provider-owned path and dialect/version. The schema supplements consumer
semantics; it does not move authorization, ordering, retry, or failure behavior
out of the contract.

The validator returns deterministic one-based line and column diagnostics for
version, order, duplicate, missing, and empty-section issues. It accepts only
regular UTF-8 files up to 1 MiB, rejects link-like paths, and never rewrites
human content.

Root-state inspection applies the same 1 MiB bound to root and component
Markdown and YAML artifacts before reading or parsing them.

`kvist component new <COMPONENT_DIR>` checks all three destinations before
writing, creates deterministic templates with same-directory no-clobber
persistence, and never overwrites. `kvist component validate <COMPONENT_DIR>`
validates the complete local intent set.
`kvist component accept <COMPONENT_DIR>` additionally validates the immediate
parent contract and records current revisions without changing task definitions
or task status. It does not currently enforce AI review or inspect a review
receipt.

The planned advisory workflow reviews the exact local intent documents plus
authored task-definition fields before acceptance. Findings remain nonbinding:
a review-required project accepts an acknowledged receipt or an exact-bundle
exception, while a visible project opt-out disables the gate. Review evidence,
project-level acceptance, IMPL-derived intent proposals, and contract-clause
traceability are not current CLI interfaces.

## Dependencies

The CLI uses [clap](https://crates.io/crates/clap) 4 for typed, accessible
argument parsing and help generation, and
[thiserror](https://crates.io/crates/thiserror) 2 for concise, typed domain
errors. Both are mature, widely maintained Rust ecosystem dependencies. The
project keeps its dependency graph small and adds dependencies only when their
security, licensing, maintenance, and operational benefits are justified.

Dependency policy is enforced with
[`cargo-deny`](https://github.com/EmbarkStudios/cargo-deny):

```bash
cargo install --locked --version 0.20.2 cargo-deny
cargo deny --manifest-path maerg/Cargo.toml --all-features --locked check advisories bans licenses sources
```

CI rejects known advisories, wildcard requirements, unknown registries or Git
sources, and licenses outside the reviewed allowlist. Duplicate dependency
versions remain warnings and are tracked as dependency footprint cost.

The runtime uses [toml](https://crates.io/crates/toml) 1 to validate the
project-local configuration before reading its component tree.
The runtime uses [tempfile](https://crates.io/crates/tempfile) 3 for
same-directory, no-clobber atomic artifact writes.
The runtime uses [serde](https://crates.io/crates/serde) 1 and
[serde_yaml](https://crates.io/crates/serde_yaml) 0.9 for the typed,
versioned `TODOS.yaml` schema. They are used only for project-local durable
workflow data; they do not send queue contents over the network.

## TODO queue format

`TODOS.yaml` is the durable execution plan for exactly one component. It is
not a scratchpad or an agent transcript. It records the work that is authorized
to happen, why that work matters, which requirement demands it, what must
happen before it, and what outcome proves it is complete. Keeping that
information in a validated, version-controlled file lets humans, CI, the
future CLI executor, and future web/LSP views reach the same decision without
depending on chat history.

Schema version 1 is the current format. The whole document is a UTF-8 YAML
mapping with **only** these top-level fields:

```yaml
schema_version: 1
component:
  requirements_revision: sha256:<64-lowercase-hex-digits>
  contract_revision: sha256:<64-lowercase-hex-digits>
  design_revision: sha256:<64-lowercase-hex-digits>
  parent_contract: null
  revalidation:
    state: current
    checked_at: 2026-08-13T20:19:53Z
    stale_since: null
    causes: []
tasks:
  - id: implement-code
    title: Implement queue validation and white-box tests
    description: Implement validation and verify its local error paths.
    context: The queue will control future task execution.
    purpose: Prevent execution from relying on unvalidated workflow data.
    expected_outcome: Valid and invalid queue behavior is covered by tests.
    kind: implementation
    status: pending
    depends_on: []
    requirements:
      - REQUIREMENTS.md#REQ-TASK-QUEUE
    timestamps:
      created_at: 2026-08-13T20:19:53Z
      updated_at: 2026-08-13T20:19:53Z
      completed_at: null
    blocked_reason: null
```

### Component revision and revalidation fields

| Field                             | Allowed values                                                                                          | Purpose and tool use                                                                                                                                          |
| --------------------------------- | ------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `schema_version`                  | Integer `1`                                                                                             | Selects the queue parser contract independently of other artifact versions. Unknown versions are refused.                                                     |
| `component.requirements_revision` | `sha256:` plus 64 lowercase hexadecimal digits                                                          | Fingerprints the exact local `REQUIREMENTS.md` used to plan the queue.                                                                                        |
| `component.contract_revision`     | Same SHA-256 form                                                                                       | Fingerprints the exact local `CONTRACT.md`; a change is separately attributable and may affect declared consumers.                                            |
| `component.design_revision`       | Same SHA-256 form                                                                                       | Fingerprints the exact local `DESIGN.md`; a change stales local work without becoming an implicit child input.                                                |
| `component.parent_contract`       | `null` at the root, otherwise `{ path: "<relative-parent-contract>", revision: "sha256:..." }`          | Records the only implicit upstream component context.                                                                                                         |
| `parent_contract.path`            | One or more `..` segments followed by `CONTRACT.md`, such as `../CONTRACT.md` or `../../../CONTRACT.md` | Is computed from the child to its actual nearest ancestor component across transparent namespace directories; arbitrary peers and project paths are rejected. |
| `parent_contract.revision`        | SHA-256 revision form                                                                                   | Records the reviewed parent consumer contract; a later mismatch is attributable stale evidence.                                                               |
| `revalidation.state`              | `current` or `stale`                                                                                    | `current` permits task selection; `stale` blocks it until explicit component acceptance.                                                                      |
| `revalidation.checked_at`         | Whole-second UTC RFC 3339                                                                               | Records when revisions were accepted or compared.                                                                                                             |
| `revalidation.stale_since`        | `null` when current; UTC timestamp when stale                                                           | Preserves how long the current stale condition has existed.                                                                                                   |
| `revalidation.causes`             | Empty when current; nonempty cause list when stale                                                      | Retains exact mismatch evidence rather than hiding it behind a boolean.                                                                                       |
| `causes[].kind`                   | Local requirements, contract, or design revision changed; or parent contract revision changed           | Attributes the artifact that invalidated the queue.                                                                                                           |
| `causes[].path`                   | Nonblank component-relative artifact path                                                               | Identifies the exact inspected artifact.                                                                                                                      |
| `causes[].expected_revision`      | SHA-256 revision                                                                                        | Preserves the revision on which the queue relied.                                                                                                             |
| `causes[].observed_revision`      | Different SHA-256 revision                                                                              | Preserves the revision that invalidated the queue.                                                                                                            |

A current queue must have `stale_since: null` and `causes: []`. A stale queue
must have both timestamps, with `stale_since` no later than `checked_at`, and
at least one cause whose nonblank path has different valid expected and
observed revisions. This means staleness is inspectable evidence, not a
mutable boolean. `kvist status` derives the mismatch when local requirements,
contract, design, or the immediate parent contract changes; a
human then reviews affected tasks, updates requirement links and revisions as
necessary, and runs `kvist component accept`. No task-selection tool may
silently treat a stale plan as current.

### Task fields

Each task is a single bounded unit of work. Unknown task fields, duplicate IDs,
empty traceability fields, malformed timestamps, invalid state metadata,
unknown dependencies, dependency cycles, future-position dependencies, and
non-canonical dependency/reference lists are rejected.

| Field                     | Allowed values                                                                      | Purpose and tool use                                                                                                                                                                           |
| ------------------------- | ----------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `id`                      | Unique 1-64 character lowercase kebab-case identifier                               | Stable local primary key for dependency edges, task selection, audit records, status output, and merge review. Never renumber or reuse it.                                                     |
| `title`                   | Trimmed, nonblank, one-line text up to 120 Unicode scalar values                    | Short human label for CLI, CI, and UI status lists.                                                                                                                                            |
| `description`             | Trimmed, nonblank work instruction up to 4,096 Unicode scalar values                | Bounded implementation scope supplied to the future execution context.                                                                                                                         |
| `context`                 | Trimmed, nonblank background up to 4,096 Unicode scalar values                      | Explains the triggering condition and lets an owner decide whether the task is still relevant after a change.                                                                                  |
| `purpose`                 | Trimmed, nonblank value/risk statement up to 4,096 Unicode scalar values            | Explains why the task is useful. It prevents work with no architectural or user value from being treated as required.                                                                          |
| `expected_outcome`        | Trimmed, nonblank observable completion condition up to 4,096 Unicode scalar values | Gives the executor and reviewers a concrete completion assertion and later compliance evidence.                                                                                                |
| `kind`                    | `implementation`, `test`, `contract-test`, `security-audit`, or `compliance-review` | `test` is a component-local test task. `contract-test` follows implementation and is authored from public intent outside the component. Reviews remain independent. |
| `status`                  | `pending`, `in-progress`, `blocked`, or `completed`                                 | Is the authoritative workflow state used by later ready-task selection and status views.                                                                                                       |
| `depends_on`              | Lexically sorted, duplicate-free list of earlier task IDs                           | Defines the component-local DAG. A task becomes ready only after every listed task is completed. Declared task order is the deterministic tie-breaker.                                         |
| `requirements`            | Lexically sorted, duplicate-free `SOURCE#LOCATOR` strings                           | Links the task to exact requirements, contract guarantees, root constraints, roadmap items, or runbook obligations. Review and execution retain these references as evidence.                  |
| `timestamps.created_at`   | UTC timestamp                                                                       | Records when this version-1 task record was created.                                                                                                                                           |
| `timestamps.updated_at`   | UTC timestamp not earlier than `created_at`                                         | Records the most recent durable task update.                                                                                                                                                   |
| `timestamps.completed_at` | `null`, or UTC timestamp for a completed task                                       | Proves when a terminal task completion was recorded. It is required only for `completed` and may not predate `updated_at`.                                                                     |
| `blocked_reason`          | `null`, or trimmed nonblank text for a blocked task                                 | Makes a blocked task actionable instead of allowing tools to silently skip it. It is required only for `blocked`.                                                                              |

The legal task transitions are `pending -> in-progress | blocked`,
`in-progress -> pending | blocked | completed`, and
`blocked -> pending | in-progress`. `completed` is terminal: new work uses a
new ID and a requirement link, preserving the completed task's audit trail.
`kvist task transition` sets `updated_at`, sets `completed_at` only for
completion, and retains prepared/committed attempt evidence rather than
overwriting history.

### Ordering and serialization

Dependencies are local to one queue, must refer to earlier declared tasks, and
must form a directed acyclic graph. In the first queue format, a deliverable is its explicit
transitive dependency chain; there is no implicit feature-grouping field. The
delivery lifecycle is implementation with white-box tests, independent public
contract tests, security audit, then compliance review. Every task requires a
passing approved test run. Requirement references and explicit dependency
edges make the chain's scope reviewable while still allowing several small
tasks within a component.

Kvist serializes a validated queue deterministically: fixed field order,
two-space indentation, LF line endings, preserved declared task order, and
sorted dependency and requirement lists. Strings are emitted in quoted YAML
form so punctuation, timestamps, and multiline text do not receive
parser-dependent meanings. Deterministic output gives VCS a meaningful diff
and lets automation compare semantically equal queues reproducibly.

This is the only pre-release queue format recognized by the current artifact
model. Retired fields are rejected rather than aliased or migrated. Future
compatibility policy must be declared explicitly before release; it is not
implied by the current version marker.

## Task execution boundary

The intended executor advances an accepted queue from task to task without
requiring the human to select each one; the final independent review determines
whether the resulting component can be declared compliant. Human
task-by-task supervision remains an option, not a lifecycle requirement.

`task run COMPONENT TASK_ID` runs one task; `task run COMPONENT` runs ready
work continuously with configurable checkpoints. Both require a current
project and component, complete VCS tracking, and a ready queue task. One
user-owned, sandbox-inaccessible lock,
keyed by canonical project and component identity, is retained from selection
through agent execution, verification, durable evidence, and its terminal
transition. Kvist revalidates its ownership before durable transitions. Kvist
passes the task-appropriate local component artifacts to the configured agent.
The immediate parent `CONTRACT.md` is the only implicit propagated component
context; parent requirements, parent design, and peer implementation files are
excluded. Sandboxed execution mounts the component writable at
`/workspace/component`, the root contract read-only at
`/workspace/context/ROOT_CONTRACT.md`, and a child's actual parent contract
read-only at `/workspace/context/PARENT_CONTRACT.md`. General materialization
of explicitly declared provider contracts remains deferred. See
[`GUIDE.md`](../GUIDE.md) for a current command-line loop.

The current runner has two profiles: `developer` for test and implementation
tasks, and `architect` for security-audit and compliance-review tasks. Agent
templates support `{prompt}`, `{prompt_json}`, `{context_files}`, and
`{target_directory}` and are spawned without a shell. `{prompt_json}` includes
the JSON quotes and escaping. Templates are whitespace-delimited arguments, not
shell scripts; pipelines, redirections, and shell quoting are unsupported.

Each resolved agent profile has a mandatory timeout and combined stdout/stderr
byte cap. Defaults are 300 seconds and 65,536 bytes; configuration may lower
or raise them only to positive values within hard maxima of 3,600 seconds and
1,048,576 bytes. A timeout or combined-output breach terminates the sandbox
runner and blocks the task with bounded attempt evidence. Optional
`[agent.profiles.<name>.redaction] values = ["..."]` lists nonblank literal
values to replace with `[REDACTED]`; values inherited through the sandbox
environment allowlist are automatically redacted too. Kvist normalizes agent
output as stdout followed by stderr and redacts that combined value before
logs, streams, attempt records, blocker reasons, and terminal output.
`--stream` writes that one redacted value to stdout, so original inter-stream
ordering is not preserved. Runtime log directories and files must be real,
non-link filesystem objects.

The current automated coverage exercises general command interpolation and
sandboxed agent execution. Focused regression coverage for explicit and
fallback model selection, `none` raw handling, and system-prompt prefixing is
still required; model availability is checked only when the selected command
is run by the sandbox runner.

An implementation task also runs the matching inherited test command after the
agent exits successfully. Test commands require a versioned `[test_policy]`
included in the full execution approval. The policy controls working directory,
inherited environment variables, timeout, output cap, and component-to-command
mapping. Verification output, command evidence, and blocked reasons use the
same approval-bound redaction set (both profiles' explicit values plus sandbox
allowlisted environment values) and are capped at 65,536 bytes per retained
field. Agent logs are written under `.kvist/logs`; attempt and verification
records are durable JSONL files.

### Recovery and aggregate model limits

Initial authoring, transport retries and verification repairs share the
original approved model deadline, conservative token debit and stall history.
Reported usage above its reservation increases the debit; unknown usage cannot
refund resources. Verification retains its separately approved enforcement
limits and uses no model tokens, but its elapsed time reduces the sequence's
remaining time. Diagnostics and attempt records expose those charges and bounds.

Two stall corrections and at most four outer verification repairs are allowed.
Changed bytes/new observations permit useful reverification, not new budgets.
Repeated unchanged verification failures stop with a focused blocker rather
than endlessly asking for the same repair. Cancellation, retained decisions,
unknown effects and failed evidence/digests stop scheduling. Inspect recorded
results and reconcile possible effects before continuing; recovery never
silently expands grants or substitutes task completion for a loop stop.

**Safety status:** agent and test programs require an external sandbox runner
that attests network denial, one writable component mount, and the required
read-only root/parent context mounts. Every execution-sensitive input must
match the explicit approval record. Agent profiles enforce approved timeouts
and combined-output caps; bounded, redacted evidence is retained when a limit
breach blocks a task.
