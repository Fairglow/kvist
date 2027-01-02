# Kvist Command-Set Design

This document is the authoritative design for the Kvist command-line surface.
It explains the core ideas behind the commands, how they fit together into one
workflow, and the rules that keep the interface simple, predictable, and
self-explanatory. Implementation in `maerg/` MUST follow this document.
The [proposed Krona-era grammar](#proposed-krona-era-cli-and-bark-scope)
is a future change; the command forms in the rest of this document remain
the current reference.

## 1. Goal

A user who knows a handful of core concepts should be able to operate Kvist
without memorizing a large command list:

- **Simple:** few commands, each with an obvious job.
- **Intuitive:** commands work from where the user is standing (`cd` in the
  real shell means the same thing to Kvist as it means to the user).
- **Helpful:** every answer — success, failure, or status — tells the user
  what is true and what to do next.
- **Powerful:** the full explicit surface remains available for scripts and
  automation, including JSON output and explicit paths.
- **Discoverable:** help is a guided tour, not a raw list; `kvist` alone
  shows the user where they are and what to do.

## 2. Core concepts

Kvist is built on exactly four concepts. The command set is organized around
them, and the help text teaches them.

1. **Project.** A directory containing `kvist.toml` plus the root artifacts
   (`VISION.md`, `ARCHITECTURE.md`, `ROOT_CONTRACT.md`). The project root is
   found by walking upward from the current directory, like `git`.
2. **Component.** A directory that owns its five artifacts:
   `REQUIREMENTS.md`, `CONTRACT.md`, `DESIGN.md`, `TODOS.yaml`, `IMPL.md`.
   A component's directory is writable; everything else in the project is
   read-only for its supervised execution.
3. **Intent documents.** `REQUIREMENTS.md`, `CONTRACT.md`, `DESIGN.md`. They
   describe what a component MUST do before code is allowed to change.
   `kvist component accept` records their cryptographic revisions into
   `TODOS.yaml`, making them the accepted baseline.
4. **Tasks.** Entries in `TODOS.yaml` with a durable status
   (`pending`, `in-progress`, `blocked`, `awaiting-decision`, `completed`).
   `kvist task run` executes ready tasks with a supervised agent; an explicit
   task selects just one.

The lifecycle every component walks:

```
author intent ──► validate ──► accept ──► run tasks ──► finalize
     ▲                                            │
     └────────── change intent (becomes stale) ◄──┘
```

When intent documents change after acceptance, the component becomes
**stale**: Kvist records _which_ document changed and what the expected and
observed revisions are, and every surface (status, errors) tells the user to
review the change and run `kvist component accept` again.

## 3. Design principles

### P1 — One verb per lifecycle stage

There is one canonical command for each stage of the lifecycle and for each
cross-cutting concern. No aliases, no overlapping subgroups:

| Concern             | Canonical command                                        |
| ------------------- | -------------------------------------------------------- |
| interactive work    | `kvist`                                                  |
| inspect state       | `kvist status` (default view), `tree`, `doctor`          |
| recover a project   | `kvist repair`                                           |
| create component    | `kvist component new`                                    |
| check intent docs   | `kvist component validate`                               |
| accept intent       | `kvist component accept`                                 |
| pick a task         | `kvist task next`                                        |
| execute a task      | `kvist task run`                                         |
| inspect execution   | `kvist task log` / `task replay`                         |
| human disposition   | `kvist task finalize` / `task recover`                   |
| manual state        | `kvist task transition`                                  |
| policy gate         | `kvist task approve-policy`                              |
| lock maintenance    | `kvist task unlock`                                      |
| agent configuration | `kvist agent setup\|list\|remove\|check\|role`           |
| onboarding          | `kvist init` / `convert` / `reverse-discover` / `import` |
| offline build       | `kvist vendor` / `kvist toolchain`                       |

Removed from the previous surface (and why):

- `kvist overview` — merged into `kvist status`. One command answers
  "where do I stand?": one compact JSON line, which Bark renders as
  YAML or Markdown.
- `kvist agent profile add|list|remove` and the `kvist agent setup|list|remove`
  alias pair — collapsed to the single `kvist agent setup|list|remove`
  commands. Two names for the same action was noise.
- `kvist toolchain ensure` — the only operation; the subcommand level was
  ceremony. `kvist toolchain [PROJECT_DIR]` does it.
- `kvist vcs commit-accepted` — the acceptance-commit concept belongs to the
  component that owns acceptance. It is now `kvist component commit
<ACCEPTANCE_ID>`.

### P2 — The working directory is context

`cd` in the user's shell is meaningful to every Kvist command:

- **Project resolution.** Project-level commands (`status`, `tree`,
  `doctor`, `shell`, `vendor`, `toolchain`, `task approve-policy`) resolve
  the project root by walking upward from the current directory to the
  nearest `kvist.toml`. An explicit `PROJECT_DIR` argument always wins and
  is interpreted relative to the current directory, exactly as before.
- **Component resolution.** Component-level commands (`task ...`,
  `component validate|accept`) take an OPTIONAL `COMPONENT_DIR`. When it is
  omitted, Kvist selects the nearest Kvist component that contains the
  current directory (the root component `.` when standing at the project
  root). When it is given, it is interpreted relative to the project's
  component root, as before.
- **The shell's `cd` command** does the same job interactively: after
  `cd maerg`, commands such as `task next` and `component validate`
  target `maerg` without repetition. `task run` treats the editable component
  prefill as an explicit argument; if omitted, it runs project-wide.
  The prompt shows the focus. A direct `kvist cd` reports the target without
  changing the caller's directory.
- **Failure outside a project** is never cryptic: the error names what is
  missing and suggests the two exits (`kvist init` here, or pass an
  explicit directory).

Scripts and one-shot uses pass explicit paths; interactive users do not
repeat themselves. Both forms are first-class.

### P3 — Every answer contains the next step

Guidance is part of the contract, not an afterthought:

- **Errors** are two-part: a precise statement of the problem, then a
  `hint:` line with the concrete command that unblocks the user. Examples:
  a stale component being run → "run `kvist component accept <dir>` after
  reviewing the changed documents"; an unapproved policy → "run
  `kvist task approve-policy`"; no ready task → "inspect
  `kvist task next` / `status`".
- **Status** renders, per component: its state, which artifacts are valid,
  task progress, the next ready task, and — for every non-`current` state —
  an **Action** line with the exact command to run. For stale components it
  lists each changed document with expected vs. observed revision and a
  hint to diff the listed documents against the last accepted revision
  (e.g. `git diff HEAD -- <path>` under Git) to see _what_ changed.
- **Bare `kvist`** (no arguments) opens the interactive workspace when
  stdin/stdout are terminals, at the resolved project or current directory
  before initialization. Redirected invocation remains a finite Markdown
  overview, or guided help outside a project. Global `--json` never opens a
  workspace.
- **Success messages** for gating commands name the next stage: after
  `component accept`, the output reports whether the component is current or
  remains blocked and names `task next` or the blocked-task transition; after a run finishes, it points at `task log` and
  `task finalize`.

When stale intent and an unresolved attempt coexist, first inspect the attempt
and explicitly reject it with `task finalize COMPONENT TASK ATTEMPT block
--reason TEXT`. This remains available while stale and does not certify effects
or accept intent. Then review/accept intent before returning the task to
pending. Execution and result acceptance remain gated; never delete evidence
or use acceptance merely to bypass recovery.

### P4 — Help is a tour

- Top-level `kvist --help` leads with the typical flow (five commands)
  before listing the surface; every command's `about` text says _when to
  use it_, not just what it does.
- `kvist help [TOPIC]` renders the guided tour (core concepts, lifecycle)
  plus closed-set topics — `concepts`, `lifecycle`, `task-states` (the
  durable task states, the legal transitions, and the command that achieves
  each). Topics are tab-completable. Every topic ends with a pointer to the
  deeper documentation (`GUIDE.md`, `docs/command-set.md`, a component's
  `CONTRACT.md`).
- The shell's `help [TOPIC]` shares the same renderer: commands and
  workflow commands with their focus-aware forms (no component argument
  needed after `cd`), and the same topics with completion.
- `kvist completions <SHELL>` remains for tab completion outside the shell.

### P5 — Explicit stays deterministic

Explicit arguments are always accepted and win over context resolution.
`--format` is global and stable, and is honoured only by Bark,
which renders the canonical JSON value itself: `json` is compact,
single-line JSON — never pretty-printed — so every response is
NDJSON-shaped (one object per line); `yaml` is an indented, lossless
conversion of the same value; `markdown` (alias `md`) is a human
rendering of the same value. The CLI itself always emits the JSON
line and never renders. `--json` is a compatibility alias for the
JSON form. `KVIST_FORMAT` and `[output].format` provide
lower-precedence defaults for Bark. Level of detail is selected by
scope and flags, never by `--format`.
Nothing interactive is ever required of a script: no confirmation,
no pager, no terminal.

## 4. The command surface

### 4.1 Top level

| Command                                                                                                                                                                                | Form                                                                                                                                                                                                              | Purpose (when to use)                                       |
| -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ----------------------------------------------------------- |
| `kvist` | _(no args)_ | Open Krona on a terminal; redirected or explicit format output is finite. |
| `kvist bark [PROJECT_DIR]` | Alias: `kvist shell [PROJECT_DIR]` | Open Bark, the deterministic shell with command completion. |
| `kvist status [COMPONENT_DIR] [--project PROJECT_DIR] [--details] [--verbose] [--only-documents] [--only-impls] [--unfinished]`                                    | One summary row per component in project or exact-component scope, with single-line issues and drill-down commands. `--unfinished` retains components with known run blockers. Does not probe models or start work. JSON by default; `--format yaml` and `--format markdown`/`md` render the same value. `.` selects the root component. |
| `kvist recover COMPONENT run [--archive\|--keep-work] [--approve SHA256]` | Preview or reconcile a retained run. `--keep-work` preserves staged and working files without disabling automatic checkpoints. Its preview supports `--page N` and `--paths-per-page N`; see [recovery](recovery.md). |
| `kvist recover --all [--approve SHA256]` | Preview or apply batch recovery across the project: reconcile each retained run and return every unfinished task to ready, reporting anything that needs separate recovery. |
| `kvist recover COMPONENT task TASK_ID\|--all [--approve SHA256]` | Preview or return one or all unfinished tasks to pending without accepting results or rolling back files. |
| `kvist recover COMPONENT attempts [--approve SHA256]` | Preview or preserve exact attempt journals of removed tasks, independently of retained-run recovery. |
| `kvist tree [PROJECT_DIR]`                                                                                                                                                             | browse the component hierarchy                                                                                                                                                                                    |
| `kvist doctor [PROJECT_DIR] [--component COMPONENT_DIR]` | Inspect operational diagnostics, full blocker evidence and recovery guidance (read-only). |
| `kvist validate [PROJECT_DIR] [--component COMPONENT_DIR]` | List every artifact in scope, concrete defects and intent revision discrepancies (read-only). Reports validation issues with exit 1 and the full report on stderr; `--json` emits JSON. |
| `kvist repair [PROJECT_DIR] [--dry-run] [--salvage] [--reset PATH]... [--clean-slate] [--component-root PATH] [--backup-dir PATH] [--approve SHA256] [--ai PROFILE] [--proposal PATH]` | Backed-up artifact repair and frozen proposal review. Never removes tasks, including with reset, clean slate, or an approved proposal; see [recovery](recovery.md). |
| `kvist init [PROJECT_DIR]`                                                                                                                                                             | start a new project here                                                                                                                                                                                          |
| `kvist convert PROJECT_DIR`                                                                                                                                                            | onboard an existing Rust crate (drafts in `.kvist/`)                                                                                                                                                              |
| `kvist reverse-discover PATH`                                                                                                                                                          | draft intent + queue from an existing codebase                                                                                                                                                                    |
| `kvist import REPO_URL [--branch BR] [--component PATH] [DEST_DIR]`                                                                                                                    | import a Kvist component from Git                                                                                                                                                                                 |
| `kvist vendor [PROJECT_DIR] [--vendored-dir PATH]`                                                                                                                                     | prepare native offline caches incrementally; explicit Rust directory export only with `--vendored-dir` (ADR-0020)                                                                                                    |
| `kvist verify [PROJECT_DIR] [--fix] [--commit] [--tests unit\|integration\|both]` | Enforce format, lint, build and selected tests for Cargo workspaces. Other projects use their native offline or approved root test command with `--tests both`. `--fix` tries Cargo's mechanical fixes where applicable, then gives remaining observed failures to the native Developer, with project reads, source-only candidate edits, and report-only escalation. `--cross-component` is an alias for `--fix`. `--commit` implies `--fix` and reruns the selected checks on the exact Git candidate, subject to project commit policy. It neither runs the full CI matrix nor pushes. |
| `kvist toolchain [PROJECT_DIR]`                                                                                                                                                        | provision the pinned Rust toolchain on the host (ADR-0012)                                                                                                                                                        |
| `kvist task <...>`                                                                                                                                                                     | work the queue (below)                                                                                                                                                                                            |
| `kvist tasks [COMPONENT_DIR] [--all] [--status STATUS]` | List ready tasks or filter the full queue; at the project root, groups tasks by component if there is no root component. Supports `--json`. |
| `kvist component <...>`                                                                                                                                                                | manage intent (below)                                                                                                                                                                                             |
| `kvist agent <...>`                                                                                                                                                                    | configure models/roles (below)                                                                                                                                                                                    |
| `kvist prompt [PROMPT] [options]`                                                                                                                                                      | Run a free-form supervised prompt; `--task TASK_ID` opens a seeded editor for review before submitting. |
| `kvist help [TOPIC]`                                                                                                                                                                   | guided tour; TOPIC: `concepts`, `lifecycle`, `task-states` (tab-completable)                                                                                                                                      |
| `kvist completions SHELL`                                                                                                                                                              | shell completion scripts                                                                                                                                                                                          |
| `kvist authoring-apply`                                                                                                                                                                | _(hidden)_ internal effect-applier entry point                                                                                                                                                                    |

Configured Rust vendoring validates the selected workspace/path-dependency tree
before fetching. Source links and special entries (including Unix control
sockets and FIFOs) are rejected, with the offending path and type in the error.
Stop the owning process before moving runtime data outside the selected source
tree; do not delete live sockets or disable the sandbox to bypass validation.
Malformed manifests/locks and filesystem failures retain their native cause.
A configured acquisition failure never falls back to host acquisition.

### 4.2 `kvist task`

Most component-scoped forms take an optional `COMPONENT_DIR` (P2).
Planning and applying new work require a deliberate component selection.

| Command               | Form                                                                                           | Purpose                                                                                                                                                                                                                                                                                                               |
| --------------------- | ---------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `task plan`           | `kvist task plan COMPONENT_DIR (--idea TEXT \| --import FILE) [--review-exception REASON]`       | draft, validate and preview new work; see [task authoring](task-authoring.md) |
| `task apply`          | `kvist task apply COMPONENT_DIR PLAN_ID --approve SHA256`                                      | schedule the exact approved work without running it; the preview also prints a numbered approval |
| `task next`           | `kvist task next [COMPONENT_DIR]`                                                              | print the first ready task (no state change)                                                                                                                                                                                                                                                                          |
| `task run`            | `kvist task run [COMPONENT_DIR [TASK_ID\|N]] [--stream]`                                       | omit the component for project-wide work, or omit just the task for a single continuous component run. An exact TASK_ID runs only that task; N runs the Nth ready task (1-based, matching `tasks`). |
| `task log`            | `kvist task log [COMPONENT_DIR] TASK_ID`                                                       | print the most recent bounded, redacted execution log                                                                                                                                                                                                                                                                 |
| `task replay`         | `kvist task replay SESSION_JSONL [--max-turns N]`                                              | replay a recorded trajectory                                                                                                                                                                                                                                                                                          |
| `task transition`     | `kvist task transition [COMPONENT_DIR] TASK_ID STATUS [--reason R]`                            | one audited manual status transition                                                                                                                                                                                                                                                                                  |
| `task finalize`       | `kvist task finalize [COMPONENT_DIR] TASK_ID ATTEMPT_ID accept\|block\|reset [--commit] [--reason R]` | human disposition of a completed attempt                                                                                                                                                                                                                                                                              |
| `task recover`        | `kvist task recover [COMPONENT_DIR] TASK_ID ATTEMPT_ID --disposition execution-did-not-start`  | reconcile a fenced attempt with no execution evidence                                                                                                                                                                                                                                                                 |
| `task approve-policy` | `kvist task approve-policy [PROJECT_DIR]`                                                      | approve the effective test-execution policy                                                                                                                                                                                                                                                                           |
| `task unlock`         | `kvist task unlock [COMPONENT_DIR] [--force]`                                                  | release a stale component lock                                                                                                                                                                                                                                                                                        |

### 4.3 `kvist component`

| Command              | Form                                                              | Purpose                                                           |
| -------------------- | ----------------------------------------------------------------- | ----------------------------------------------------------------- |
| `component new`      | `kvist component new COMPONENT_DIR`                               | scaffold `REQUIREMENTS.md`, `CONTRACT.md`, `DESIGN.md`            |
| `component validate` | `kvist component validate [COMPONENT_DIR]`                        | validate the three intent documents                               |
| `component review`   | `kvist component review [COMPONENT_DIR]` | show advisory findings and the exact receipt acknowledgement action |
| `component accept`   | `kvist component accept [COMPONENT_DIR] [--review-ack RECEIPT_ID \| --review-exception REASON] [--commit] [--message M]` | record accepted revisions; when `[review] required = true`, acknowledge the exact current receipt or record a deliberate exception |
| `component commit`   | `kvist component commit ACCEPTANCE_ID`                            | (re)perform the isolated index commit for a pending acceptance    |

### 4.4 `kvist agent`

| Command              | Form                                                                                                               | Purpose                                                                 |
| -------------------- | ------------------------------------------------------------------------------------------------------------------ | ----------------------------------------------------------------------- |
| `agent setup`        | `kvist agent setup [--force]`                                                                                      | wizard: discover, qualify, save a model profile                         |
| `agent list`         | `kvist agent list`                                                                                                 | profiles and their role assignments                                     |
| `agent show`         | `kvist agent show MODEL_NAME [--registry PATH]`                                                                    | offline credential-free details, references, source digest and fallback |
| `agent enable`       | `kvist agent enable MODEL_NAME --registry PATH --expected-revision DIGEST [--global]`                              | enable exactly one inspected registry definition                        |
| `agent disable`      | `kvist agent disable MODEL_NAME --registry PATH --expected-revision DIGEST [--global]`                             | disable an unreferenced registry definition                             |
| `agent remove`       | `kvist agent remove MODEL_NAME [--registry PATH --expected-revision DIGEST] [--global]`                            | remove an unreferenced explicit registry or config-local definition     |
| `agent remove --all` | `kvist agent remove --all [--global]`                                                                              | reset local agent configuration, never the shared registry              |
| `agent check`        | `kvist agent check [--global]`                                                                                     | live-verify configured profiles                                         |
| `agent role`         | `kvist agent role [list\|set ROLE MODEL [--thinking-effort E \| --inherit-effort]\|clear ROLE [--all]] [--global]` | inspect/edit model and reasoning effort for developer, architect and security-reviewer; defaults to `xhigh` without an override or profile baseline for reasoning-capable models |

Config-local removal and role set/clear accept `--expected-revision DIGEST`.
Role set additionally accepts `--profile-source PATH --profile-revision DIGEST`.
The TUI supplies these source/revision pins from offline inspection. Registry
mutations require the exact source and its digest from `agent show`; referenced
definitions must be unassigned first. Add/check remain explicit host-execution
acknowledgements, not task-policy approval.

### 4.5 The interactive TUI and Markdown-first output

Bare `kvist` on a terminal opens Krona after verifying a native agent.
The composer accepts free text. Ask Krona to perform a public Kvist
operation; your request authorizes the necessary Kvist actions. Krona
passes generated hashes itself and native command prerequisites remain in
force. Ask Krona to check format, lint, build, and tests to run `verify`,
or ask it to fix them to run `verify --fix`. Neither runs the task queue.
Formatting is enforced on either path. The fix path tries Clippy suggestions
before handing observed failures to the configured native Developer agent.
The report includes remaining failures, including an unavailable agent or
runner. Configure the Developer role with `kvist agent setup`.
Keep the `kvist` and `galla` builds in sync. Reapprove the execution policy
with `kvist task approve-policy` after replacing the runner, whose identity
is bound by that approval.
The navigator ends before Bark runs an admitted batch. A fresh invocation
interprets the bounded result at the declared boundary. Admission does not
take focus. `F1` is fixed to Krona; `F2` (or `Ctrl+B`) focuses the fixed Bark
editor for commands, results and prompts. Skott and other dynamic tabs use
`F3` onward. `F12` finds tabs and opens local documents.
Focus changes do not recheck the agent; a new
turn revalidates a changed profile. `kvist bark` (alias `kvist shell`) starts
on `F2` without a model; press Enter in `F1` to verify one explicitly.
Closing the workspace exits to the caller. Direct commands, pipes,
and scripts do not launch Krona.
See [command and feature coverage](proposals/skott-kvist-mcp.md#command-and-feature-coverage)
for how to add a route for new features.

The following describes the full-screen **Bark** host:

- **Status heading.** Shows the active component together with its state and
  task progress, plus the VCS branch, sandbox backend, default model, and
  live/stale lock counts. When no component is selected the heading shows the
  whole project and commands operate on the project; when a component is
  selected it is auto-selected as the default for every command that expects a
  component, so the operator is never asked for it and it is pre-filled.
- **Main transcript area.** A bounded on-screen window with a scrollbar over a
  durable, per-component, disk-persisted record of every interaction (commands
  and their rendered Markdown output). The record is unlimited in size and
  splits into successive files when one grows too large. The operator can
  scroll back through the session. Switching component clears the transcript
  area and restores that component's former transcript when the operator
  returns to it.
- **Command footer.** The same command surface as the CLI with full
  tab-completion and keyboard-shortcut help rendered the same way `skott` does
  it.

**Rendering does not change the command contract.** Structured commands
build one canonical value and the CLI emits it as compact single-line JSON
(NDJSON-shaped). Bark renders that value with the `blad` renderer in
the operator's selected format — JSON, YAML (lossless, still
machine-parseable), or Markdown (tables and lists, readable for
people, not parseable as data) — so tables, diagrams, math, and code
blocks display with full fidelity. Krona-owned views render Markdown,
with raw source or diagnostics shown only as literal evidence.
Global `--json`, generated completion scripts and internal effect
protocols retain their native formats. Agent/tool JSON objects become
readable metadata, tables and decoded Markdown report bodies in the
transcript.

The host owns terminal drawing. Ordinary child commands use isolated pipes;
an explicitly interactive editor or child UI takes the foreground terminal.
Input while a piped command runs supplies its stdin; answers are
masked and excluded from history. Ctrl+C cancels the owned command without
claiming rollback. Ctrl+D on empty input closes a running command's stdin (EOF)
or exits when idle. Ctrl+Q and menu Quit share idle exit and an explicit
cancel-and-quit confirmation while a command runs, followed by reaping.
Shift+F2 opens Bark's root menu from every overlay and cancels, never approves, a staged
confirmation. Persisted settings (including appearance and pins) require an idle
command; read-only inspection and transcript navigation remain available.
`exit` also quits when idle. Host-execution prompt opt-outs require the
standalone interactive command, not the embedded workspace.

| Key                            | Action                                                              |
| ------------------------------ | ------------------------------------------------------------------- |
| Tab / Shift+Tab                | Open/cycle completions; Enter accepts a selection                   |
| Up / Down                      | Command recall (or completion/menu selection)                       |
| Shift+F1 / Shift+F2            | Scrollable Markdown shortcut help / Bark menu                       |
| Shift+F3 / Shift+F4 / Shift+F5 | Cycle views / Kvist only / Skott only                                |
| Shift+F6 / Shift+F7            | Change split input focus / switch last task and free-form Skott      |
| PageUp / PageDown; mouse wheel | Browse transcript, including older segments                         |
| Ctrl+Home / Ctrl+End           | Oldest history / resume following latest output                     |
| Alt+Left / Alt+Right           | Horizontal transcript scrolling                                     |
| Escape                         | Dismiss completion; go back one menu level; otherwise open the menu |
| Ctrl+C / Ctrl+D / Ctrl+Q       | Cancel or clear input / EOF (idle: exit) / shared Quit action       |
| Ctrl+P in Components           | Pin/unpin the highlighted component                                 |

History is private local diagnostic state at `.kvist/transcript/` for the
project and each selected component. Numbered Markdown pages target 1 MiB,
rotate between top-level blocks, and allow an individual block up to 16 MiB;
larger blocks fail capture explicitly. No total retention limit deletes older
pages. The global scrollbar allocates one band per segment, with local line
precision. Only the current bounded page is rendered; cross-page reference
links/footnotes are not a whole-history document. Command recall retains at
most 500 entries. A competing writer, unsafe file or recording error fails
explicitly. Do not treat transcript text as execution or compliance evidence.
Unsupported/small terminals, `NO_COLOR`, `CLICOLOR=0` or `TERM=dumb` retain the
line-oriented fallback.

**Workspace menu.** Esc in Kvist or Shift+F2 in either pane opens Components, Role
assignments, Models, Appearance, View, History, Help and Quit; Cancel command is
available during work. **View** offers Kvist only, Skott only and split during
idle and active work. Split views stack on narrow terminals. The Skott prompt
uses Ctrl+Enter or Enter twice to send. During a supervised native task this
submits guidance, not stdin or a new task; independent review rejects it. Shift+F7
returns to the free-form Skott conversation when the command ends.
Esc returns one level and preserves parent cursor/filter and command draft.
Current choices are preselected and independently marked. Type to filter
component/model lists. Components has bounded recent/pinned shortcuts instead
of an unbounded tab strip and retains `cd` focus/prefill semantics.
Role settings expose all predefined roles and project/user scope; inherited
effort is distinct from explicit `none`. Changes retain task-role and policy
authority and wait until active execution finishes.

Models supplies local details plus explicit Add/check and source/revision-pinned
enable/disable/remove actions. Inspection never contacts providers; discovery
and qualification require acknowledged host authority and may incur billing.
Mutations refuse references/stale definitions and disclose shared-consumer and
fallback effects. Dark/light RGB palettes independently style transcript,
raised/selected surfaces and Blad with measured contrast.

**Run the whole component.** Bare `task run COMPONENT_DIR` iterates the
component's tasks in dependency order, running each ready task. A task awaiting
a decision or blocked by a confirmed task-local verification or repetitive
review failure leaves its dependents pending; unrelated ready work continues.
Review repetition can regenerate the current request once under the original
limits. A failed review is not a decision or a completed task.
Final independent review reports aim for 8,192 characters for readability.
Longer reports are accepted without a retry if valid and within the
65,536-byte UTF-8 evidence cap. That separate cap keeps persisted reports
bounded; it does not change model token, response, or fragment budgets.
A rejected report names the phase and the actual violation, and blocks only
its own task once the failure has been safely recorded.
When the terminal shows an excerpt, it points to the full Markdown report
under `.kvist/continuous-reviews/`.
If llama-server reports the recognized grammar-stack failure during streaming
authoring or verification repair, Kvist discards the incomplete turn and tries
one focused restart with fresh context in the same attempt, if the shared
correction allowance permits. It keeps confirmed changes and never dispatches
unfinished tool calls. If the failure recurs, Kvist blocks only that task once
the attempt is safely reconciled. The attention report points to recovery, not
decision approval; check the provider log or select another authorized model
before retrying a persistently failing task.
Only a final audit or final source-blind comparison can queue a decision.
It must give one unresolved choice tied to an exact requirement locator from
the selected task, with rationale, distinct actions and consequences, and a
recommendation. Missing evidence and routine fixes belong in the report.
Source-only compliance observations and intermediate reports stay advisory;
they do not automatically carry proposals into the final result. To dismiss
a pause without planning a resolution, preview `kvist recover COMPONENT task
TASK_ID` and apply its exact approval. A retry on unchanged evidence can pause
again.
Kvist leaves durable state for explicit decision resolution or recovery.
With no component, `task run` visits components with current intent and ready
work in path order. It reports and skips local admission fences such as a
held lock, unresolved attempt, dirty new checkpoint scope, or an authenticated
ledger whose task definitions cannot be updated. Naming that component still
returns an error. Cancellation, shared execution failures, unauthenticated
ledgers and failed checkpoints still stop the run. `.` targets only the root
component. The result and live TUI header count tasks awaiting
decisions in the run's scope, not dependents or other blockers. The project-wide
result lists where to review queued decisions, even if no component ran.

**Ready work and numbered runs.** `kvist tasks` lists only the
ready (schedulable) tasks, numbered in queue order so row 1 is the next task,
with the full count always shown; `tasks --all` (or an explicit `--status`) lists
every task with its state. A bare positive integer targets the Nth ready task:
`kvist run COMPONENT_DIR 1` runs the next task, and
`kvist task run COMPONENT_DIR 3` the third ready task. An exact task ID
always wins over a number, so an all-digit
ID is never mistaken for a position.
The ID represents a whole delivery task, not a phase. A selected run advances
only that task; the phase appears as its current state.

Set `commit` in `[task_run]` to choose a local checkpoint boundary:

| Value | Boundary |
|---|---|
| `item` (default) | Each delivery task, after all its phases complete |
| `task` | Each completed phase, before the next phase runs |
| `component` | All tasks in the component complete |
| `manual` | No automatic commits |

Phase records share an explicit `item` ID. Dependencies can span delivery
tasks, and their phase records need not be contiguous. In the TUI, press Esc
and open **Auto-commit** to see or change the configured policy. The menu never
approves the change. Review and confirm the new policy at the next interactive
run, or use `kvist task approve-policy` before a headless run. A retained
nonterminal run keeps its original checkpoint frequency.
Recovering or retrying work does not change the configured frequency.
If independent work continues past an unfinished checkpoint group or kept
changes span multiple groups, checkpoints in that component are deferred
until all its work completes. `kvist status COMPONENT` reports this deferral.
Automatic commits require an attached Git branch, existing HEAD, configured
identity/signing and a clean index in the checkpoint scope. A fresh run also
requires clean checkpoint files unless they were reviewed through
[keep-work recovery](recovery.md#keep-the-current-files-or-retry-a-task).
Unrelated staged/unstaged changes are preserved. Checkpoints are local, never
pushed automatically, and describe what changed. Approval is tracked in Kvist,
not in commit subjects.
On a checkpoint failure, fix the reported Git/signing problem and rerun with
the component explicitly named; retained completed tasks are not executed again. Decisions/failed or
interrupted effects retain existing explicit resolution/recovery requirements.
Final execution awaits human approval; `component accept` still accepts intent,
not implementation results.

For locked Rust projects, both TUI and CLI task runs require `cargo fmt --check`,
strict Clippy (`--all-targets -- -D warnings`), `cargo build`, and `cargo test`
before a test or implementation task can complete. Checks run in the
network-denied verification sandbox using the pinned toolchain; install
Rustfmt and Clippy for that toolchain first. Build, lint, and test use offline
locked Cargo resolution. While authoring, Kvist first tries `cargo fmt` or
offline, locked `cargo clippy --fix` on a disposable copy of task-owned inputs.
Go authoring runs `gofmt` on task-owned Go files before testing. Applied fixes
must pass fresh verification; unresolved failures go to the bounded agent
repair loop where allowed. A task that cannot be repaired is blocked, not
checkpointed. Reapprove execution policy after upgrading to enable the new
command templates.
In continuous mode, a fully observed ordinary failure still blocks only that
task and its dependents when repairs run out or the same failure recurs.
A clean authoring run that explicitly reports a current-task blocker is also
isolated once its attempt is recorded. Ordinary report prose, including notes
about future work, does not stop scheduling. Neither outcome queues a decision.
A truncated model generation is discarded and gets a focused correction within
the existing limits. If that still cannot produce a complete turn, a clean,
recorded failure blocks only that task and its dependents. Task attention
reports put the final stopping cause first and retain the failing test output
even when it follows a long list of passing tests.
Tests must work with read-only project inputs, writable scratch, and no
network. Rust task checks run from the selected Cargo package, not a virtual
workspace or a workspace root whose defaults select other packages. They run
that package's tests and public-contract suite, not its consumers' suites.
Use sandbox-compatible fixtures or a separate host or integration lane for
tests that require broader authority.
Non-Rust projects continue to use their approved verification commands, which
must be scoped to the component.
Upgrade the installed Galla runner before reapproving execution policy.

Task decisions and blockers name a human-readable Markdown brief under the
component's `.kvist/attention/`. It retains agent explanations when available
and host instructions for choosing, clarifying, rejecting and safely resuming.
Review JSON has a same-stem `.md` companion; `component.md` indexes final reports.
Open the printed file manually until transcript rendering is complete.
`kvist decision COMPONENT_DIR` inspects open pauses. Options are
generated automatically when a task pauses, and the architect
assesses whether the pause is a genuine human decision:
remediable pauses return to `pending` with guidance, spurious
pauses become `blocked`, and only human-worthy pauses wait for
the operator (see
[decision-auto-preparation.md](decision-auto-preparation.md)).
`options [--task TASK_ID]` regenerates stable advisory choices
after inputs change, and `options --all` prepares every awaiting
task; `discuss MESSAGE [--task TASK_ID]` retains follow-up
questions without controlled edits. `dismiss TASK_ID` previews
returning a pause to `pending` and applies with the exact
approval from the preview. `plan --option OPTION_ID` or
`plan --guidance TEXT` stages the entire typed intent/task change-set.
`plan --import PATH --review-exception REASON` provides the same manual/local
route. A separate intent review or explicit exception accompanies each plan.
Inspect its complete Markdown preview, then invoke the displayed short
`do NUMBER` response. Options, apply-only, and apply-and-continue have distinct
component-scoped numbers and full command expansions; Tab offers their
descriptions. `actions` lists them and discovers existing authenticated plans
without inference. Numbers are retained, not recycled; stale or tampered
commands are refused, never redirected. The advanced
`apply PLAN_ID --approve SHA256 [--continue]` remains available. Apply calls no model and
creates no Git commit. It validates frozen inputs, owns queue metadata and
reopens only the selected resolved pause with approved prerequisites wired first.
For a delivery task, `--continue` selects only that task. If remediation is
scheduled as a separate prerequisite, run it by its public ID before retrying,
or run the component to advance all ready tasks. When a contract failure pins a
test suite, corrective implementation runs before the pinned assertions are
reverified; new public-test authoring waits until that reverification succeeds.
Changed inputs invalidate staged approval; interrupted application fences ordinary
writers until the exact command completes. Withdrawal archives the full explicitly
selected uncompleted dependant closure with reasons, never fake completion.
Unknown attempts still require recovery. See GUIDE.md's decisions and blockers
section and maerg/CONTRACT.md for the strict native JSON version-1 draft.

With shell component focus active, component arguments are visibly prefilled
in the editable buffer when their position is reached. Delete the inserted
argument to choose another component; task-ID completion then follows it.

## 5. Context resolution rules (normative)

1. `resolve_project(explicit)`:
   - explicit `PROJECT_DIR` given: resolve it against the current directory;
     the command proceeds as today (a missing `kvist.toml` yields the
     existing `ProjectConfigurationMissing` error).
   - omitted: walk upward from the current directory, at most 32 levels, to
     the nearest directory containing a regular `kvist.toml`. Found → that
     is the project root. Not found → error:
     `not inside a Kvist project (no kvist.toml found above the current
directory)` with hint: `run 'kvist init <DIR>' to create a project,
or pass an explicit PROJECT_DIR`.
2. `resolve_component(project, explicit)`:
   - explicit: normalize exactly as before (relative to the component root;
     `.` selects the root component; absolute paths outside the project are
     rejected).
   - omitted: let `cwd` be the current directory.
     - If `cwd` is not at or below the project root: error naming the
       resolved project and hinting `cd` into a component or passing an
       explicit COMPONENT_DIR.
     - Let `rel` be `cwd` relative to the component root, when possible.
       Select the deepest discovered component whose path equals `rel` or
       is an ancestor of it. If none: if the root component `.` is a
       discovered component and `cwd` is at or below the component root,
       select `.`; otherwise error listing the known components.
3. `kvist` with no arguments: resolve the project with rule 1 (omitted).
   Success → render the overview and a footer: `tip: run 'kvist help' for
all commands`. Failure (not in a project) → print the top-level help
   with exit status 0.
4. The interactive shell's `cd [COMPONENT]` sets the effective working
   directory of subsequent commands for the normal CLI context rules.
   The editor can complete an explicit component for unprefixed input.
   Type or paste any `kvist COMMAND` to keep the argument list unchanged,
   or leave off `kvist`. Both forms use the same parser and command handlers.

## 6. Output and guidance rules (normative)

1. Every Kvist domain error that arises from project state (not parser
   syntax) ends with a blank line + `hint:` + the concrete unblocking
   action, where one exists. Hints name real commands and, where needed,
   the exact component path involved. An invalid `task transition` reports
   the legal transitions from the current state plus a pointer to
   `kvist help task-states`.
2. `kvist status` never shows a non-current project state bare: all three
   formats list every non-valid root artifact with its exact reason and a
   concrete action (`kvist init` for uninitialized projects, `kvist repair`
   for normalization and proposed salvage/reset recovery).
   Per component, the overview and text forms show state, document validity
   summary, task progress, next ready task, and an **Action** line for every
   non-current state. Stale components additionally list
   each changed document (expected vs observed revision) and a diff hint.
   Blocked components list each blocked task with its full first-line
   `blocked_reason` and the exact non-executing reopening command
   (`task transition … pending`, with an incomplete-dependency count when
   applicable); awaiting-decision tasks are listed with a
   pointer to `kvist help task-states`.
3. Gating success messages chain to the next lifecycle stage
   (`accept` → `task next`; `run` → `task log` / `task finalize`;
   `approve-policy` → `task run`).
4. Nothing may require a TTY on the non-interactive path: no pager, no
   prompts; confirmations degrade to a clear failure with the command that
   expresses the intent explicitly.

## 7. Non-goals

- No new persistent state: resolution is derived from the filesystem on
  every invocation; nothing is cached.
- No project auto-detection beyond the `kvist.toml` marker: Kvist still
  never searches _sideways_, and an explicit path always wins.
- No change to durable artifact schemas, queue semantics, sandboxing, or
  VCS policy. This design changes the surface, context resolution, and
  guidance only.
- No aliases: if two commands would be convenient, the answer is better
  context resolution, not a second verb.

## Proposed Krona-era CLI and Bark scope

**Status:** The [Krona launcher](krona-mcp.md) and `kvist bark` split is
implemented. The selector redesign below remains proposed; it is not current
command syntax. Keep CLI effects and report contracts independently
testable. Migrate the parser, completion, diagnostics, printed commands and
examples together when the new grammar is accepted.

- Use `-c`, `--component COMPONENT` and `-t`, `--task TASK_ID` where a
  command targets a component or task. Accept order-independent selectors
  before, between or after command words until `--`, with validation
  against the final command; do not silently ignore unsupported flags.
  Keep actual payloads such as a plan ID, reason, attempt, or component
  creation path separate from target selectors. Audit existing short and
  long options for collisions, notably `import --component` (a source
  selector, not local focus); give conflicting options a distinct meaning
  and spelling in the accepted grammar. Support ordinary quoting and
  `--option=value`; never rewrite a pasted command or parse tokens beyond
  `--` as selectors.
- Resolve component scope from **explicit flag → Bark focus (in Bark
  only) → enclosing component in the current project**, where the operation
  admits contextual selection. Otherwise use the documented project scope
  for project-wide reads, or report a missing target. `.` explicitly means
  the root component when one exists. A task ID belongs to one component;
  never search sideways for a match or let a task selector override an
  explicit component. Commands that need deliberate target identity can
  require an explicit selector on the noninteractive path.
- In **Bark**, `cd COMPONENT` sets visible component focus; a dedicated
  `cd` with no argument returns to project focus. An explicit `-c` overrides
  that focus for one command and does not change it. Remove editable scope
  prefill; hand the resolved selectors to the same typed parser/dispatcher
  and show the effective scope for completion and previews. Defer sticky
  task selection: a disappeared or completed task is a poor invisible
  default for a write. Offer completion and history for `-t`; a command
  expecting one task must not guess when it is omitted.
- Keep `--component` singular. Allow repeated `--task` only on commands
  explicitly designed for a task set, starting with read-only inspection;
  prefer repeated flags to comma splitting. Require one resolved component
  for a set, reject duplicate, ambiguous or unknown IDs before dispatch,
  and use the command's documented queue/dependency order, not flag order.
  Keep single-task commands strict; no batch mutation or implicit fan-out
  until its own exact approval, partial-failure and recovery rules exist.
- For component-wide work, a resolved component with no task means the
  command's documented component-wide operation. If `task run` has no
  resolved component or task, require deliberate project-wide selection
  (proposed `--all-components`); don't widen a run when context is missing.
  An explicit `--all-components` overrides contextual defaults but
  conflicts with an explicit `-c` or `-t`. Present the resolved scope before
  protected or broad effects. Noninteractive commands still use explicit
  arguments and existing exact approval mechanisms, not interactive prompts.

Example target forms (after the change):

```text
kvist -c maerg task run -t inbox-tests
kvist task run --component maerg
kvist task run --all-components
kvist task log -c maerg -t inbox-tests
```

In Bark, after `cd maerg`, `task run -t inbox-tests` targets the same
component as the first example. Bark opened with `Ctrl+B` or `kvist bark`
uses the same parser and completion. Explicit commands and redirected
invocations retain finite output. Any eventual native Krona controls must
target the same typed identities without interpreting transcript text as argv.

Before delivery, cover all accepted flag positions, aliases for the long
and short forms, `--`, paths with spaces and command names, missing values,
repeated/conflicting selectors, CWD and Bark precedence, overrides that
leave focus unchanged, project-wide guards, and non-TTY output. Verify the
chosen normalized grammar through both shell completion and generated
next-step commands, not just parser unit tests.
