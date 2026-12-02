<!-- kvist-contract-version: 1 -->

# Skott — Contract

The interactive renderer also accepts a caller-provided viewport and cursor
ownership flag. Embedders can reuse the standalone transcript, status, menus
and multiline prompt without taking over the terminal or running a second
event loop.

## Native Cargo cache resources

Under ADR 0020, Rust resources use `dependencies::rust::cache`: `home` selects
explicit operator `CARGO_HOME`, otherwise `HOME/.cargo`; process-free `view`
observes available native data, not integrity or implementation attestation.
Available approved `registry` and `git` roots are mounted read-only at
`/rust/cargo-registry` and `/rust/cargo-git`, respectively, never the whole Cargo
home. Host configuration, credentials and cache administration are not mounted.
Private sandbox Cargo administration owns locks, usage state and configuration,
with sandbox-only links to those data mounts. No package copying or inventory,
stale vendor receipt gate, source replacement, automatic fetch or host fallback
is added. Live root topology refreshes at the next tool. Missing material is an
offline dependency-using Cargo error, not compiler unavailability.

`--vendor` now explicitly provisions the native cache through `rust::cache::provision`;
`--check` uses process-free `sources` canonical catalogue observations and shared
`admit` for otherwise unmapped Git/alternate sources. Admission runs bounded
literal `cargo metadata --offline --locked --format-version 1 --all-features`
through explicitly selected host Cargo, validating exact locked identities and
native manifest roots. It cannot acquire sources or mint a receipt; missing or
unsafe mappings fail nonzero. Such admission failure does not gate workspace
execution or independently available tools.
Existing locked material is reused,
`--offline` permits cached-only explicit acquisition, and `--force` requests
explicit provider reconciliation. These operations do not publish project vendor
trees or overwrite project Cargo configuration. Shared vendor export helpers are
not this Skott operation. Generic System/Authoring requests retain denied network,
read-only compiler/runtime grants and existing writable/context boundaries.
Workspace Cargo remains offline without forced `--locked`.

## Live workspace policy (ADR 0019)

This user-directed consumer contract supersedes the older file-size/frozen
resource policies in the sections below. Native regular files have no size
quota; tools stream input and paginate output. Ordinary read continuation does
not add a revision precondition. Explicit `expected_sha256` is optional for
read/write/edit/append/patch; exact matching, atomic writes and lost-update
protection remain. Large-file search exposes resumable scan offsets in addition
to collected-result pagination, never implying complete unscanned coverage.

Host changes to installed tools, project locks, native sources and selection
are legitimate. Existing mounts expose live data; changed
mount topology and generated configuration refresh on subsequent tools without
a restart or drift error. Workspace Rust uses available installed/read-only
resources without an application manifest or reader lease prerequisite. Cargo
is offline, but locked resolution is caller-selected, not forcibly injected.
Native Cargo source metadata remains a language-tool requirement, not isolation.

The workspace requests no process file-write cap. Operator-added shell filters
remain supported; default command substrings and recursive host-side symlink
scans do not substitute for OS grants. Read-only system resources, outside-write
denial, read-only native dependency data, private scratch, network policy and
bounded working memory/output/process supervision remain.
Missing/unusable native source material affects actual
dependency resolution, not installed compiler/version/local-path operations.
Project Cargo configuration remains workspace data consumed by Cargo, not a
source of additional host grants. Host Cargo configuration is not copied into
private administration. Invalid/unreadable project configuration remains a
Cargo-local failure, not a reason to hide the installed compiler. No default
source-replacement configuration or empty directory-source fallback is emitted.
Named host registrations, including custom/linked toolchains, are supported
when their resolved roots are outside the writable scope. No model-supplied
host path becomes a grant. Auto Rust can become available after host provisioning
on a subsequent invocation; explicit Off remains Off.
Workspace selectors are resolved before effects. A selector slot inside the
selected writable scope cannot steer later host grants: subsequent calls use
its canonical directory origin instead. Operator-controlled selectors outside
the writable scope may steer later invocations. Ordinary directory contents
and host replacements remain live; this is grant-origin authorization, not a
frozen workspace snapshot.
The trusted Rustup launcher may be a system or host-home installation outside
the write scope. Only that executable is granted read-only at `/rust/rustup`;
host HOME and Cargo credentials are not mounted. Workspace wrappers and the
`rustup` PATH facade use that live file view.
Host tool/registration/extension selectors must be operator-controlled outside
the write scope before canonicalization; an inside selector cannot authorize a
new outside executable or mount. Unusable optional extensions are diagnosed and
omitted, not used to disable the compiler. Workspace Rust On/forced requests
also retain independent tools when unavailable, with honest diagnostics rather
than advertising a compiler that is absent; cancellation remains terminal.

## Offline dependency provisioning

`skott --vendor [--cwd DIR] [--check | --offline] [--force]` acts on DIR or the launch
directory and exits before loading application/model configuration or starting
the UI. No configuration-derived workspace participates:
configuration/run options conflict with this operation. It requires an existing
Cargo.lock and supports Rust only in this delivery.

The operator command is explicit host package-management authority: Cargo may
read project/user source configuration and use network sources. It is not a
sandboxed agent command. `--offline` asks Cargo to use cached material with
`--locked --offline`; it is not OS network isolation. Canonical `--check` starts
no process, writes no files and requires no provider or Rust installation.
Git/alternate-source `--check` may use disclosed bounded host Cargo metadata,
reading host configuration and updating native cache administration or extracting
cached archives. It never downloads, compiles, changes the project lock or mints
the native receipt. It needs an installed selected Cargo only for this admission.
Missing sources or unsafe mappings fail explicitly.
No automatic fallback/retry,
toolchain installation, lock resolution or model-requested acquisition occurs.

The common provider is `roetter/CONTRACT.md`. Dependency data remains in the
operator-selected native Cargo registry/Git roots. Complete material is reused;
explicit missing-only provisioning does not overwrite project `.cargo/config.toml`.
The shared provider retains only small native operation/lock-bound receipt metadata
under project `.kvist`; `.kvist/cargo-cache.json` contains only `schema_version`
and `lockfile_digest`. Matching recorded lock admission is not current source
presence, origin integrity, runtime readiness or source-content attestation.
Diagnostics identify scope, recovery and `skott --vendor --cwd DIR`; no raw package-manager output
or credentials are printed. `--force` explicitly reconciles native receipt
metadata without rebuilding complete reusable material and conflicts with
`--check`. Both applications read the optional shared
`.kvist/vendor.toml` limits, not model configuration. Cargo's own checksum
metadata remains necessary; no independent file inventory is required.
Runtime mounts present native registry/Git roots read-only without copying package
contents or exposing a whole Cargo home. Runtime consumption requires no shared
reader lease, receipt or lock-digest gate.
Host edits remain live and replacement nodes/configuration are refreshed on
subsequent tool boundaries without restart or automatic replay.
Installed Rust resource preparation has a 180-second cooperative budget;
per-tool request preparation and execution retain their separate limits.
Readiness is metadata coherence/presence, not independent source integrity or
archive/Git attestation. Cargo reports source/checksum failures when used.

## Standalone configuration bootstrap

`skott --init-config` creates `skott.toml` in the current directory and exits.
`--cwd DIR` selects the project directory for initialization; `--config PATH`
selects a different destination (relative paths remain process-relative).
The parent directory must already exist. Existing files, directories and links
are never replaced. The complete file is published atomically with private
permissions; no provider discovery, qualification, tool execution or UI starts.
Without a model selection the file is a commented starter: run `skott --setup`
and set `default_provider`, or fill in the commented native model example.

`--init-config --model NAME [--registry PATH]` references one enabled native Sav
profile. The generated registry table retains only that name, sets its fallback
binding, and names the absolute source registry path; `default_provider` matches
the selected profile. Facts remain in that registry and are reloaded at startup.
An explicit registry during initialization requires `--model`; invalid, disabled
and external-agent selections fail before writing. This is reference-based
reuse, not import of another application's configuration or authority.
Generated configurations omit `working_directory`: normal execution uses the
launch directory unless configuration or `--cwd` explicitly selects another.

Missing-config diagnostics explain `--init-config`, `--setup`, and shared-profile
reuse. An explicitly absent `--config` file is never silently created or replaced.
Existing discovery precedence and configuration workspace semantics are unchanged.

Exact-root native reads/discovery map `/workspace` to the prepared host grant
without adding a trailing separator; strict canonical-path validation remains
unchanged for model input and nested paths.

## Shared registry configuration (ADR 0015)

`--setup [--registry PATH]` runs shared Sav setup before loading any Skott
configuration. `--registry PATH` explicitly overrides the registry used during
normal configuration loading. `[registry] path = "..."` is resolved relative to
the Skott configuration file; `profiles = ["NAME"]` restricts available named
profiles (otherwise all enabled profiles are retained). Shared profiles are
referenced, not copied. Local `[[models]]` remain explicit overrides, parsed and
validated using Sav's native model representation; duplicate shared/local IDs
are rejected. `Config.shared_profiles`/`shared_profile` expose pinned native
and external definitions; only native profiles enter `Config.models`.
Optional `[registry] default_model = "NAME"` is an application-local fallback
binding to one retained native shared profile of `default_provider`; it marks
that entry as the provider default without copying backend facts. Unknown,
filtered, external or wrong-provider defaults are rejected. It never overrides
explicit selection or an interactively discovered loaded model.
External-agent profiles are not native transports.
`--import-kvist` and `--kvist-config` are retired, without migration.

## Interactive startup and shutdown

The provider's advertised serving context wins over a CLI or profile hint.
On unsupported or temporarily unavailable metadata, the CLI hint wins over
the profile hint. A rollover continues the submitted task without a terminal
result between conversations. When recording, the next prompt identifies the
previous `session.json` and explains its relative message paths. Private
records outside the workspace are not exposed by new sandbox grants.

The prompt is editable while model, toolchain and serving-capacity discovery
run in the background. Submissions wait for validated startup resources and
model selection. CLI and interactive model choices take precedence over late
discovery results. Startup shows short toolchain and model/context summaries;
exact resource identities remain in private journals. Initialization errors
remain visible without permitting unvalidated execution. Quit restores the
terminal before joining cancelled work, and queued prompts do not start after
shutdown. llama-server router discovery uses read-only loaded status from
`GET /models`, not the router's own identity from `/props`.
Outstanding discovery never replaces live session status. Initial prompts that
exceed the dispatch limit remain in the editor for correction. Advisory language
detection uses bounded root-manifest/ignore inspection; invalid ignore files
produce a diagnostic and retain raw-manifest advisory detection.

## Prompt steering

### Optional private execution controls

`--allow-control` explicitly enables a private local control socket for
interactive or headless native execution. It conflicts with `--no-logs`,
`--allow-host-execution`, setup, attachment and model listing. The endpoint
allows only guidance to an active task and cancellation of that active task;
idle or late requests are rejected and cannot enqueue a replacement task.
Acknowledgements correlate IPC request IDs and identify accepted runtime
guidance IDs without claiming delivery.

The capability path appears only on operator stderr (headless) or in the live
operator UI (interactive), never model context, runtime event output or durable
journals/transcripts. The socket must be outside the writable workspace.
Controls require private durable logs outside that workspace, including through
existing ancestor aliases. Interactive opt-in without `--log-dir` uses the
private state-directory default used by headless mode; ordinary interactive
logging behavior is unchanged.

`tui::run_with_controls(config, overrides, allow_control)` and
`headless::run_with_controls(config, overrides, json_output, allow_control)`
provide explicit library opt-in; existing `run` entrypoints default to disabled.
`SessionHandle::enable_controls()` owns one idempotently created endpoint and
requires a recorder; custom embedding hosts must additionally enforce their
execution and private-log boundaries. Worker exit, shutdown or handle drop
removes its endpoint. Headless completion removes its endpoint before returning.

When a user submits a prompt while an autonomous task is running, the submission
is treated as steering guidance for the active task rather than a replacement
task. The original task objective, conversation context, completed filesystem
effects, and observed tool results are preserved. The worker's shared Sav
mailbox, not a potentially stale UI `running` flag, atomically classifies
submission against task completion. Guidance interrupts provider generation or
bounded backoff, never an executing tool. Remaining stale tool calls receive
paired not-executed results before ordered guidance enters the next request.
The session is not replaced. Delivered guidance renews the unattended turn and
generation-attempt allowances; explicit task time/token charges and repeat
protection do not reset. Undelivered guidance is dropped on task termination, never
converted into another task. A submission after the completion boundary is a
new task.

The UI shows correlated accepted, interrupting, and added-to-model-context
states. Pending startup and runtime submissions are bounded to 32 messages and
1 MiB; guidance messages are at most 64 KiB. A rejected interactive submission
is retained in the editor. Pending guidance can be edited/withdrawn through the
library control capability before claim; there are no TUI edit/withdraw
shortcuts in this delivery. Cancel ends the prompt, while new session and quit
shut down its worker and discard queued work. A model/effort selection during
active work applies to the next idle task; submitting guidance cannot silently
replace that worker.

`skott::Skott::run_controlled` and `start_session_with_controls` accept the same
cloneable `ControlMailbox`. `start_session` creates a private default mailbox;
`SessionHandle::controls` exposes its in-process capability and `PromptSender`
returns a typed task/guidance receipt. Tools, sandbox authority, session
recording and application error adaptation remain Skott-owned.

## Run reliability extension

The executor bridge forwards host-validated `ProgressEvidence` to shared
tool protection. Native filesystem mutations report progress only when their
observed bytes/revision change; no-op writes and successful shell output cannot
claim a mutation. Generic embedding executors default to no evidence.
Repeatable discovery and actual read results participate in bounded stagnation
detection without suppressing changed revisions or advancing pages.
Progress observation must correspond to the execution being consumed; ambiguous
identical pending observations fail rather than falsely claim state change.
Revision observation remains inside pinned workspace scope and rejects detected
rebinding with reconciliation guidance. Cancellation is checked around bounded
revision reads; kernel filesystem I/O remains cooperative, not forcibly timed.

Native repetition detection and two-correction-per-prompt recovery are shared
Sav mechanisms. Progress clears streaks but cannot replenish corrections;
guidance/compaction retain spent allowance. A stalled prompt fails explicitly
without an invented answer. Detection has Sav's bounded heuristic windows,
not universal semantic guarantees.
`Skott::with_generation_loop_detection(false)` provides the same explicit
host-owned intentional-output exception as Sav without changing tool protection
or budgets. Native detection otherwise defaults on.
Repeatable file/discovery tools remain observable but are not exempt from
unchanged-result detection. Fresh native page metadata and digest-bound
mutations provide progress evidence; arbitrary shell output never proves a
filesystem mutation. Reverification after relevant changes is allowed.

Interactive/headless events and private records expose recovery, categorized
tool failure, effect certainty and resource-specific termination. The operator
receives the failure cause and safe next action without needing a journal
first. Cancellation can wake a full worker event channel. External-agent
execution reports that its internal loop is opaque, native steering/detection
are unsupported and completed effects are not rolled back or replayed.

The adapter renders shared `ToolFailure` category, effect certainty and safe
next step; a failed result never receives a success checkmark. Private structured
and readable records retain bounded stderr and typed resource identity.
Cancelled full-channel producers terminate cooperatively without requiring
shutdown or consumer drainage; failed terminal delivery is explicit, not a
silently dropped success. Terminal state is still visible when the UI resumes.
Failed native read validation retains the completed executor outcome before
reporting observation failure. Executor errors after possible dispatch report
possible effects rather than claiming "not executed".
`--disable-generation-loop-detection` is an explicit native intentional-output
exception, retaining tool protection, budgets and authority. External profiles
disclose that this native capability and steering are unsupported.
Explicit host shell execution materializes separately rendered script context
literally and passes its real staged path to the shell; long scripts cannot
lose their content or reference an unstaged `/context/0`.

Models may declare `context_limit` and `response_reserve`. CLI values take
precedence; otherwise context is discovered for the selected provider/model,
and generation reserves up to 8192 tokens, at most one quarter of a small
window. Unknown serving capacity fails explicitly rather than assuming 8192.
Capacity discovery is local model transport, not sandbox tool networking.
Startup reports the resolved context/reserve and their provenance; model
switching resolves them again.

Before effects, a `length` generation may be regenerated up to the configured
attempt budget with a doubled reserve when the complete request still fits.
Partial output is provisional and never executable. All attempts share prompt
wall/token limits. Final answers require an ordinary complete stop.

Compaction preserves outstanding user requests verbatim until a successful
answer ends that task, uses a 75% trigger and capacity-based retention target,
and labels summaries as lossy history. Tool previews bound serialized cost and
mark binary/truncated content. Advancing native reads may repeat; terminal
reads and opaque/effectful actions retain a finite repeat breaker with
consecutive-stall reset on a successful distinct action.

Native search/discovery default to excluding generated dependency/build/VCS
and runner-log directories, expose `include_generated` to include them, and
accept bounded literal `file_pattern` filtering. Search additionally accepts
a regular-file scope. Results identify excluded and incomplete coverage; direct
reads remain bounded and mutation link restrictions are unchanged.

Rust resource selection occurs on the host before tools and consumes only
installed resources. The effect sandbox receives a validated concrete
toolchain and native dependency data read-only, with private scratch and denied
network. It never receives the user's home, rustup settings or credentials.
These resources are not maerg task approval or compliance evidence.

Prepared PATH Cargo resolves dependencies through read-only `/rust/cargo-registry`
and `/rust/cargo-git` mounts of selected host data roots. Build output is written to
`/workspace/target` in the writable workspace and persists across invocations;
Cargo administrative state, HOME and rustup selection settings remain
invocation-local scratch. Private Cargo-home links target only those sandbox
data mounts; host configuration, credentials and cache administration are not
exposed. Data views remain live, without modifying host cache or sibling project files.

Journals retain bounded notices and request estimates, nullable provider usage,
capacity provenance and terminal failures. Readable terminal records use
per-prompt turns/time, identify unavailable usage and include the failure.

## Runtime hardening extension

The pre-release API has no compatibility or migration promise.

`skott --headless PROMPT` runs without a terminal. `--json` selects
NDJSON envelopes `{schema_version: 1, sequence: N, event: ...}` with a final
run-summary event. Human diagnostics go to stderr. Headless mode requires
logging and uses the same model selection and execution scope as the UI.
`--allow-host-execution` bypasses Galla; host mode cannot expose private
operator controls. Neither path invokes Maerg's protected task broker.
Neither interface authorizes maerg tasks or creates canonical evidence.
The workspace remains fully writable; protected task execution must use the
maerg's narrow broker, never this workspace shell.

`--response-reserve TOKENS` sets the initial generation reserve; absent values
use per-model configuration or a window-aware default. `--max-run-secs SECONDS`, `--max-run-tokens TOKENS` and `--max-turns N`
are optional positive native limits; neither scope has a default turn cutoff.
The turn cap counts model requests since the last delivered human guidance;
wall time and estimated input/reserved-output tokens cover the entire task,
including retries and steering. Each subsequent idle prompt starts fresh limits.
Per-request deadlines and stall protection remain. `--max-results N` is an
optional positive cap across a Skott invocation: count only completed nonblank
answers, not intermediate requests, tool results, incomplete runs, failures
or cancellation. The UI presents the final answer and exits without starting
queued prompts at the cap. Headless mode still handles at most one prompt.
The top stats include `compactions N` even at zero and after context utilization
falls; the count spans tasks in the same conversation and resets with a new
session. Progress events expose the same count. Log budget metadata uses `null`
for absent caps. Shared live journals rotate into ordered 64-MiB segments,
without a total run-size cutoff.
The context limit must be greater than the reserve. Every model request
is preflighted using complete canonical serialization and byte-aware heuristic
accounting, and carries the current attempt's explicit provider output bound.
Oversized immutable/current context is a typed failure before I/O. Compaction
preserves system instructions, the current user goal, and complete
assistant/tool-result groups; summaries are explicitly lossy and nonbinding.
Combined model-facing stdout/stderr and result metadata fit a single bounded
preview; omitted bytes are marked, and every result includes process status.

Recorder operations return `Result`; dispatch acknowledgment precedes effects.
The local journal has a versioned envelope and records content-derived action
identities, process flags, and an explicit disposition, without claiming
filesystem mutation from stdout. Arguments are represented by their hashes and
shape, not raw values. Private transcripts may contain user/model/tool text and
are not guaranteed secret-free. Files are created with no-clobber/private
permissions and are synchronized at dispatch and terminal boundaries.
Session-start metadata identifies the execution scope, workspace, policy digest,
context limit and prompt budgets. Missing library-supplied metadata is explicitly
unspecified. The UI persistently labels sandboxed or HOST UNCONFINED execution;
host-mode model instructions do not promise sandbox confinement.
Required headless logs must be outside the writable workspace. Startup/output
failures may prevent the final NDJSON envelope. A dispatched
call without a result is an unknown effect; there is no automatic replay/resume.

`RunSummary` exposes answer, turns, executed tools, cancelled/exhausted flags
and an optional failure diagnostic. Only a normal `stop` with no tools supplies
a final answer; exhausted/unexpandable length, filtering, unknown finishes, duplicate call IDs and
invalid finish/tool combinations fail without tool execution. Rejected tools
are nonterminal notices with paired error results. Cancellation/budget limits
close every pending call with an explicit not-executed result. Retries receive
distinct attempt notices; partial streamed text is provisional. All waits and
attempt deadlines are clipped to the prompt deadline.

The registry exposes `shell`, `read_file`, `write_file`, `list_dir`,
`find_files`, `search_files`, and `edit_file`, in that stable order.
`read_file` accepts byte `offset` and bounded `limit`; it returns text, digest,
and next-offset metadata. `list_dir`, search and discovery return bounded,
deterministically sorted pages. `edit_file` requires `path`, `old_text`,
`new_text` and `expected_sha256`; it performs one exact replacement only when
the file's digest matches. A stale/no-match/multiple-match result changes
nothing. File tools use the separately installed `skott-toerne`
Rust helper, mounted read-only outside the writable scope, and private
read-only payload grants. No model-selected path or call ID is used for host
staging. Mutation paths are canonical, confined, and non-link. External
writers are not participants in a transactional lock; preimage checks detect
stale content but do not promise atomic compare-and-swap against arbitrary
external writers.

## Repository-only performance diagnostics

The `test`/`test-profile` recipes, normal nextest runs and workspace CI jobs
automatically discover `.config/nextest.toml`; local `msrv` retains Cargo's runner. Existing whole-pool
trials retain exclusivity; scheduling priority is not additional authority.
The repository sandbox trial builds beneath
`/workspace/target/repository-trial`, not the enclosing Cargo target.
`tools/profile_tests.py` is opt-in developer tooling, not a Skott CLI or
library API. Its invocation, private report format and interpretation limits
are documented in `tools/README.md`. It does not certify performance,
compliance or the absence of deadlocks.
About-dialog Git/build metadata is retained; rebuild-input discovery supports
linked worktrees and exported sources rather than assuming a crate-local `.git`.

## Independent review extension

`skott --headless PROMPT --review` appends a single independent review
phase to a successful run. The review is a second, completely fresh session —
new conversation, new model context, new private journal — that receives only
the review system prompt, the original task prompt, the implementation run's
final answer, and the workspace. It receives no implementation transcript,
summary, or compaction history. A run whose disposition is not `completed`
skips the review with a diagnostic note.

The `[review]` table configures the phase (all keys optional; the phase is off
unless `enabled = true` or `--review` is passed):

```toml
[review]
enabled = true                 # phase off by default
model = "reviewer"             # reviewer model id; defaults to the implementation model
thinking_effort = "high"       # reviewer thinking effort; defaults to the session default
apply_fixes = false            # allow the reviewer to edit files after assessing
max_turns = 200                # review turn cap (1..=500)
on_failure = "warn"            # "warn" | "fail" when the review run itself fails
```

`model` MUST name a configured `[[models]]` id and MUST NOT be written to the
configuration file. `--review-model <ID>` and `--review-apply-fixes` override
the configuration for one run; `--no-review` disables the phase for one run
regardless of configuration.

The review executes under the identical sandbox request shape, grants, and
network denial as the implementation run. In the default assess-only mode the
native write tools (`write_file`, `edit_file`) are not advertised to the
reviewer; the shell remains available so the reviewer can build and test, and
any shell write in assess-only mode is a reportable deviation, not a granted
capability. With `apply_fixes = true` the full tool set is advertised and the
reviewer MUST assess first, fix, re-run builds and tests, and report both
states.

NDJSON adds two ordered events around the phase: `review_start` (reviewer
model, implementation model, mode, budgets) and `review_summary` (`disposition`,
`verdict`, `findings` as bounded `{severity, category, file, summary}` entries,
`fixes_applied`, `tests_passing`, `assessment`, `report_parsed`). Plain output
prints the implementation answer and then the assessment text. A review
failure under `on_failure = "warn"` (the default) leaves the implementation
disposition and exit status unchanged; under `on_failure = "fail"` the process
exits unsuccessfully after reporting it.

Review journals are named with a `-review-` marker in the record stem, are
private and no-clobber, live outside the writable workspace, and their
metadata records the implementation model, the reviewer model, and the mode.
The review is advisory: it authorizes no maerg task, mints no canonical
evidence, determines no compliance, and its report is not an acceptance
receipt. The implementation answer embedded in the review prompt is untrusted
data. The phase adds no persistent state beyond the journal; reruns review the
current workspace and are never resumed or cached.

## Boundary and ownership

This document defines Skott's public API, configuration, command-line interface
and sandbox request. Skott owns presentation and workspace tools, not protected
maerg task authority. Private algorithms live in `DESIGN.md`.

### Independent diagnostic inspection

With an explicit `--control SOCKET`, terminal inspection enables `c` to request
cancellation and `g` to compose guidance (Enter queues, Escape discards).
Acknowledgements remain queued/rejected, not a claim of model delivery.
Without that capability the same keys confer no control. Closing the viewer
never implicitly cancels execution.

An explicitly selected shared external-agent profile without session support
is a different backend,
not a native model. `--model NAME --allow-host-execution "PROMPT"`
supports a terminal-owned, acknowledged **HOST UNCONFINED** opaque CLI run.
Sav supervises its complete command once without a shell or automatic retry;
the provider owns its internal loop. Mandatory private bounded journals support
inspection and owner cancellation. Skott does not claim native tool, context,
token or turn control over that CLI. Native-only overrides and headless runs
are refused for the opaque backend. Protected Kvist tasks still refuse it.
An external profile is never auto-selected from a model catalog.

External-agent live steering is not implemented: agents that cannot accept a
correlated in-run message are not given invented stdin protocols. Native
guidance and separately authorized protected-task controls remain supported.

### Sandboxed external-agent session (proposal `sandboxed-external-agents`)

Select a shared Copilot or Gemini profile with `--model ID` or the normal
model picker, with or without an initial prompt. Enabled profiles saved by
`--setup` are available even if Skott uses inline native models, subject to
registry filtering. A local ID cannot override an enabled Copilot profile
in the resolved registry, even if the profile is filtered out. Skott uses the
configured executable and model, not the registry's one-shot argv template.
ACP passes the prompt over stdio. Shared Copilot launches ignore inherited
offline, model, and custom-provider environment overrides. Selecting a profile
never grants authority.
`--allow-host-execution` selects where agent effects run, not the model or
provider. Without it, a shared profile runs its provisioned ACP effect
runtime in Galla, with only model input/output relayed to the provider.
With it, shared Copilot and Gemini profiles run the selected executable and
model in non-interactive prompt mode unless `--acp` is also supplied.
Explicitly provisioned ACP-only adapters still use ACP. `--acp` requires
`--allow-host-execution` and does not change model or grant permissions.
Missing runtime, unavailable provider, authentication failure, or mismatched
model fails the selected run; transport is never switched after failure.
To run a standalone
external agent, configure `[external_acp.ID]` with an installed executable, literal arguments, its
SHA-256 identity, and an approved local inference endpoint if needed.
`--max-results N` is an optional positive count
of successful completed answers for the invocation (headless submits one
prompt). There is no default completed-answer limit.

Host prompt mode starts one bounded process per submitted prompt, without
resume, native steering, or retries. The prompt is a literal argv value
visible to local process inspection. Copilot is given approvals for built-in
edits under the canonical workspace and for `cargo build`, `cargo check`,
`cargo clippy`, `cargo fmt`, and `cargo test`. These are
Copilot command-family rules, not an operating-system sandbox or argument
validation. Skott does not pass blanket approval, trust overrides, or
registry-provided flags, and removes Copilot's ambient auto-approval and
assisted-approval switches. Gemini uses its `auto_edit` policy without
bypassing trust. Provider configuration and organization policy still apply;
tools needing additional approval can fail. A reported Copilot tool
permission denial leaves the run incomplete even if the CLI exits zero.
Skott records only redacted metadata and does not count failures toward
`--max-results`. Copilot tool progress and assistant messages come from
JSONL; Gemini supplies a final JSON response.

A sandboxed external-agent session is a first-class path,
distinct from the opaque host runner and the native loop. Skott places the
Copilot CLI itself, its built-in file tools and every local subprocess, inside
a Galla sandbox and drives it through Sav's ACP session backend. Skott owns
the workspace grant, the inference channel, presentation, and operator
controls; Sav owns protocol, mapping and lifecycle; Galla owns the namespace
and reaps its descendants. The existing opaque host runner and the native
loop are unchanged.

Provisioning is explicit and versioned: Skott resolves the actual Linux
executable/bundle (including interpreters and libraries), records the observed
version and runtime identity, and never installs, auto-updates, or acquires
dependencies on run startup. The profile pins the backend, transport, selected
model, workspace, and network policy for the run. The launch target is an
absolute, shell-free argv with sandbox-relative paths and a purpose-built
environment: private `HOME`/`COPILOT_HOME`, a Skott-supplied secret-free
provider configuration, and no inherited host tokens, credential sockets,
SSH agents, Docker sockets, or operator controls.

The workspace grant is minimized. A writable mount permits direct writes
throughout that mount; `.gitignore` and Copilot tool settings are not
exclusions. Secrets, canonical Kvist artifacts, logs, and control files stay
out of the granted tree; Git administrative state is excluded initially unless
deliberately included in a disposable scope. No host sockets or special files
are exposed through workspace grants. Project hooks, plugins, extension
servers, and user settings are not auto-trusted; the run starts with
file/search/shell tools, no remote MCP or native Copilot delegation.

Launch control is separated from payload input. Skott builds a versioned Galla
session request with bounded launch metadata passed on a dedicated descriptor
and stdio reserved for ACP. The prompt is not passed through argv. The Skott
owner holds the session and cancellation capability; Galla owns and reaps the
namespace. One-shot v1 behavior for existing tools is preserved.

The inference boundary uses a run-private relay on sandbox loopback crossing
the boundary only via an explicitly granted IPC capability. The broker binds
one approved upstream and model server-side, constructs its own request, and
adds no credentials. It allows only
`POST /v1/chat/completions`; it rejects arbitrary authorities, redirects,
payload-supplied authorization headers, and unrelated endpoints. Request and
response bytes, exchange count, and run time are bounded. The broker serves
one exchange at a time and requests one completion of at most 4,096 tokens.
Broker lifetime and cancellation are tied to the run.
The channel is usable by any process in the sandbox. It carries text, structured
function definitions/calls/results and completion metadata, not media,
arbitrary HTTP, host sockets, or credentials supplied by the harness. Text
and tool data can contain workspace content; the configured inference server
must be trusted to receive it. For a hosted profile, the provider owns remote
communication and all authentication; Kvist never supplies or receives a token.

#### Hosted provider relay

The relay is built into the Skott and Galla Rust binaries. Skott activates it
for a confined prompt with an inference grant and stops it with the prompt.
There is nothing to install or start for the relay itself. Listing or picking
a model and running it directly on the host do not start a relay or probe a
provider socket.

Configure the approved effect runtime once per provider in the active Skott
configuration. The picker ID and explicit model come from the shared registry,
not from this table. No native model or local inference server is needed.

```toml
[hosted_acp.copilot]
executable = "/usr/path/to/the/copilot-elf"
sha256 = "sha256:<64 lowercase hex digits>"
```

In confined mode the executable must be a pinned system ACP runtime for that
provider. It receives `--acp`, `--model=MODEL` and a private Chat Completions
base URL. Copilot uses its offline custom-provider transport **inside** Galla;
this is not a switch to local inference. Other compatible ACP adapters use
`OPENAI_BASE_URL` and the explicit model argument. No host configuration or
credentials enter the runtime. An opaque CLI cannot be used as an
inference-only service.

Outside Galla the selected provider serves HTTP `POST /v1/chat/completions`
on the owner-private Unix socket `$XDG_RUNTIME_DIR/skott-PROVIDER.sock`.
The runtime directory must be canonical, owned by the operator and private;
the socket must be owned by the same user with no group/other access. Only
validated text chat and function/free-form tool definitions, calls and results
pass, not caller-chosen HTTP
headers or routes. The provider must perform inference only, return the exact
requested model on each completion/chunk, and leave all tool calls as data.
It must use the provider's existing sign-in, preserve message roles and tool
call IDs, and never invoke its own agent loop, tools, or callbacks. Kvist
does not open a credential store, request a token or require another login.
Model calls may send workspace content to the selected provider and incur
charges. Socket permissions authenticate the OS user, not an account.

**Copilot availability:** the transport is implemented; no subscription
connector implementing this service is shipped. A signed-in Copilot CLI and
a runtime pin alone are not sufficient for hosted inference in Galla. A
missing or non-private socket is reported before starting the effect runtime;
loss of the provider during a turn fails the run. There is no editor
dependency, separate relay installer, or host-agent fallback. See the
[provider qualification](../docs/proposals/sandboxed-external-agents.md#copilot-subscription-qualification).

Presentation: Skott exposes the same backend in TUI and headless mode with a
scope badge. Live events show terminal-safe answer and reasoning text,
agent-reported tool titles and outcomes, and reported token/context usage
when available. Rates are not fabricated from time spent in external tools.
Private journals retain redacted observation metadata, not raw text or tool
arguments. Skott does not copy the opaque runner's raw-byte logging into
the new path. Frame sizes,
queue lengths, and total throughput are capped; protocol and stderr stay
separate. Skott denies ACP permission callbacks in both execution scopes; it
does not offer a permission dialog or grant filesystem or terminal callbacks.
Each distinct denial (method, reason and reported standard tool kind) is
shown once per prompt. All denials are journaled without raw request
arguments, titles, or paths. A denial may block part of the task even if the
agent finishes the turn. For shared Copilot profiles, a turn that ends with
Copilot's `Info: Operation cancelled by user` notice after a tool permission
denial is reported as an incomplete failure, not an operator cancellation.
The journal keeps the raw ACP stop category and records `permission_blocked`
as the run disposition; it does not consume `--max-results` or cause a replay.
Lifecycle: cancellation acknowledges, asks ACP
to stop, and enforces a deadline before tearing down the sandbox and broker.
Dropping an observer does not cancel the owner; a mandatory recording failure
does. The run reports whether the agent finished, was denied, failed, was
cancelled, or left uncertain edits. Process exit is never presented as human
acceptance or rollback. Follow-up prompts are supported at turn boundaries;
there is no persisted Copilot resume. Live steering, resume, token or tool
limits are exposed only when the selected transport implements them.

#### Named ACP launcher profiles

```toml
schema_version = 1
default_provider = "llama-server"

[[models]]
id = "local-model-id"
provider = "llama-server"
model = "local-served-model-name"
base_url = "http://127.0.0.1:8080"

[external_acp.copilot-local]
executable = "/usr/path/to/the/copilot-elf"
sha256 = "sha256:<64 lowercase hex digits>"
arguments = ["--acp", "--disable-builtin-mcps", "--disable-client-telemetry", "--allow-tool=write"]
inference_model = "local-model-id" # inline or shared native profile ID
```

Select `--model copilot-local` or pick it in the UI. A sole session-capable
external profile with no native models is selected automatically. A launcher
ID cannot reuse a configured native or imported shared profile ID, nor an
enabled shared Copilot ID. The launcher can use its own
configured local model, which Skott identifies in the transcript and journal.
This does not change the provider or model of a hosted profile.

`arguments` are literal strings; optional `environment` is a table
of explicit payload values, not host environment inheritance. Do not configure
secrets in it. Omitting `inference_model` disables the relay for a standalone launcher.
The Copilot-compatible `inference_model` needs a
literal loopback HTTP address and port and uses only Chat Completions.
`skott --headless --config CONFIG --model copilot-local --cwd WORKSPACE PROMPT`
runs the isolated launcher with mandatory private logging. Add
`--allow-host-execution` only to explicitly run on the host without starting
Galla. For a named launcher, a configured inference endpoint is then used directly.
Host mode can stop the launcher process group but does not contain detached
host subprocesses.

The standalone local inference server must serve the model locally, not proxy to another
service. It must already be running; if the relay cannot connect, Skott
ends the prompt, reports the local endpoint, and does not fall back. Supply
an owner-private disposable workspace containing only files the agent and
local model may see or change. Logs go outside it; dotfiles, controlled
component artifacts, symlinks, hardlinked files and special files are
refused at preflight. Existing operator data must not be copied there. Do not mount
other filesystems inside the workspace or modify it concurrently from the
host. The installed ELF and its canonical system ancestors must be root-owned
and not group- or world-writable.

Each ACP prompt starts a fresh process/session. There is no persisted resume,
native live guidance, or unconfined fallback. The sandboxed launcher does not
inherit model credentials. The terminal
command accepts Ctrl-C (exit 130 when cancellation and teardown succeed);
`end_turn` exits 0; failures are nonzero. Cancellation does not roll back
edits. Headless JSON uses the same typed live events as the TUI and never emits
raw tool inputs, outputs, or protocol frames. Existing full-screen native
interaction is unchanged.

Native Skott prompt runs also produce a shared version-one
`session-<identity>-<ordinal>.events.jsonl` journal beside existing private
transcripts. The operator is told its actual path. Each prompt has a separate
terminal disposition; starting another prompt does not append after a terminal
record. Tool dispatch is synchronized before execution. An interrupted process
without a terminal record remains incomplete. Existing detailed transcript
formats are not misrepresented as shared journal envelopes.

Structured transcript sessions are private, no-clobber single-component
directories. Held directory descriptors prevent path substitution from
redirecting host writes; message files are no-follow/no-clobber and manifests
are atomically replaced. A subsequent prompt restores streaming status and
clears the prior completion time. A final answer is recorded once.

`skott --attach JOURNAL` opens the shared version-one live diagnostic journal
without loading Skott/provider configuration or initializing tools. At a
terminal it opens a read-only scrolling viewer and follows until detached;
without a terminal it prints a bounded snapshot. `--follow` explicitly waits
for further records in plain output mode. An incomplete snapshot is labeled
incomplete, never successful execution. Malformed input is an error.

`--control SOCKET` supplies a separate private local capability for the attached
run. `--cancel-run` sends a cancellation request; `--guide TEXT` queues bounded
supplemental guidance. These options require both attachment and explicit
control; acknowledgements distinguish queue acceptance from actual delivery.
Interactive inspection accepts `q`/Esc to detach, arrow/Page/Home/End scrolling,
and Ctrl+C to detach without cancelling. It starts no workspace executor.

Under ADR 0015, Skott is a client of Sav's shared registry and native runtime.
It retains workspace tools and terminal presentation, not maerg task authority.
Read-only run attachment requires neither model initialization nor workspace
tool initialization; detachment does not terminate the owner. Control access
is separate and explicit, and guidance cannot replace approved task intent.
Exact command grammar is documented when each interface is delivered.

## Model selection and activation

An embedding host can pin the thinking effort shown in the TUI to observed
request metadata. Missing metadata displays `unknown`, distinct from a request
for `none`; local effort shortcuts and the picker cannot override it.

Interactive `skott` MUST prefer a model that the default provider already has loaded
over a statically configured one, so an already-active model is used without
paying a model load/switch. The active model is discovered by a bounded,
read-only, loopback-only probe of each distinct default-provider endpoint (llama-server
unqualified `GET /props`, then `GET /models` loaded status in router mode;
Ollama `GET /api/ps` for the loaded
model and serving context), reusing the existing discovery bounds (5 s, 1 MiB) and
MUST NOT send inference, modify the provider, or widen endpoint authority. A probe
failure (provider down, malformed, or no model loaded) MUST NOT fail startup and
MUST fall through to the next rule. The selection precedence MUST be:

1. An explicit selection wins and is never overridden by provider state: the
   `--model` CLI flag (which `kvist prompt` passes for the role's profile) and
   the in-TUI Tab model selector.
2. Otherwise, the default provider (`default_provider`) is the provider the
   session resolves. If a probe finds a loaded model on a default-provider
   endpoint whose provider-facing name matches a configured entry's `model` field
   (including an implicit Ollama `:latest` suffix)
   (matched by provider model name, not the user-facing `id`), that entry MUST be
   selected, and the session MUST announce that it uses the already-active model
   with no switch.
3. Otherwise, if exactly one model is configured for the default provider, it
   MUST be auto-selected (it is reused with no switch when already loaded, and
   loaded when not).
4. Otherwise, the default provider's default model (`is_default = true` on one of
   its `[[models]]` entries) MUST be used as a fall-back. The session MUST
   announce that the default model is loaded; the provider may have to load it,
   and the session MUST wait for the (re)loaded model to become available without
   treating the in-progress load/switch as a timeout error.
5. Otherwise (no active match and several default-provider models with no single
   `is_default` model), the session MUST not silently guess:
   - Interactive (TUI): start with no model selected; the Tab selector and the
     prompt-hold machinery apply, so the user selects a model and the prompt is
     dispatched when the (re)loaded model is ready. If a model load/switch fails
     while a prompt is held, the prompt is replayed to a fresh bootstrap (a
     bounded number of attempts) and is never lost.
   - Headless: fail fast before provider inference with an actionable diagnostic
     that lists the configured default-provider ids and suggests `--model` and
     marking one entry `is_default`. Headless selection performs no loaded-model
     probe: it applies rules 1, 3, 4 and this failure rule deterministically.

`default_provider` is a required configuration field naming the provider the
native session falls back to; when native models are present, it MUST name at
least one configured native model. At most one
`[[models]]` entry per provider may be marked `is_default`. The per-provider
default model is used only when interactive discovery reports no active model
or headless execution has no explicit selection, and
MUST NOT override an active model, an explicit selection, or a single
default-provider model. When the provider has an active model that is not present
in `[[models]]`, the tool SHOULD offer to configure it: it MAY print a
ready-to-paste `[[models]]` entry (provider, base_url, provider model name, and
sane defaults) using the shared native-model fields, and MUST NOT modify the
configuration file automatically.

## Provided interfaces

All public items live in the `skott` crate and are re-exported from
`lib.rs`. Consumers (the `skott` binary, and Kvist as a future caller)
interact only through these items.

### `Error` / `Result`

`skott::Error` is the crate domain error type. `skott::Result<T>`
is `Result<T, Error>`. Errors carry an `exit_code() -> u8` and a `describe() ->
String` that produces an actionable, non-secret message. Errors never unwrap the
underlying source when printing; formatting failures degrade gracefully.

### `Config`

```
struct Config {
    schema_version: u32,                       // required, == 1
    working_directory: PathBuf,                // required, absolute, exists
    default_provider: ModelProvider,           // required, names the provider the session falls back to; see "Model selection and activation"
    default_thinking_effort: ReasoningEffort,  // required
    models: Vec<Model>,                        // unique native ids; may be empty for an external-only config
    external_acp: BTreeMap<String, AcpProfile>, // standalone ACP launchers
    hosted_acp: BTreeMap<String, HostedAcp>,    // provider-indexed confined runtime pins; never a model override
    tool_policy: ToolPolicy,                   // required
    tool_profiles: BTreeMap<ToolProfile, ProfileSetting>,  // per-language gating
    sandbox: SandboxPaths,                     // required
    review: ReviewPolicy,                      // optional independent review phase; off by default
}
```

- `Model { id: String, provider: ModelProvider, base_url: String, model: String,
context_limit: Option<usize>, response_reserve: Option<u32>,
deadline_secs: u64, max_attempts: u32, retry_base_delay_secs: u64,
retry_max_delay_secs: u64, cadence_timeout_secs: u64 }` — `provider` is one of
  `llama-server`, `ollama`. The `id` is the user-facing selector; `model` is the
  provider-facing selector. The retry fields bound transient-failure recovery for a
  turn (see `Skott`); `max_attempts` defaults to `DEFAULT_MAX_ATTEMPTS`,
  delays to `DEFAULT_RETRY_BASE_DELAY` / `DEFAULT_RETRY_MAX_DELAY`. `deadline_secs`
  is the per-turn generation budget (default 300s). `cadence_timeout_secs` sets the
  inter-token cadence watchdog: a turn that sends no token for this many seconds
  after the first token is treated as stalled and retried, so a generous
  `deadline_secs` cannot become a silent multi-minute hang; `0` disables the
  watchdog (default 30s).
- `ReviewPolicy { enabled: bool, model: Option<String>, thinking_effort:
Option<ReasoningEffort>, apply_fixes: bool, max_turns: u32, on_failure:
ReviewFailurePolicy }` — every field is optional in the file; an absent table
  means the phase is disabled. `model` names a configured model id; `max_turns`
  is bounded 1..=500; `on_failure` is `warn` (default) or `fail`. Unknown
  `[review]` keys fail at load like other unknown keys. See "Independent review
  extension".
- `SandboxPaths { runner: PathBuf, backend: PathBuf }` — absolute paths to the
  `galla` executable and the Bubblewrap backend. Either may point
  at a binary on disk; both are hashed at request construction and the backend
  is re-verified at runtime by the runner.
- `ReasoningEffort` mirrors `sav::ReasoningEffort`
  (`none|minimal|low|medium|high|xhigh|max`) with `FromStr`/`as_str`.

`Config::load(path)` reads and validates a TOML file, returns `Err` on missing,
wrong `schema_version`, unknown model selector, circular/invalid tool policy,
or any bound violation. `Config::from_parts(...)` builds an in-memory config for
tests. The default working directory is the process current directory when not
specified.
Configuration reads use a held regular non-link descriptor and a 64-KiB
read-time byte bound, not only a pathname metadata check.

### `ToolRegistry`, `ExecContext`, and `RenderedTool`

`skott::tools::ToolRegistry` owns the model-facing tool definitions and
renders a sandbox command for an approved tool intent.

```
struct ToolRegistry { /* bash, policy, profiles */ }
```

- `ToolRegistry::new(policy: ToolPolicy) -> ToolRegistry` builds a registry
  advertising only the fixed generic base, without probing or claiming language
  availability. Production language advertisement uses `resolve`.
- `ToolRegistry::resolve(policy, settings, probe, forced) ->
Result<ToolRegistry>` resolves the canonical `bash` path and the honest, gated
  profile set (see `ToolProfile`, `ProfileSetting`, `ToolchainProbe`,
  `resolve_profiles`). `Generic` is always advertised; each configurable profile
  follows its setting — `On` (including a `forced` CLI profile) advertises the
  profile and fails with `Error::ToolchainUnavailable` if its interpreter does not
  reach the sandbox, `Auto` advertises only when available, and `Off` never does.
  `resolve` fails if `bash` is missing or a requested profile is unavailable.
- `ToolRegistry::with_profiles(self, Vec<ToolProfile>)` narrows the advertised
  profiles (used by tests); otherwise `new`/`resolve` decide the set.
- `ToolRegistry::tool_definitions(&self) -> Vec<ToolDefinition>` — the
  `sav::ToolDefinition` list exposed to the model (stable order).
- `ToolRegistry::profiles(&self) -> Vec<&'static str>` — the enabled profile
  identifiers, sorted for determinism.
- `ToolRegistry::render(&self, intent: &ToolIntent, context: &ExecContext) ->
Result<RenderedTool>` — maps a model tool intent to an argv to execute inside
  the sandbox, or `Err` when the tool is unknown, the arguments are malformed, or
  the call violates policy.
- `RenderedTool { argv: Vec<String>, summary: String, file_request: Option<FileRequest>,
file_helper: Option<PathBuf>, shell_script: Option<String> }` —
  `argv[0]` is an absolute canonical path; `summary` is a short human description
  shown in the UI and logs. Native operations carry a typed payload and helper
  path, not files already written to the workspace. `shell_script` is `Some`
  only for shell commands longer than one 4096-byte argv entry: the executor
  stages the exact command text as a private regular file, which the request
  mounts read-only at `/context/0`, and `argv` reads it via the wrapper
  `exec bash -c "$(cat /context/0)" skott`; it is never set together
  with `file_request`, and the semantics (script text, exit status, `$0`)
  match the inline form exactly.
- `ExecContext { workdir: PathBuf, call_id: String }` supplies the renderer the
  host working directory and a descriptive per-call id. IDs never select
  staging paths.
- `ToolRegistry::with_file_helper(path)` explicitly selects the installed helper.
  Production resolution defaults to `skott-toerne` adjacent to the
  calling executable. The executor rejects absent, nonregular, linked or
  workspace-contained helpers; it never falls back to host execution.
- `ToolProfile` (ids `generic`, `python`, `rust`, `javascript`, `go`, `c`)
  surfaces the relevant package and build tools for each language; `Generic` is
  the always-present base and is never configured or gated (see
  `Tool profiles, settings, and detection`).

### Native file-tool inputs and results

All argument objects are closed. Paths are canonical absolute UTF-8, at most
4096 bytes, without NUL, traversal, duplicate separators or trailing separators
except `/`. Digests are `sha256:` plus 64 lowercase hexadecimal digits.

| Tool           | Required arguments                                         | Optional arguments                                                                                                  |
| -------------- | ---------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------- |
| `shell`        | `command`: nonblank, NUL-free, at most 16384 bytes         | None. Commands over 4096 bytes execute as a staged `/context/0` script file, so the full bound is always executable |
| `read_file`    | `path`                                                     | Nonnegative byte `offset`, `limit=4096` (1..=16384 bytes), `include_sha256=false`, `expected_sha256`                                    |
| `write_file`   | `path`, `content`                                          | `expected_sha256`                                                                                                   |
| `list_dir`     | `path`                                                     | `offset=0` (0..=4096 entries), `limit=100` (1..=256 entries)                                                        |
| `find_files`   | `path`, `pattern` (literal substring, empty matches all)   | Same pagination as listing; `include_generated=false`                                                               |
| `search_files` | `path`, `query` (nonempty literal substring)               | Same result pagination as listing; `include_generated=false`, literal `file_pattern`, nonnegative byte `scan_offset` (regular-file scope only) |
| `edit_file`    | `path`, nonempty `old_text`, `new_text`                    | `expected_sha256`                                                                                                  |
| `append_file`  | `path`, `content`                                         | `expected_sha256`; existing UTF-8 file; no implicit newline                                                        |
| `apply_patch`  | `path`, `patch`                                           | `expected_sha256`; strict single-file unified hunks; no file headers                                               |

Content/old/new/patch text each fit 65536 bytes; pattern/query/file_pattern fit 1024 bytes and
reject NUL. Explicit null is not omission. Native request JSON fits 262144
bytes. Regular source files, mutation preimages and resulting files have no
size quota; input is streamed with bounded working memory. Complete native
stdout, including LF, fits 7000 bytes.
Pages shrink to fit encoded JSON without truncating digest or entry metadata;
an irreducibly oversized entry is an explicit error.

Result objects:

| Operation  | JSON fields                                                                                                                                                                                                                                                                      |
| ---------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Read       | `content`, `sha256` (full-file digest or null), `page_sha256` (digest of exactly returned UTF-8 content bytes), `offset`, `next_offset`, `total_bytes`; only when adjusted: `requested_offset`, `offset_adjustment` (`past_eof` or `utf8_boundary`) |
| Write/edit/append/patch | `path`, `sha256`, `total_bytes`                                                                                                                                                                                                                                       |
| List       | `entries:[{name,kind}]`, `offset`, `next_offset`, `total`                                                                                                                                                                                                                        |
| Find       | `files:[absolute_path]`, `offset`, `next_offset`, `total`, `skipped_symlinks`, `skipped_generated`, `skipped_special`, `visited_entries`, `complete`                                                                                                                                                |
| Search     | `matches:[{path,line,match_byte_offset,content,truncated}]`, `offset`, `next_offset`, `total`, `skipped_symlinks`, `skipped_binary`, `skipped_generated`, `skipped_oversized` (always zero), `skipped_special`, `excluded_files`, `visited_entries`, `scanned_bytes`, `prefix_scanned_bytes`, `scan_offset`, `effective_scan_offset` (null for directories), `scan_limit_reached`, `next_scan` (null or `{path,offset}`), `next_step`, `complete`, `scope` (`file` or `directory`) |

`next_offset` is the actual continuation offset or null. Beyond-end result
offsets fail; exactly-at-end offsets return an empty terminal page. Ordinary
reads seek directly to a bounded window, validate only the requested page and
any scalar crossing its starting offset, and return `sha256:null`. Invalid UTF-8
outside that window does not block the read. `page_sha256` always hashes exactly
the returned content, never the whole-file revision. Explicit `include_sha256:true`
or `expected_sha256` streams the entire raw file for the non-null full `sha256`;
this intentionally costs file-length work and does not certify whole-file UTF-8.
Only a full digest may be used as a mutation precondition. `total_bytes` is
descriptor metadata, not a claim that all source bytes were read. A read byte offset beyond the
current EOF clamps to EOF; one inside a UTF-8 scalar advances to the next
boundary. Such pages report both requested and effective offsets and the
adjustment reason. A limit too small for the next character fails.
Reads may follow links to paths
accessible in the sandbox namespace; the helper itself is not a read sandbox.
Directory operations reject linked ancestors, list links and skip/count links
in recursive traversal. Results sort by name/path, with search then by line.
Search uses one-based line numbers and the first byte offset per matching line
in the scan window; literal queries may span LF or buffer boundaries. Previews
exclude LF, retain CR and are bounded to 1024 UTF-8 bytes; `truncated=true`
also identifies lines whose ends are beyond the scanned window. For a resumed
offset at most 8 MiB, an additional bounded prefix pass counts absolute lines
and obtains their leading previews (`prefix_scanned_bytes` reports that work).
Beyond this prefix-work budget, `line=null` and `line_in_scan` counts lines
from the effective scan beginning, not from file start. A first partial-line
preview additionally carries `preview_offset` and `truncated=true`; later
previews begin at observed LF boundaries. No invented absolute line numbers
or complete-line claims are returned.

In `Skott::run`/`run_controlled`, omitted read offsets start at zero once, then
continue the last successful page for that exact path. Cursors are per prompt,
not global, and survive context compaction/steering. Explicit `offset` wins;
`offset: 0` restarts. Changing `limit` does not reset a cursor. Automatic
continuation never supplies an implicit digest. Changed content is observed
normally; an explicitly supplied digest remains a local stale-request guard.
Cursor progress compares page digests only at identical offsets and byte
lengths, or observed length changes; full revisions are compared only when both
observations explicitly included one. Advancing to a different page does not
invent a whole-file change. Successful output must contain a valid digest of
its actual content and exactly the full-digest presence requested by the caller.
Failed reads do not advance. After EOF, omission requests the last byte position:
growth can supply new bytes and shrinkage clamps it to the new EOF. Repeated
unchanged terminal proposals enter the ordinary repeat breaker.
Direct stateless `FileRequest`/executor calls still default omission to zero;
the run adapter owns continuation and its returned page metadata is journaled.

Listing caps 4096 entries/directory. Recursive operations cap 4096 visited
descendants and depth 32. Search caps 8388608 scanned bytes and 4096 matching
lines; binary files are counted and skipped. Discovery does not inspect file
contents. Sockets, FIFOs and other nonregular descendants are counted in
`skipped_special` without opening them, making `complete=false`. Explicit
special-file scopes, unreadable ordinary entries and detected substitutions
still fail. Hard traversal/result-limit errors include narrowing guidance.

When scan work reaches the byte budget before EOF, search retains its collected
matches with `scan_limit_reached=true`, `complete=false`, `next_scan:{path,offset}`
and helpful `next_step`. Resume that regular-file `path` with
`scan_offset=next_scan.offset` and result `offset=0`. The byte cursor overlaps
enough UTF-8-aligned suffix bytes to retain cross-budget queries. Backing across
a multibyte scalar can repeat a completed budget-edge occurrence; consumers
collecting successive windows may deduplicate `(path,match_byte_offset)`.
A nearly exhausted directory budget can defer the
next file at offset zero. Directory resumption covers that file, not later
siblings; narrow the directory or literal `file_pattern` to inspect those.
Otherwise `scan_limit_reached=false`, `next_scan=null` and `next_step=null`.
`total` and `next_offset` describe only collected matches, not unscanned files:
null ends that result's pages, not incomplete coverage. Result `offset` and byte
`scan_offset` are distinct. Each call observes live data; continuation is not an
atomic snapshot or a revision freeze. An empty partial result cannot establish
absence in the original scope. `scanned_bytes` counts at most 8 MiB of scan
input, excluding the separate prefix pass and one-byte EOF lookahead. Only the
observed window is validated as UTF-8/NUL-free; unscanned tails are not certified.

Generated directory basenames `.git`, `target`, `node_modules`, `vendor`,
`vendored` and `.skott` are pruned unless `include_generated=true`;
an explicitly selected generated scope remains accessible. `skipped_generated`
counts pruned directory roots, not hidden descendants. Search accepts a regular
file as well as a directory. `file_pattern` matches a literal substring of the
scope-relative path, or the basename for a file scope. No regular file is skipped
because of its length. `complete` is false when coverage is skipped/filtered,
budget-limited or begins at a nonzero `scan_offset`, independent of pagination.

Sandbox agent instructions require diagnostic-driven recovery and useful,
operation-specific blocker explanations, not a blanket stop on an inspection
limit or unavailable compiler. Source inspection and user-requested manifest
edits may continue within the existing workspace grant. Downloads, dependency
acquisition and lock regeneration are separate explicit host operations:
use `skott --vendor --cwd DIR`, optionally check with
`skott --vendor --check --cwd DIR`, then retry the affected offline build.
Workspace Cargo may create/update its writable lock; `--locked` is explicit.

Write/edit parents must exist. New files use mode 0644; replacements preserve
mode bits, not ownership, ACLs, xattrs or hard-link alias updates. Whole-file
write creates or replaces; supplying a digest requires an existing matching
file. Exact edit requires existing UTF-8 and precisely one occurrence,
including rejecting overlapping matches. Atomic replacement is per file;
arbitrary external writers are not locked transactionally.

Append requires an existing UTF-8 preimage and adds content verbatim, without a
newline or create-on-missing fallback. Patch requires an existing UTF-8 preimage
and one or more ordered `@@ -old_start[,count] +new_start[,count] @@` hunks
(optional section text). Counts default to one; zero-count ranges identify an
insertion/deletion boundary. Context/removal lines must match exact bytes at
the stated coordinates, and new coordinates/counts must agree. Hunk bodies use
space/`-`/`+` prefixes and `\ No newline at end of file` markers. Patch transport
lines end in LF; CR before LF remains file content. No headers, embedded paths,
renames, binary patches, fuzzy matching or multi-file operations are accepted.
All hunks validate before the existing per-file atomic replacement.

### `Tool profiles, settings, and detection`

`skott::toolchain` owns the honest advertisement of language tool-chains.

- `ToolProfile` — the set of profiles (`Generic`, `Python`, `Rust`, `JavaScript`,
  `Go`, `C`). `Generic` is the always-on base (coreutils, git, the read-only
  `/usr` layout) and is never configured or gated; the other five are the
  configurable set (`ToolProfile::CONFIGURABLE`), each named by `id()` and mapped
  by `from_id()` (also the CLI/config spelling). `toolkit()` describes the
  package and build tools each profile surfaces.
- `ProfileSetting` (`On` | `Auto` | `Off`) — how a configurable profile is
  enabled. `parse`/`FromStr` accept synonyms (`automatic`, `detect`, `disabled`,
  `none`, …).
- `ToolchainProbe` — whether a profile reaches the tool. `HostProbe` is the
  production probe; availability is judged against the sandbox's read-only
  `MOUNTED_SYSTEM_DIRS` (`/usr`, `/lib`, `/lib64`, `/bin`), never the
  host `PATH`. `language_available` canonicalises a candidate and ignores any
  interpreter whose path ends in `rustup` (a `rustup` stub is not a real
  compiler), so a stubbed `cargo`/`rustc` cannot be advertised as usable.
- `detect_languages` — advisory: a `BTreeSet<ToolProfile>` derived from root
  manifests (`Cargo.toml`, `pyproject.toml`, `package.json`, `go.mod`,
  `CMakeLists.txt`, …). It informs logging and recommendations and never gates
  use.
- `resolve_profiles` — the gate: from the configured settings, a probe, and an
  optional `forced` profile it returns the ordered set of configurable profiles
  to advertise. `On` requires availability (else `Error::ToolchainUnavailable`),
  `Auto` advertises only when available, `Off` never does. `ToolRegistry::resolve`
  always prepends `Generic`.

- `ToolRegistry::resolve_for_workspace(policy, settings, probe, forced, workdir)`
  supplements the System probe with a bounded, already-installed Rust selection.
  `diagnostics()` returns operational preparation notes; callers record/display
  them. Explicit Rust `off` skips preparation; forced Rust overrides settings.
  Root `rust-toolchain.toml`/`rust-toolchain` selects an installed channel,
  otherwise the standard host rustup default is used. No installation, user
  home/config/credential mount or network is authorized. Concrete resources
  are read-only under `/rust`, with private Cargo scratch. Normal PATH Cargo
  prepends `--offline` without forced `--locked`; native Cargo may create/update
  the writable project lock. Acquire missing packages separately. This wrapper is not a promise
  to rewrite explicit alternate Cargo paths or prevent authorized workspace
  edits to lockfiles.
  The native registry/Git views use sandbox-native paths rather than
  trusting host-absolute paths in project configuration. Host pin/cache-root
  changes trigger live preparation at the next tool boundary without restart;
  unavailable Rust does not block independent tools. Old `resolve` remains System-only.
  Rustup queries see usable host-installed standard/custom-linked registrations
  layout. The initial selection is mounted at `/rust/toolchain`; other versions
  are mounted at disjoint `/rust/toolchains/N` destinations, with all installed
  targets and manifests retained. Every name is registered by a sandbox-native
  link in a generated read-only
  `/rust/rustup-home`; no host rustup settings are mounted. Before shell effects,
  shared `sav::offline_rust` scripts initialize writable selection settings at
  `RUSTUP_HOME=/tmp/rustup-home`, with read-only registrations. Without a pin
  the generated default matches the host; `rustup default <installed-name>`
  (including installed `stable`) changes only the current invocation. A project
  pin sets `RUSTUP_TOOLCHAIN` and retains precedence over default changes.
  Automatic installation is disabled,
  and `HOME=/tmp` is writable private scratch. Missing optional formatter/Clippy
  resources fail only their own operations, not compiler preparation.
  `cargo +<name>`, `rustc +<name>`, `rustdoc +<name>`, `rustup run <name> ...`
  and invocation-local `RUSTUP_TOOLCHAIN` may select another installed version.
  PATH Cargo retains offline native-cache resolution for those selections;
  its compiler and rustdoc follow the selected version rather than a fixed
  default compiler. PATH rustc/rustdoc and `RUSTC`/`RUSTDOC` use trusted
  selection-aware wrappers under `/rust/runtime/bin`.
  Prepared Rust PATH retains every bin-only System directory, including
  `/usr/local/bin`. Rust shim, compiler and optional Cargo-extension precedence
  remain first; remaining bin precedence is preserved and omitted bin
  directories are appended. Standard sbin directories are usable read-only and
  canonical sbin PATH entries are included. Host PATH is not inherited, and no additional
  resource mounts or write authority are granted.
  Unsafe/unusable optional registrations and failed optional inventory queries
  produce explicit diagnostics while retaining the selected usable compiler.
  A bounded mount plan includes the selection and at most 127 other names;
  pin an omitted registration to include it. No host updates are performed.
  `SKOTT_LOG` (or fallback `RUST_LOG`) enables stderr diagnostics: debug
  records preparation/dispatch/completion, trace records grant metadata and
  environment names, never command text, environment values or tool output.

### Native repository test scheduling

The repository's tracked `.config/nextest.toml` reserves all configured nextest slots
for `skott::rust_build_environment::native_repository_tests_execute_inside_the_workspace_sandbox`.
The rule is inherited from the default profile; unrelated tests remain parallel.
Normal nextest runs, `just test`, `just test-profile` and workspace CI discover
it automatically, without `--config-file`. Other local `.config` contents
remain ignored; this policy is the only tracked exception.
`#[serial]` remains the in-process libtest mechanism, not a nextest or
cross-invocation lock. Alternate configs or explicit overriding profile rules
must preserve exclusivity when running this repository-wide trial.

### `ToolPolicy`

```
struct ToolPolicy {
    shell_deny_prefixes: Vec<String>,          // empty by default
    shell_deny_substrings: Vec<String>,        // empty by default
    write_root: String,                        // sandbox path, default "/workspace"
}
```

The denylists are applied to the shell command string before any sandbox
request is built. Defaults contain no command-name bans. The operator may
configure literal filters; namespace/grant enforcement, not command spelling,
protects outside resources.

- The `write_root` confines every `write_file` target. Enforcement is on a
  slash boundary, so a sibling such as `/workspace-evil` is rejected when the
  write root is `/workspace`, not merely rejected when it fails a bare
  `starts_with` prefix check. `render` rejects any `write_file` target outside
  the write root before a sandbox request is built.
- `ToolPolicy::shell_permitted(&self, command: &str) -> bool` applies the deny
  prefixes and substrings to a candidate shell command.
- `ToolPolicy::identity(&self) -> String` is a stable `sha256:` digest bound into
  every sandbox request so the request can be traced back to the policy it ran
  under.

### `SandboxRequestBuilder`

`skott::sandbox::build_request(sandbox: &SandboxPaths,
request: &BuildRequest) -> Result<SandboxRequest>` — produces a version-one
`SandboxRequest` (the shared `kvist_galla::protocol` type) in the
`Authoring` phase. `BuildRequest { argv, working_directory, read_roots,
environment, policy, resources }` carries the inputs; `execute` renders the tool
argv and passes it here. It:

- resolves and hashes the runner and backend identities,
- builds one read-write `authoring` grant mapping the working directory to the
  sandbox write root, and one read-only `context` grant per exact regular
  non-link context file (missing/directory sources fail)
  (destinations disjoint from the write root). A staged shell script is one such
  context file at `/context/0`; its content identity is the grant identity, while
  `identities.command` identifies the (small) argv wrapper; no scratch grant is
  declared — the sandbox's private `/tmp` tmpfs serves as scratch and `HOME`
  points there,
- sets `Network::Deny`, bounded `Resources`, and a `System` toolchain whose
  identity equals `identities.toolchain`,
- computes `identities.{runner,policy,toolchain,command,mount_plan}` as
  `sha256:` digests, and
- returns `Err` if the working directory does not exist, contains a symbolic
  link whose resolved target escapes the writable scope (following such a link
  for writing could leave the sandbox), or a read root overlaps the write root.
  Symlinks that stay inside the scope are allowed -- Node's `.bin` links and
  in-project aliases are common and cannot escape -- so real projects work
  unchanged. The escaping link and the path it points at are named in the error
  so the cause is actionable. The check is recursive and de-duplicated, and the
  runner re-validates the immediate scope as a second line.

### `execute` (sandbox executor)

`skott::sandbox::execute(sandbox: &SandboxPaths, request: &SandboxRequest,
cancellation: &CancellationToken) -> Result<ToolOutcome>` — spawns
`galla --kvist-sandbox-request-v1`, writes the request to its
stdin, supervises stdout/stderr (bounded, timeout, cancellation), kills the
process group on interrupt, and returns the captured output as a `ToolOutcome`.
Captured stdout plus stderr and intermediate buffering are bounded; final
draining cannot bypass the cap. Stdin writes and post-exit drains check the same
deadline/cancellation. Retained descendant descriptors cause explicit cleanup
failure, never indefinite joining or a successful result. Escaped host
descendants or uninterruptible kernel work cannot be promised forcibly
terminated; failures remain explicit.
`ToolOutcome` uses byte-accurate capture (`stdout`/`stderr` are `Vec<u8>`)
with `output_text`/`error_text` truncation helpers so non-UTF-8 output never
panics.

Sandbox request preflight streams regular non-link identity files in 64-KiB
blocks without a general file-size quota. There is no recursive workspace
inventory or frozen-content scan. Preparation checks cancellation between I/O
operations and uses a cooperative preflight limit equal to the
requested `resources.wall_time_ms`, capped at 120 seconds (120 seconds with
default resources). The limit covers the entire request, not each stage or worker;
the executor supplies the prompt's cancellation/deadline token. Filesystem/kernel calls
are not preemptible, and preflight is not a substitute for namespace enforcement.
Debug logs identify actual preflight stages and elapsed time without payloads;
preflight timeout errors name the effective limit, active stage, total elapsed
milliseconds and stage elapsed milliseconds. This preparation allowance is
separate from runner execution time; the prompt cancellation/deadline token
still applies throughout. It tolerates preparation exceeding the former fixed
30-second allowance without skipping coverage or replaying tools, but cannot
guarantee completion under arbitrary filesystem/kernel contention.

### `ToolOutcome`

```
struct ToolOutcome {
    exited: bool,
    status: Option<i32>,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    timed_out: bool,
    output_limit_exceeded: bool,
    cancelled: bool,
}
```

`ToolOutcome::rejected()` builds a zeroed, failed outcome used to record a tool
that was rejected by policy or failed before producing real output, keeping the
durable record faithful without inventing sandbox results.

### `AgentSession`

`skott::session::AgentSession` holds the ordered conversation and drives
turns against any `ModelTransport` from `sav`.

```
struct AgentSession {
    model: Model,                                // id + provider + base_url + model + deadline
    thinking_effort: ReasoningEffort,
    system_prompt: String,
    messages: Vec<ModelMessage>,
    tool_defs: Vec<ToolDefinition>,
    answer: Option<String>,
}
```

- `AgentSession::new(model, thinking_effort, tool_defs, system_prompt)` — builds
  one turn request shape.
- `AgentSession::push_user(&mut self, text)` — appends a `User` message.
  It clears any previous final answer.
- `AgentSession::model_selector(&self) -> &str` — the selected model id.
- `AgentSession::next_request(&self) -> Option<ModelRequest>` — returns the next
  turn request, built from the accumulated messages, tool definitions, the
  selected reasoning effort, and `tool_choice = Auto`.
- `AgentSession::apply_assistant(&mut self, turn: ModelTurn) -> Vec<ToolIntent>`
  — folds a model turn (text + tool intents) into the conversation as an
  `Assistant` message, records the final turn's assistant text as the session
  answer only for a normal nonblank `Stop` with no tools, and returns the tool intents the turn
  proposed.
- `AgentSession::record_tool_result(&mut self, call_id, name, outcome)` — folds a
  tool result into the conversation as a `ToolResult` message. Combined
  stdout/stderr, process flags and truncation markers fit 8 KiB; this preview
  is not automatic secret redaction.

The session never executes tools itself; it records the tool intents the turn
proposed and lets the caller (via [`ToolExecutor`]) execute them. This keeps it
transport- and environment-independent and unit-testable.

### `ToolExecutor` and `Recorder`

- `ToolExecutor::execute(&self, intent, cancellation) -> Result<ToolOutcome>` —
  renders and executes one tool intent inside the sandbox. The loop is
  transport- and environment-independent because it hands argv to this trait
  rather than spawning processes directly.
- `Recorder` is a fallible pluggable operational sink: `session_start`,
  `on_prompt`, `request`, `turn_start`, `turn_finish`, `tool_dispatch`,
  `tool_result` and `session_finish` return `Result`. Dispatch must be
  acknowledged before invoking the executor. Recording errors terminate further
  effects. `SessionLog` synchronizes dispatch/result and terminal records. Its
  private diagnostic transcript bounds each text item to 64 KiB; it is neither
  a complete replay checkpoint nor guaranteed secret-free.
- `Recorder::on_prompt` is called once per prompt as it is received by the
  worker, before any turn, and defaults to a no-op. The durable session log
  uses it to fold the first prompt's leading words into the record name (see
  Data and schemas); other recorders may ignore it.

### `Event`

The loop emits the following typed `Event`s, which the UI renders and the
worker streams over a bounded channel:

```
enum Event {
    TurnStart { model: String },
    AttemptStart { attempt: u32 },
    Reasoning(String),
    Text(String),
    ToolCall { description: String, name: String },
    ToolResult { description: String, name: String, failed: bool },
    Finished { message: String },
    Failed(String),
    Note(String),
    PromptEnd { exhausted: bool, cancelled: bool },
    Progress {
        token_accounting: TokenAccounting, // provider, estimated, unavailable
        input_tokens: u64,
        output_tokens: u64,
        context_tokens: usize,
        context_limit: usize,
        context_utilization: f64,
        compaction_progress: f64,
        compactions: u64,
        tokens_per_sec: f64,
        total_tokens: u64,
        elapsed_secs: f64,
    },
}
```

`Event::ToolCall` and `Event::ToolResult` carry both the raw `name` and a short
human `description` of what the call applies to (the file, directory, or
command). The description is produced by `tools::describe_tool_call`, the same
function that builds each `RenderedTool.summary`, so the live "tool proposed"
line matches the executed one.

`Event::Progress` carries the live stats the UI shows: working speed
(`tokens_per_sec`), context utilization and the compaction progress bar, plus
the conversation's successful `compactions` count, cumulative `total_tokens`
and `elapsed_secs` for progress.

### `Skott` (loop)

`skott::session::Skott { max_turns }` runs the multi-turn loop and
returns a [`RunSummary`]. Its generic `run` drives one session:

```
Skott::run::<M, E, S>(
    &self, session, transport, executor, sink, cancellation,
    context, recorder,
) -> Result<RunSummary>
```

repeats: `next_request`, stream the turn forwarding text/reasoning/tool-intent
events, execute each tool intent (bounded, cancellable), apply its results, and
stop only on a validated normal `Stop` with nonblank text and no tools.
Compaction trims only the model context; the optional `recorder` is an operational record. The
loop reports token accounting and compaction via `Event::Progress`.

`Skott` also carries a `RetryPolicy` that makes a turn resilient to
temporal, recoverable failures. When `drive_turn` sees an error for which
`sav::Error::is_retryable` returns `true` (a dropped connection, a
provider timeout, or a transient server error), it waits `RetryPolicy::backoff_delay`
— exponential growth capped at the policy's maximum delay — and replays the turn
with a fresh request. Each retry is granted a larger budget than the last: the
streaming call's per-turn deadline is the transport's configured deadline
multiplied by the attempt number, capped at that deadline times `max_attempts`,
so a turn that merely ran past one deadline can finish once an attempt has room
for the whole generation instead of timing out identically on every identical
try. Cancellation is never retried. Between attempts the loop emits an
`Event::Note` (`retrying N/M in Xs with a Ys budget`) so the user sees the retry
is in progress and that a longer budget is being granted; the retry budget is
`max_attempts` total tries. A turn that exhausts the budget, or one that fails
with a non-retryable transport error, is surfaced as `Event::Failed` and ends
the prompt with `StopReason::ModelFailed`. Skott does not auto-continue or
select another model in this case; the operator can submit a new prompt after
addressing the provider issue. Infrastructure,
recording and event-delivery errors return `Err`, never a successful default.
Repeated identical argument hashes are rejected and eventually circuit-break;
the detector does not observe or prove unchanged filesystem state.

Injected-library `RunLimits` defaults to absent wall/token caps and 1024
response tokens. Production startup resolves the selected model's reserve
separately. Supplied wall/token/turn limits must be positive; wall time must fit
the monotonic clock and response reserve is 1..=1,048,576. Every attempt,
including retries, charges complete estimated input plus reserve against an
explicit token cap. Provider deadlines and backoff are clipped to an explicit
task deadline. Cancellation remains cooperative for injected collaborators.

### `RunSummary`

```
struct RunSummary {
    stop_reason: Option<StopReason>,
    answer: Option<String>,
    turns: u32,
    tools_executed: u32,
    cancelled: bool,
    exhausted: bool,
    budget_exhausted: bool,
    failure: Option<String>,
}
```

`success()` requires an answer without failure/cancellation/exhaustion.
`disposition()` returns `completed`, `failed`, `cancelled`, `turn_limit`,
`budget_exhausted` or `no_work`. A previous prompt's answer is never reused.

### `ContextManager` (rolling context)

`skott::context::ContextManager` bounds the model context across a session
so long-running work stays reliable. It estimates the token size of the next
request (`estimate_request`), reports when it crosses a warm-up threshold
(75% of the window by default), and compacts the oldest completed turns into a
rolling summary while the most recent turns stay in full.

- `ContextManager::for_model(limit_tokens)` — production capacity-based retention
  targeting 65% once the 75% trigger is reached, preserving outstanding user
  messages after the last accepted text-only final answer, systems and newest
  complete tool group. Protected context may exceed the target but not hard limit.
- `ContextManager::new(limit_tokens, keep_full_turns)` — compaction starts at
  75% of the window; recent complete groups are retained when they fit.
- `ContextManager::prepare(&mut self, &mut ModelRequest, response_reserve) ->
Result<Option<Compaction>>` is the authoritative pre-I/O path. It estimates
  complete canonical serialization, sets the provider output bound, compacts
  complete groups, and checks input plus reserve. System messages, the latest
  user goal and the newest complete group are retained. Inconsistent
  call/result identities and irreducible overflow are errors; failure changes
  neither request nor rolling summary. Summaries are explicitly lossy and
  non-authoritative. This is a byte-aware heuristic, not an exact tokenizer.
- `ContextManager::compact(&mut self, messages, tool_definitions) ->
(Vec<ModelMessage>, Compaction)` — keeps as many of the most recent turns in
  full as fit under the hard `limit_tokens`, rolling the rest into the summary.
  It keeps reducing how many recent turns stay full (compacting more) until the
  estimated context is under the limit, always keeping the single most recent
  turn in full as a best effort. This older diagnostic API cannot reject
  irreducible requests and is not the runner's sending path; use `prepare`.
- `ContextManager::should_compact`, `utilization`, and `compaction_progress`
  drive the live stats and the compaction progress bar shown in the UI.

## Required interfaces

- **Model transport.** The session and loop are transport-agnostic: they consume a
  `ModelTransport` from `sav` for streaming turns and never spawn or
  talk to a model directly.
- **Executor.** The loop hands tool intents to `ToolExecutor`; the production
  executor renders argv/payloads and supervises execution. Loop policy is unit-testable with a
  recording executor and never perform blocking subprocess I/O themselves.
- **Sandbox runner.** Tool execution is delegated to the externally installed
  `galla` subprocess (`--kvist-sandbox-request-v1`); `skott`
  writes a version-one `SandboxRequest` to its stdin and supervises bounded,
  timed, cancellable output.
- **Events and recording.** The loop emits typed `Event`s over a bounded channel to
  the UI and writes durable session records (`session_start`, `turn_start`,
  `turn_finish`, `tool_result`, `session_finish`) to a pluggable `Recorder`.
- **Cancellation.** A shared `CancellationToken` from `sav` is checked
  between turns and terminates the sandbox process group on interrupt.

## Data and schemas

```toml
schema_version = 1
working_directory = "/abs/path/optional"
# Provider the session falls back to: its active model is reused with no switch;
# when it has none, its default model (is_default = true) is loaded. See
# "Model selection and activation".
default_provider = "llama-server"
default_thinking_effort = "medium"

[[models]]
id = "local"
provider = "llama-server"
base_url = "http://127.0.0.1:9931"
model = "qwen2.5-14b"
is_default = true
deadline_secs = 300
cadence_timeout_secs = 30

[[models]]
id = "ollama"
provider = "ollama"
base_url = "http://127.0.0.1:11434"
model = "qwen2.5"
deadline_secs = 300
cadence_timeout_secs = 30

[sandbox]
runner = "/usr/local/bin/galla"
backend = "/usr/bin/bwrap"

[tool_policy]
# Optional operator command filters; defaults contain no substring/prefix bans.
shell_deny_substrings = []
shell_deny_prefixes = []

# Per-language tool-chain advertisement. Each key is a configurable profile id
# (python, rust, javascript, go, c). `Generic` is always present and is not
# configured. `auto` advertises only when the interpreter reaches the sandbox;
# `on` requires System availability; workspace Rust preparation failures instead
# remain diagnostic/unadvertised so independent tools continue. `off` never advertises.
[tool_profiles]
python = "auto"
rust = "auto"
javascript = "auto"
go = "auto"
c = "auto"

# Optional independent review phase for headless runs; off unless enabled.
[review]
enabled = true
model = "reviewer"
thinking_effort = "high"
apply_fixes = false
max_turns = 200
on_failure = "warn"
```

`schema_version` must be `1`. Unknown top-level fields fail. Each `[[models]]`
needs a unique `id`, a known `provider`, a non-empty `base_url` and `model`, and
a bounded `deadline_secs` (1..=600) and `cadence_timeout_secs` (0..=600; `0`
disables the inter-token cadence watchdog). The slot-allocation watchdog (the
provider accepting a request, including model load or switch) and the
time-to-first-token watchdog (long-prompt prefill) are each granted the full
per-turn `deadline_secs`, so a slow model switch completes within the turn
budget instead of failing; a stall after the first token is still caught by
the independent cadence watchdog. `sandbox.runner` and `sandbox.backend`
default to resolved system locations when omitted. `[tool_profiles]` accepts the
ids `python`, `rust`, `javascript`, `go`, and `c` (any other key fails); each
value is `on`, `auto`, or `off`. Unknown profile keys and unrecognized settings
fail at load. An optional `[review]` table configures the independent review
phase (see "Independent review extension"): `model` must name a configured
model id, `thinking_effort` a known effort, `max_turns` 1..=500,
`on_failure` `warn` or `fail`; unknown keys fail at load.

## Command-line interface

```
skott [OPTIONS] [PROMPT]

Options:
  -c, --config <PATH>         Path to the TOML configuration (default: search
                              ./skott.toml, then the per-user
                              skott/config.toml, then XDG_CONFIG_DIRS
                              (default /etc/xdg))
  -m, --model <ID>            Select a configured model id for this session
  -e, --effort <LEVEL>        Set the thinking effort for this session
      --cwd <PATH>            Set the working directory (must exist)
  -p, --profile <NAME>        Select a language tool profile
                              (generic, python, rust, javascript, go, c)
  --log-dir <PATH>            Directory for the session journal and transcript
  --context-limit <TOKENS>    Serving window override (model config/discovery otherwise)
  --response-reserve <TOKENS> Initial output reserve (model config/window-aware otherwise)
  --max-run-secs <SECONDS>    Optional whole-task wall budget (no default cap)
  --max-run-tokens <TOKENS>   Optional cumulative estimated-token budget
  --max-turns <N>            Optional native turns without human guidance
  --max-results <N>          Stop after N completed answers
  --headless <PROMPT>         Terminal-free, required recording
  --json                     Version-one ordered NDJSON (headless only)
  --no-logs                   Skip the durable session journal and transcript
  --list-models               Print the configured models and exit
  --setup                    Run shared provider discovery/qualification/setup
  --registry <PATH>          Explicit shared provider registry
  --force                    Persist failed setup qualification explicitly
      --allow-host-execution  Bypass the Bubblewrap sandbox and run the agent's
                              commands directly on the host. Never the default;
                              without it agent effects are confined to Galla.
      --acp                   Opt shared Copilot/Gemini into ACP on the host;
                              requires --allow-host-execution.
      --review                Run the independent review phase after a
                              completed headless run (config `[review]`
                              otherwise; off by default)
      --no-review             Skip the review phase for this run
      --review-model <ID>     Reviewer model for this run
      --review-apply-fixes    Let the reviewer apply fixes after assessing
  -h, --help                  Print help
  -V, --version               Print version
```

- Interactive mode requires a terminal; otherwise use `--headless`.
- A positional `PROMPT` starts the session and submits the first prompt; the
  session can continue with further input in the UI.
- `--list-models` is non-interactive and exits zero.
- No execution scope has a default turn ceiling. `--allow-host-execution`
  grants host privileges; it does not change model selection or the result
  limit.
- `--config`, `--model`, `--effort`, `--cwd`, `--profile` override configuration
  and are validated before the UI starts. A `--profile` name is one of
  `generic`, `python`, `rust`, `javascript`, `go`, `c`; selecting an unavailable
  profile (via `-p` or a setting of `on`) fails startup rather than advertising a
  tool the sandbox cannot run. `--log-dir`, `--context-limit`, and `--no-logs`
  configure the durable session record and the compaction window.
- `--review`, `--no-review`, `--review-model`, and `--review-apply-fixes`
  apply to headless runs. `--review-model` must name a configured model id and
  is validated before the UI starts, as with `--model`; `--review-apply-fixes`
  only has an effect when the review phase runs.
  Headless mode rejects host/no-log flags and conflicting list/import modes.
  Prompts must be nonblank and at most 64 KiB. Plain stdout contains only the
  successful final answer (and, when the review phase runs, the review
  assessment after it); NDJSON ends with a run-summary disposition and, when
  the review phase runs, a review-summary disposition.
  Interactive logs default to `.skott/runs`; headless logs default to
  `$XDG_STATE_HOME/skott/runs` or `$HOME/.local/state/skott/runs`.
  Required logs must be private, non-linked and outside the writable workspace.
  Plain answers/diagnostics visibly escape terminal controls except LF/tab;
  JSON and private transcripts preserve original text. History reads reject
  nonregular files and links in any path component; metadata and bounded reads
  cap a file at 5 MiB, including concurrent growth. Directories over 4096 entries
  and unusable entries generate diagnostics. Replay is lossy UTF-8 diagnostic
  display, not executable resume or trusted task evidence.

## Behavioral guarantees

- The loop is multi-turn: it repeats `next_request`, streams text, reasoning, and
  tool-intent events, executes each tool intent (bounded and cancellable) inside
  the sandbox, folds results back, and accepts only a validated normal final
  answer. Tool proposals require `ToolCalls`; truncated, filtered, unknown,
  inconsistent and duplicate-ID turns fail before execution.
- A turn that hits a recoverable, temporal transport error is retried with capped
  exponential backoff and a per-turn deadline that grows with the attempt number
  and caps at the deadline times `max_attempts`; an exhausted budget is reported
  as `Event::Failed`, never hidden, and cancellation is never retried.
- The model context stays bounded across long sessions: `ContextManager` compacts
  the oldest completed turns into a rolling summary (trimmed to `MAX_SUMMARY_CHARS`)
  while retaining the current goal and newest complete group. Irreducible
  overflow fails before I/O; records are bounded diagnostics, not a full audit
  transcript or canonical task evidence.
- The executor emits exactly one `SandboxRequest` per tool call and reports any
  deviation as an `Err` before spawning the runner.
- The terminal UI never renders a line wider than its box: transcript text is
  pre-wrapped at the box's inner width, and the help, menu, session-history,
  and replay panels soft-wrap their lines at word boundaries, so every panel
  keeps its borders on narrow terminals; wrapped text keeps the source line's
  leading indentation on continuation lines, and scroll extents account for the
  wrapped line count so all content stays reachable.
- Transcript rows are filled to the full inner width (the border excluded), so
  each block reads as an enclosed textbox: the prompt echo, reasoning,
  placeholders, and agent-produced content (markdown, tool calls/results,
  notices, terminal status) each carry their own subtle, low-contrast
  background, and single-line tool rows share the agent-content background.
- Reasoning rows render the streamed reasoning text as Markdown through the
  same renderer, width, and block semantics as answer text: line breaks,
  lists, tables, and language-tagged code fences keep their structure, and a
  fenced block is never split across flushes even when it contains blank
  lines. Rendered reasoning rows then carry the reasoning cues — a left edge
  (▌ on the first row of a block, │ on continuations) and the reasoning tint —
  and retain their Markdown source, so resize and theme changes re-render the
  block and collapse/reveal restores the rendered structure.
- The terminal UI starts immediately: model transport setup and the provider
  connection/load run on a background worker while the transcript is shown in a
  starting state, and the first prompt is held and submitted when the worker is
  ready. A bootstrap failure is a non-fatal notice; the next submission
  starts a fresh bootstrap. With no active task, changing the model or effort
  and submitting retires the idle worker, discards any stale bootstrap, and
  holds the prompt for a new one. During an active task, submission is steering;
  selection changes apply to later work, not worker replacement or cancellation.
  The per-turn deadline bounds the whole turn, including
  the model load/switch (see Data and schemas), not a short fixed probe.
- Model selection and activation (see "Model selection and activation") apply
  before any bootstrap: an explicit `--model`/Tab selection always selects its
  model; the default provider's already-loaded model is reused with no switch;
  a single default-provider model auto-selects; and the default provider's
  default model is the fall-back when it reports no active model. Only when
  none of those resolve (several default-provider models, no active match, no
  single `is_default` model) does the TUI start with no model selected (no
  bootstrap and no model load until the user selects and submits) and headless
  fails fast with an actionable diagnostic. The per-provider default model is a
  fall-back that MUST NOT override an active model, an explicit selection, or a
  single default-provider model. When a matched provider model is not
  configured, the tool offers a ready-to-paste `[[models]]` entry and never
  writes the configuration file. A bootstrap failure is non-fatal and a prompt
  held for it is replayed to a fresh bootstrap (a bounded number of attempts)
  so the prompt is never lost.
- The ESC menu closes on selection: choosing a history item transitions to the
  replay overlay, and choosing "New session" (Enter or `n`) starts a fresh
  session. `Ctrl+N` starts a new session from anywhere; `Ctrl+P` steps
  backward through prompt history.
- Read-only replay accepts `Ctrl+Home` / `Ctrl+End` to jump to the first / last
  viewport, alongside existing arrow, page and mouse scrolling. It uses the
  live transcript's themed adaptive scrollbar in a reserved rightmost column;
  header and content wrapping determine its extent, without a 16-bit offset
  limit. Resizing clamps the replay offset to the new extent. Live `Ctrl+Home`
  jumps to the beginning and disables auto-follow; live `Ctrl+End` jumps to the
  end and restores it. Plain Home/End retain live prompt-editor behavior.
- Both sandboxed and host-unconfined system prompts explicitly permit Markdown
  results, including tables, lists, links, references and language-tagged code
  fences. Markdown content does not define trusted session boundaries, and
  permission to emit an extension is not a renderer conformance claim.
- Terminal prompt submissions are bounded at 1,048,576 characters; headless
  prompts remain bounded at 64 KiB by the command line.
- Session records are named `session-{UTC date-time}-{pid}-{n}` plus, after the
  the first prompt, a slug of its first words (punctuation collapsed, at most 40
  characters), e.g. `session-2026-10-03T14-22-05Z-4242-1-fix-the-bug.log`;
  journal and transcript are renamed together before further writes.
- A headless run whose disposition is `completed` and whose review is enabled
  appends exactly one review phase: a fresh session with the resolved reviewer
  model, the review system prompt, and the review prompt (original task prompt
  plus implementation answer), its own bounded budgets, and its own private
  journal with the `-review-` stem marker. The phase never sees the
  implementation transcript, never widens sandbox authority, and its failure
  does not change the implementation disposition under the default
  `on_failure = "warn"`.

## Errors and failure semantics

- `skott::Error` and `skott::Result<T>` carry an
  `exit_code() -> u8` and a `describe() -> String` that produce actionable,
  non-secret messages; formatting failures degrade gracefully and errors never
  unwrap their underlying source when printing.
- A tool rejected by policy or that fails before producing real output is recorded
  as a zeroed `ToolOutcome::rejected()`, keeping the durable record faithful
  without fabricating sandbox results.
- A missing or unverified sandbox runner or backend fails closed with an
  actionable diagnostic and never falls back to unconstrained host execution; a
  write whose target escapes the working directory is rejected before the request
  is built, on a slash boundary so `/workspace-evil` is rejected when the write
  root is `/workspace`.
- Non-UTF-8 subprocess output is captured byte-accurately and truncated via
  `output_text`/`error_text` helpers, so malformed output never panics.

## Security and authority

The executor emits exactly one `SandboxRequest` per tool call, shaped as in
`src/sandbox.rs`, matching `../galla/schema/kvist-sandbox-request-v1.schema.json`
and the runner's closed version-one protocol. Guarantees:

- `phase = "authoring"`, `network.mode = "deny"`, no Cargo cache.
- `argv[0]` is an absolute canonical path; every entry is bounded and NUL-free.
- The working directory is absolute and canonical.
- Exactly one read-write `authoring` grant (working directory → sandbox write
  root) and zero or more read-only `context` grants, with disjoint
  destinations and only in-scope writable sources (a writable symlink whose
  resolved target escapes the scope is rejected, not declared); the environment
  sets `HOME=/tmp`, the runner's private tmpfs scratch area.
- `resources` are nonzero and within the runner's safe maxima.
  Every identity is a `sha256:` digest; `identities.toolchain` equals the
  toolchain block identity.
- The review phase reuses the closed version-one sandbox request shape and
  grants; the default assess-only mode withholds `write_file` and `edit_file`
  from the reviewer, and review reports are advisory model output — not
  canonical evidence, compliance decisions, or acceptance receipts.

Any deviation is reported as an `Err` before spawning the runner.

## Compatibility and verification

- The sandbox request matches the shared version-one `kvist_galla::protocol`
  wire shape and the closed version-one request schema (JSON Schema draft 2020-12), so the
  wire format stays identical to the runner's own statement of the contract.
- `schema_version` is `1`; unknown top-level fields, unknown profile keys, and
  unrecognized settings fail at load. `deadline_secs` is bounded to `1..=600` and
  `cadence_timeout_secs` to `0..=600` (`0` disables the inter-token cadence watchdog).
- Tool definitions, grants, and identities use stable, deterministic ordering, and
  every identity is a `sha256:` digest that binds the request to the policy,
  toolchain, command, and mount plan it ran under.
- The session, loop, rendering, and CLI are transport- and environment-independent
  and unit-tested with an injected transport and a recording executor.
