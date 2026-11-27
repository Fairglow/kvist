<!-- kvist-implementation-record-version: 1 -->
# Component Implementation Record

## Scoped provider phase measurement observations

A clean-slate source observer found that `ModelTimings` keeps phase seconds,
cached input tokens, and phase token counts optional and separate from usage.
`llama_timings` converts finite positive milliseconds to seconds, accepts
unsigned counts including zero, and prefers usage cache detail over
`cache_n`. `parse_openai_unary` reads the terminal fields; streaming retains
the last valid value per field across timing-only and usage-only chunks.
Absent measurements remain unknown.

Transport fixtures assert independent input, cache and generation counts
across separate streaming chunks. The unary fixture asserts that explicit
zero cache in usage takes precedence over `cache_n`, and that unavailable
generation measurements stay unknown.

The separate source-blind comparison found the observed phase fields and
merge behavior consistent with the scoped intent. Fixtures exercise selected
invalid values, not every malformed representation, and do not measure a
real server. This comparison does not record acceptance.

## Scoped streaming provider-failure observations

A source-only observer found that the llama-server SSE decoder checks context
rejection first, then recognizes a nonblank error string or error object's
message. The known empty grammar-stack exception maps to a dedicated error
type; other well-formed stream errors, including Ollama errors, use a generic
provider-failure type. Invalid error records remain malformed. The typed
errors contain no provider message and do not enter transient transport retry
classification. An error after provisional deltas yields no completed turn
or tool intents. The grammar classifier does not cover unary or non-2xx
responses.

## Scoped verification-fixture observations

A source-only observer found that catalog cleanup's nonblocking drain is
exercised with local pipe writers, without external utilities. Tests expect
the retained-output error for idle and active writers, and EOF after closure.
Separate catalog discovery fixtures assert that timeout and cancellation
terminate and reap the provider. Sav's interrupt fixture verifies actual SIGINT
delivery to a shell held on piped stdin. CLI and supervisor fixtures use
absolute system tool paths for assertions about captured output, stdin,
timeouts, and termination. Native llama-server setup fixtures check actual
loopback qualification without relying on a host `curl` lookup. The approved
Galla pipeline passed formatting, lint, build and the complete Sav test
suite with its original restricted path.

## Selected-model serving-window observations - 2026-11-22

Independent `serving-window-observer` inspected scoped source and fixture
assertions without intent, history, prior records or execution logs. It did not
run tests. The llama-server lookup checks `/models` for the selected ID and
reads `meta.n_ctx` if the entry is loaded or has no status value. Absent
capacity or HTTP 404/405/501 leads to a model-qualified `/props` request
for `default_generation_settings.n_ctx`; neither path reads training capacity.
Ollama still reads serving capacity from the matching `/api/ps` entry.
The probes retain bounded IDs, query encoding, loopback, response-size and
deadline checks. Invalid advertised limits are errors.

On a same-model refresh, absence or a temporary failure does not replace an
existing provider-confirmed limit with a hint. Persistent errors propagate.
Provider-reported numbers are range-checked, not independently verified
against a live serving slot. The loopback fixtures cover fallback, invalid
capacity and authorization, and protected rollover with fresh or retained
capacity and no proposal replay. Implementer-run integration suites passed
175 tests across Sav, Maerg and Skott, including the 196608-token CLI
fixture with a 1048576-token training window. These fixtures do not qualify
a live model or establish behavior for every provider.

Separate source-blind `serving-window-comparator` found no concrete scoped
discrepancy. It distinguished attributed fixture execution from live-provider
validation. No component acceptance or certification is recorded.

## Provider context and accounting observations - 2026-11-22

Independent `implementation-observer` inspected current source and test
assertions only; it excluded intent, task queues, prior records and history,
and did not execute tests. The transport considers bounded JSON error bodies
on generation HTTP 400, 413 or 422 responses. It recognizes specific error
codes, types and message forms instead of treating all such statuses as context
rejection. The opt-in runtime repeats rollover only if the intervening run
executed a tool. It refreshes capacity, links the predecessor through the
recorder, restarts with the original task, clears compaction history and
emits progress. Streamed output estimates are separate from measured provider
usage and decode timings. The accounting fixtures assert refreshed capacity,
no replay of prior calls or results in the successor request, one rollover
and propagation when the successor is also rejected.

Sources: `src/direct_transport.rs`, `src/runtime/{context,driver,session}.rs`.
Fixture assertions: `src/runtime/accounting_tests.rs`.

## Final shared offline resolver observations - 2026-11-06

Independent clean-slate `final-rust-impl-observer` inspected source and test
assertions only, excluding intent, queues, prior records/reviews and history.
It executed no tests. Selection-aware Cargo/Clippy wrappers inject offline,
locked and fixed vendor replacement arguments and optionally consume only
`/rust/runtime/vendor-config.toml`. The caller owns validation and read-only
staging of that fixed source-only configuration. Clippy removes Cargo's
delegated subcommand token before adding arguments. Private initialization
registers read-only installed toolchains without enabling installation.

Observed wrapper/native consumer assertions cover selection, optional resolver
injection, Clippy handling and offline Git source consumption. Implementer-run
nextest `2e9bc4ba-255b-4878-b85f-aafe0ae1e259` passed 389 affected tests; strict
workspace lint/formatting and affected doctests passed. Source observations,
test outcomes and caller/backend confinement remain distinct; no acceptance
or blanket certificate is recorded.

Separate source-blind `rust-source-blind-comparator` found scoped correspondence
for fixed optional resolver consumption, selection-aware offline/locked
wrappers and caller-owned validation/mounting. It retained finite attributed
evidence and backend boundaries; review completion is not intent acceptance.

Final production-runner nextest
`5c1a5560-129c-461a-b27b-4c29eac74ef1` passed all 389 affected cases after final
code/queue updates, including the shared wrapper and native consumer coverage.

## Independent offline resolver observations - 2026-11-06

Fresh `offline-dependency-source-observer` inspected scoped current wrapper and
process-provider source/tests without intent, queues, prior records/reviews
or history. It ran no tests, changed/delegated nothing, and established no
reportable scoped vulnerability. Sav observations below are carried forward
unchanged from its first read, not reread in the consumer corrective follow-ups.

Carried forward unchanged from the first source review: closed-enum wrappers quote arguments, select installed toolchains, supply Cargo/cargo-clippy offline/locked settings, and optionally consume fixed-path resolver configuration. The observed supervisor uses literal subprocess arguments, bounded captured output, deadlines/cancellation, process-group cleanup, and no automatic effect replay. **Neither wrappers nor subprocess supervision constitute OS confinement**, and process-group cleanup does not contain descendants escaping that group. Sources: `/opt/proj/kvist/sav/src/offline_rust.rs:3–109`; `/opt/proj/kvist/sav/src/supervisor.rs:345–369,470–563,663–788,861–885`.

The first read observed the Cargo-clippy delegated leading token being stripped,
an optional quoted argument array for the fixed resolver, private initialization
settings/registrations, and no toolchain installation. Wrapper assertions cover
fixed paths, selection, offline/locked flags and optional resolver consumption.
Source supervision retries executable-busy spawn failures before successful
execution, not effects. The observer did not execute those assertions or certify
backend containment; parent-run results are separate evidence.

## Scoped operational observations - resilience phase 4

Fresh `sav-p4-source-observer` inspected only local runtime diagnostics, errors,
outcomes, session, controls, driver and four runtime test suites. It excluded
intent, queues, records/reviews, architecture/root, peers and history; it
changed nothing, did not delegate and did not certify implementation.

Failure metadata distinguishes explicit refusal/prerequisite nonexecution
from possible effects of generic host/I/O errors. Status/flags classify
cancellation, timeout, output limit, missing status and nonzero exit without
guessing OOM. Recovery is advisory, not replay, download or grant authority.
Tool messages escape controls and retain at most 4096 bytes; error descriptions
bound input characters before escaping. Hosts still own redaction.

Each returned attempt contributes known saturating usage or permanently
unavailable provenance. Unknown reservations are not refunded; larger known
usage increases debit. Dirty final accounting is published on error exits.
Broken streaming recording latches the failure and cancels only the provider
operation; ignored/repeated callback failures cannot permit complete-turn
recording or returned tool proposals. Known returned usage still counts.

Once run ownership succeeds, errors attempt control cleanup, terminal recording
and presentation. Earlier validation/watcher/ownership failures are outside
that entered-run boundary. Required record failures prevent further effects and
success presentation; a broken journal is not repaired or called complete.
Actual context delivery remains delivered after its required notice fails;
unprocessed claimed IDs retain drops. Cleanup may repeat delivered notices.
Claims/pending retention remains bounded; guidance cannot reset prompt budgets.

Completed outcomes enter conversation/recording before progress observation.
Generic execution errors remain uncertain and do not receive synthetic progress.
Hard execution failures stop further tool recovery. Initial inspection found
hard/progress/cancellation causes could be replaced by secondary evidence errors;
three exact regressions reproduced these combinations before correction.
The implementing context additionally reproduced generation/tool exhaustion
notice loss and final accounting/terminal presentation cause loss separately.

Fresh `sav-p4-final-cause-observer` inspected only those local paths and
assertions, independently passing 22 cases. It confirmed corrected evidence
precedence, discarded ignored-callback tools, session-start finalization and
guidance states, then identified two remaining final-presentation combinations.
Both reproduced before centralized stopping resolution and terminal cause
preservation.

Fresh narrow `sav-p4-stopping-helper-observation` inspected only the final
helper, exit/terminal paths and local assertions. It independently passed all
24 operational cases. Central resolution now freezes the cause before final
accounting; cleanup reuses it. Terminal-sink errors retain summary-held execution
causes. Each merged error description is clipped to 1800 characters, preserving
space for both current causes; repeated merging can lose older suffixes.
Source ordering is accounting, cleanup, terminal-record attempt, terminal send.
Tests assert selected outcome-before-uncertainty, terminal-last and record
counts, not comprehensive ordering across every callback.

This is a stopping snapshot, not a timestamped ledger of competing foreign
causes. Cooperative watchers cannot force blocked provider/executor/recorder/
sink calls to return. Failed terminal presentation leaves the earlier recorded
execution snapshot; the API returns an explicit presentation error and does not
fabricate a correction record. In-memory fixtures do not qualify fsync, live
provider behavior or actual downstream consumption.

Independent initial execution passed 14 operational, 17 generation, 19 controls
and 11 tools; final narrow execution passed 24 operational tests. Parent final
targeted execution passes 24/17/19/11; complete `cargo test --offline --locked
-p sav --quiet` passes 312 tests. Strict all-target lint and formatting pass.
Private red logs distinguish five initial behavioral failures, original-cause
and executor-cancellation followups, three observer evidence combinations, two
exhaustion and two final-presentation failures from test-fixture compilation
and invalid-reserve setup mistakes. A separate scoped security reviewer found
no vulnerabilities, not blanket security or compliance certification.

The separate final cause-boundary security follow-up also found no
vulnerabilities. Fresh exact-range `sav-p4-source-blind-comparator` read only
scoped intent/queue definitions and this observation, without source/tests,
searches or execution. It established no concrete scoped contradiction and
retained missing enum/assertion coverage, cooperative timing, bounded merging,
execution/presentation distinction and attribution limits. Host and protected
repair work were not credited. No acceptance or certification is claimed.

## Scoped progress protection observations - resilience phase 3

Clean-slate `sav-p3-source-observer` inspected only local tracker/continuity,
driver, host progress interface and related test source. It excluded intent,
queues, records/reviews, peers and history, changed nothing and ran no checks.

It observed a 128-record action/outcome history and exact periods 2-32 with two
copies. Nonrepeatable proposals are checked before effects; repeatable results
after execution. Three identical same-action observations or classified
failures produce reports; failures can recur across distinct proposals.
Outcome hashes frame exit/status/interrupt flags and separate stdout/stderr
lengths, avoiding concatenation/status aliases. Successful no-op claims cannot
clear evidence. Only host-supplied validated state change clears tool history.
New successful complete observations can clear generation continuity without
claiming mutation. These bounded heuristics can forget evicted evidence or
miss changing signatures; they do not certify semantic progress.

One batch gets one report; remaining proposals receive paired rejected outcomes
before the next request. Generation and tool recovery use one nonresettable
two-step prompt budget. No replay or rollback is implied. The separate old
read-argument history only supports advisory notices, never cached-result
substitution. Actual reads precede observation comparison.

Across accepted tool turns, complete answer/reasoning continuity is inspected
before assistant application/effects. A bounded detector snapshot is restored
when that turn is repetitive; interrupted predicates latch and require host
control checks. New observations or validated state change clear continuity,
not spent corrections. The generation exception disables this inspection too.

The source observer found a terminal-executor error could also produce a loop
report, causing one extra provider request or replacing the original error at
exhaustion. Two implementer regressions independently reproduced both failures
before a precedence guard, then passed. That final guard is supported by
attributed tests, not a fresh independent source reinspection.

Runner evidence: five of six initial native cases failed, plus the cross-turn
unique-noop passage separately failed with 11-turn false success. After changes,
10 native tool, six exact-bound/rollback, 17 generation, 19 control and 39 library
cases pass; 14 pure stream cases and strict all-target Sav Clippy pass. The full
Sav suite passed before the final two precedence assertions/guard. Assertions
cover 32-versus-33 cycles, exact 128 retention, five-duplicate batch fairness,
changed bytes, 160 productive pages and repeated preambles with new observations.
No compliance certification, acceptance or receipt is claimed.

Fresh source-only `sav-p3-final-precedence-observer` then inspected the final
guard and documented that terminal failure is checked before correction
allocation or exhaustion assignment. It also observed dispatch recording
before the post-record control gate, outcome folding before progress/tracking,
paired batch tails, and no reset of the shared budget on guidance or compaction.
It ran no checks. Its concern about guidance arriving during feedback is
intentional combined delivery, not silent correction loss: an additional
tool-specific callback test now asserts request two contains both recorded
Recovery 1/2 and human guidance, request three contains Recovery 2/2, and only
three requests occur. All 11 tool regressions pass.

Separate source-blind `sav-p3-intent-comparator` found substantial scoped
alignment but identified evidence limits, including then-unobserved final
precedence and control/compaction ordering. The fresh observation and precise
combined-delivery test address those stated limits without changing the intended
late-guidance semantics. It read only exact scoped IMPL/intent, no source/tests,
and ran no checks; no whole-component certification is inferred.

## Scoped generation observations - resilience phase 2

Clean-slate `sav-generation-source-observer` inspected only local Rust source
and tests, excluding intent, queues, existing records, peers, reviews and
chat/Git history. It changed nothing and executed no checks. Its detector
observations remain applicable to unchanged detector source:

- Independent answer/reasoning channels ignore tool arguments. Word retention
  is 2,048 records per channel; unfinished tokens retain 2,048 scalars and an
  eight-scalar prefix while hashing the complete normalized word.
- Exact suffix periods 1-512 require at least six copies and 48 words for
  periods below 50, or three copies otherwise. Terminal length-only exact prose
  checks permit two substantial copies. Near matching uses three prose copies,
  94-percent pairwise identity, numeric-change rejection, eight distinct words
  and at most 16 admitted candidates. Character checks require 1,024 unbroken
  prose scalars, inspect periods through 512 and exclude recognized code/data.
- Inspection runs every eight words or 128 unfinished-word scalars, with
  terminal flush and independent assembled-output checks. Cooperative checks
  poll every 256 input scalars and latch interruption. These are bounded lexical
  heuristics, not universal semantic detection or event-storage bounds.
- A provider operation has its own cancellation token; detecting events are
  recorded before inspection but not presented. Rejected proposals are not
  applied to history and cannot execute. The prompt owns two nonresettable
  corrections outside compactable context. The local detection exception
  retains authority, recording, resource and action checks.

That observer identified phantom correction consumption, known usage skipped by
steering, and incomplete retry progress. Implementer evidence: four additional
existing-API tests reproduced all three hazards before changes, then passed.

Separate clean-slate `sav-p2-accounting-observer` inspected only local accounting,
driver, controls, retry and generation test source. It observed per-return
normalized usage accumulation before control precedence, monotonic excess
debits without refunds, permanently unavailable provenance after unknown
attempts, and completed-turn recording before steering/length/repetition.
The late-guidance test inspects requests containing both human guidance and
numbered correction feedback. This combination is deliberate: the recorded
correction is not silently spent without delivery.

Its misplaced final-progress flush finding reproduced with two strengthened
known/unknown rejected-budget assertions. The implementer moved the flush
outside the turn loop; both assertions and the full targeted set pass. This
fix evidence is implementer-attributed, not an independent source reinspection.
Error-return terminal publication and claimed-guidance final dispositions remain
operational-phase work; no whole-component completion is claimed. A transport
ignoring a failed recording callback cannot enable effects or further recording
on that broken path.

Scoped security observers reported no exploitable vulnerabilities in shared
generation source or the Skott adapter. Their terse final outputs do not supply
additional factual observation detail. No checks were independently executed.
Current runner evidence: 16 generation, 14 detector, 11 action, 19 control,
50 Skott integration and 39 Sav library cases pass; strict all-target Sav/Skott
Clippy passes. No acceptance, receipt or compliance certification is claimed.

Separate source-blind `sav-p2-intent-comparator` found no established remaining
phase-two contradiction, while identifying limits in assertion-level evidence
and final independent inspection of the corrected flush. Its initial IMPL read
exposed older sections; it disclosed and excluded them from reasoning. It read
no source/tests and executed no checks. This is a scoped comparison with that
access limitation, not a clean-record-only receipt or whole-component verdict.

Fresh clean-slate `sav-p2-final-accounting-record` subsequently observed the
final native source: all returned-attempt accounting precedes controls;
complete raw records precede acceptance; a latched stream rejection survives a
callback-ignoring transport returning different text; and the dirty accounting
flush is outside the loop on normal exits. It found no further normal-exit
defect and explicitly retained propagated-error publication as phase-four work.
It ran no checks and certified nothing. After its assertion-strength feedback,
five accounting tests now inspect the last progress event rather than any
matching intermediate snapshot. All 17 generation tests pass; the new adversarial
completion case already passed without production changes.

## Scoped refused-proposal observations - resilience phase 1

Independent clean-slate `sav-p1-observer` inspected local driver, session,
outcome, error, loop detector and runtime-control test source only. It excluded
intent, queues, prior records/reviews and chat/Git history, changed no files and
ran no checks. Its factual observations:

- Nonrepeatable attempted proposals enter the eight-entry action ring after
  required dispatch recording and the final control check, before host
  execution. Render/policy refusals therefore remain tracked even without
  an executed outcome; changing provider call IDs does not alter action identity.
- Only executor `Ok(outcome)` increments executed calls. Refusals normally
  receive status-bearing synthetic failed results carrying the actual reason.
  One initial refusal followed by four blocked identical proposals terminates
  the current driver. This phase does not establish later finite-recovery,
  stream-detection or progress-aware behavior.
- Recording precedes effects/presentation; stale/cancelled proposals do not
  dispatch. The native read repeat exemption and old observation heuristics
  remain unchanged in this scoped phase.
- Test source covers both render and policy refusal, zero executions, one
  executor attempt, early failure and failed-result events.

Runner-provided evidence: the new refusal regression first failed with an
incorrect answer after 11 turns/10 refusals; after the change, 11 detector,
18 control and 47 Skott integration cases passed. Sav all-target Clippy passed
with warnings denied. These command results were not independently executed
by the observer.

The observer flagged fallible refusal notices preceding result pairing as a
possible reuse hazard. Parent investigation found `ContextManager::prepare`
calls `complete_groups` before any request dispatch and rejects unpaired
history. A separate regression injects notice failure and asserts reuse fails
before a second provider call. The forwarding claim is therefore not confirmed;
the incomplete in-memory conversation remains explicitly fenced, not repaired
or silently accepted. No compliance certification or Kvist receipt is claimed.

## Scoped native deadline observations - 2026-10-30

Independent clean-slate `sav-budget-observer` read only scoped
`src/registry.rs`, direct transport constants/constructors,
`tests/registry.rs` and `tests/registry_cli_policy.rs`. It excluded intent,
queues, prior records, reviews, configuration files, logs, peer implementations
and chat/Git history, made no edits and executed no checks. Its observations:

- `NativeModel::new` and omitted serialized deadlines default to 7200
  seconds; cadence defaults to 30 seconds.
- Native profiles accept integer deadlines 1–86400 inclusive. Direct
  constructors accept one nanosecond through 24 hours inclusive for
  request, response-header and TTFT deadlines.
- `transport()` retains the profile deadline. `transport_bounded()` uses
  the smaller of profile deadline and host remaining time, retaining
  explicitly shorter limits on either side.
- Native construction sets header/TTFT watchdogs to that effective deadline,
  unlike the direct constructors' 15/45-second defaults. Cadence remains
  independently configurable through 600 seconds, with zero disabling it.
  Native default response capacity remains 8 MiB; constructors accept
  1–16777216 bytes inclusive.
- Native transport construction validates profile/model and transport
  bounds and parses the endpoint without network I/O.
- Registry test source asserts 7200-second defaults, deadlines 1, 601,
  7200 and 86400, host clipping against 30 seconds, unchanged unbounded-host
  profile deadlines, and rejection of 0, 86401 and `u64::MAX`.
- CLI-policy test source asserts a 128-byte response bound and a one-second
  CLI timeout against a five-second profile for unary/streamed calls, plus
  pre-contact refusal of invalid bounds/unsupported watchdog overrides.

No actual long-running inference or compliance determination is established.
Separately attributed implementation-agent execution:
`cargo test --offline --locked -p kvist -p sav --quiet` passed 1084 tests
with seven existing ignores; both registry test binaries passed all 19 tests.
Strict all-target Clippy for Sav/Maerg, formatting, 57 Skott consumer tests,
the Kvist release build and component document validation passed. This
execution evidence is not the observer's own verification or acceptance.

### Independent source-blind deadline comparison - 2026-10-30

Separate `sav-budget-comparator` read only scoped local requirements,
contract, design and the current observation/execution supplement, without
source, tests, queues, prior records/reviews, peers or history. It executed
no checks and made no edits:

- Reported constructor/omitted-field defaults of 7200 seconds, acceptance
  of 1–86400 seconds and minimum-of-profile/host clipping align with intent.
- Independent cadence/response bounds and validation before network I/O
  align. Unchanged retry behavior lacks an explicit scoped source observation.
- Boundary/clipping assertions were not executed by the observer.
  Passing tests/builds/lints remain implementer-attributed.
- No concrete contradiction was identified; actual long-running inference
  remains unverified. This comparison provides no acceptance or certification.

## Scoped HTTP response deadline repair - 2026-10-28

Independent clean-slate `transport-source-observer` read only current
`src/direct_transport.rs`, `src/error.rs` and `tests/model_transport.rs`.
It excluded intent, queues, prior records, reviews, peer implementations,
chat and Git history, made no edits, ran no tests and made no compliance
determination. Its source-derived observations are:

- Metadata GET and unary requests do not apply streaming header, TTFT or
  cadence watchdogs. They retain caller deadlines and response bounds.
  Router metadata discovery shares a nominal deadline across its requests.
- Streaming alone applies the default 15-second header watchdog, measured
  after request transmission until the header terminator. It does not inspect
  slots. Overall deadline wins a tie; cooperative paired checks prioritize
  cancellation. Reads/writes poll with 100-ms timeouts.
- EOF before complete headers, declared Content-Length or required chunk
  framing/body/trailers yields retryable `ModelTransportIo(UnexpectedEof)`.
  Close-delimited EOF is ordinary framing completion. Complete invalid framing,
  JSON or missing protocol terminal records remains malformed. A decoded
  malformed record can fail before a later transport truncation is observed.
- Partial events do not constitute a complete returned model turn. A protocol
  terminal record does not replace required HTTP framing completion.
- This transport performs no attempt-level retries. Existing retryability
  includes transport watchdogs, selected interrupted-connection I/O kinds and
  HTTP 429/500/502/503/504/507; cancellation, malformed responses and bounds
  are not retryable.
- Test source asserts unary/header separation, metadata arriving after 15.25
  seconds within a 25-second caller budget, five HTTP-truncation cases and
  complete-malformed-stream rejection. These are assertions, not observed runs.

The observer retained pre-existing limits: TTFT measures initial body arrival
rather than a decoded token; builder watchdog setters do not repeat constructor
validation; synchronous callbacks cannot be preempted; network deadlines and
response parsing are not universal whole-call timing guarantees. Its bounded
EOF regression observation covered unary Ollama; peer-host stream retry was
not part of its source-only context. These mechanisms were not redesigned.

Implementer-attributed execution: the affected Maerg/Sav package command passes
988 tests across 58 suites with seven existing ignored tests; Sav's 49
model-transport tests include the actual 15.25-second metadata response and
framing-EOF regressions. The session retains `affected-tests-final.log`.
The observer did not execute those tests; passing them is not acceptance or
whole-component certification.

Independent source-blind `isolated-repair-comparator` compared only the
bounded intent/task-definition excerpts, these observations and attributed
named execution results, using no tools or implementation source. It
established no concrete repair-scoped contradiction. Independent execution,
exhaustive EOF/protocol precedence coverage and all retry/boundary paths
remain unqualified. An earlier comparison exceeded its read allowlist and
is not counted as independence evidence. No acceptance or certification is
claimed; the existing timing/validation limitations remain documented.

## Evidence scope

This record was derived afresh from `sav/src/**`, `sav/tests/**`, and
`sav/Cargo.toml`, with the subsequently supplied workspace test-run log used only
as execution evidence. No intent documents, previous implementation record, peer
implementation, review history, or Git information were used.

**The observer did not run tests, builds, or executable probes.** Test-source
references below describe assertions separately from the execution
evidence summarized below. Findings are source-based engineering observations,
not acceptance, compliance, or security certification; passing existing tests
does not establish that the identified gaps are covered.

The current bounded refresh directly re-inspected `src/main.rs`,
`src/runtime/session.rs`, `src/runtime/driver.rs`, the new
`tests/registry_cli_policy.rs` and `src/runtime/accounting_tests.rs`, and relevant
direct-validation, registry-transport, signal, supervision, and existing runtime
test sections. Other component descriptions retain the original direct-source
observation; this was not an exhaustive second audit. The inspected workspace
execution log predates these repairs and is not post-repair validation.

The final bounded follow-up inspected only current `src/registry.rs`,
`src/direct_transport.rs`, `tests/registry.rs`, and `tests/model_transport.rs`.
It independently traced native model-selector validation and relevant new test
assertions without reading the existing record or expanding into peer sources.
Unrelated observations and limits below were not re-audited in this follow-up.

## Observed public contract

### Package, CLI, and authority

Sav is a Rust edition-2024 library and `sav` binary, version 0.3.0, with
Rust 1.95 declared in its package manifest. The crate rejects non-Linux builds.
Its exported interfaces include prompt acquisition, shell-free command rendering,
provider catalogs, direct local HTTP model transports, provider/profile setup,
process supervision, native conversation/runtime controls, diagnostic journals,
trajectory recording/replay, loop detection, and fixed Rust runtime script
generation (`src/lib.rs`, `src/main.rs`, `Cargo.toml`).

The CLI exposes `model`, `models`, `run`, `replay`, `setup`, and `registry`.
Process execution through `run` requires `--allow-host-execution`. ACP catalog
discovery requires a separate `--allow-host-discovery`. Neither acknowledgment is
a sandbox or a filesystem/network/credential restriction. Library supervision
accepts caller-supplied execution authority rather than requiring those CLI flags.
Native HTTP inference does not require the process-execution acknowledgment.

`model` supports direct Ollama/llama-server selection or a named native registry
profile, prompt/file/editor input, streaming, canonical JSON output, optional
reasoning presentation, reasoning effort, and provider-native output schemas.
`models` emits provider-order IDs or a version-one catalog. `registry` emits
configured resolved profiles without discovery or qualification; listing includes
disabled profiles, whereas selecting a disabled profile fails. `run --profile`
accepts external profiles and refuses native profiles. The profile-selected model
path applies the stricter of the profile deadline and CLI `--timeout`, together
with CLI `--max-response-bytes`. Explicit slot/first-token watchdog flags conflict
with `--profile`; direct-provider mode retains their 60/120-second defaults and
ordering checks. External profiles default to zero retries and reject an explicit
positive retry count before spawn. Explicit `--command` retains a default of three
retries and an optional caller-selected count (`src/main.rs:547-605`,
`src/main.rs:662-710`).

### Shared registry, setup, and pinned resolution

`registry::Backend` distinguishes native HTTP models from external agents.
Native fields include provider, base URL, model, optional context/reserve values,
deadline, retry settings, and cadence timeout. External fields include an explicit
provider enum, executable, literal argument vector, and optional model.
Capabilities are separate `advertised`, `tested`, and `policy_enabled` identifier
lists; their contents do not themselves grant tool authority
(`src/registry.rs:30-239`, `src/registry.rs:301-377`).

The shared TOML document requires integer `schema_version = 1` and named profiles.
Unknown document/profile/backend-struct fields or invalid types fail parsing.
The decoder rejects TOML floats and datetimes. Limits include 64 KiB per file,
128 profiles per file and merged registry, and 1–128-byte ASCII selector names.
Each capability list permits at most 32 unique identifiers.

Native validation supplies an empty endpoint's provider default
(`127.0.0.1:11434` for Ollama; `127.0.0.1:9931` for llama-server).
It checks deadline 1–600 seconds, attempts 1–32, cadence at most 600 seconds
(zero disables it), ordered retry delays capped at 3600 seconds, and optional
context/reserve bounds up to 1,048,576 with context greater than reserve when
both are supplied. This validates a transport without contacting it. Native model
selectors now use the same validator as direct inference requests: nonblank,
control-free ASCII, at most 256 bytes. This check is applied by registry parsing,
explicit `NativeModel::validate`, and direct request validation before connection;
it does not trim or otherwise rewrite the selector
(`src/registry.rs:91-96`, `src/direct_transport.rs:710-724`).

External definitions bound executable text to 4096 bytes, arguments to 128
entries of at most 16,384 bytes, and optional model text to 1024 bytes.
Argument validation rejects NUL and a heuristic list of credential-like
substrings. This is not comprehensive secret detection.

`RegistryPaths` loads user, project, then explicit sources. A complete higher
precedence profile replaces a lower precedence profile by name; fields are not
merged. The project source is `<project>/.kvist/providers.toml`. The user source
is absolute `XDG_CONFIG_HOME/sav/registry.toml`, otherwise absolute
`HOME/.config/sav/registry.toml`. Missing optional sources are skipped; an explicit
missing source or any malformed present source fails closed. Lower precedence
sources are validated even when subsequently overridden
(`src/registry.rs:447-562`).

Resolution returns a cloned name, normalized profile, source pathname, and SHA-256
digest of the **entire original source text**. Subsequent filesystem changes do
not alter the loaded selection. This is an in-memory snapshot, not authentication
of its producer, executable-content pinning, or automatic revalidation at use.
`ResolvedProfile` fields are public and mutable by the embedding caller.

Upsert validates the existing document and replacement before serializing,
then uses the profile filesystem helpers to write, synchronize, atomically
persist, and synchronize the parent directory. First creation is no-clobber.
Configuration reads use bounded UTF-8 reads, leaf `O_NOFOLLOW`/`O_NONBLOCK`,
and opened-file regularity/size checks. Persistence rejects a symlink final
parent, but does not descriptor-walk every ancestor or serialize concurrent
read-modify-write operations (`src/profile.rs:229-345`,
`src/registry.rs:565-604`).

`run_registry_setup` offers llama-cli, llama-server, Ollama, Copilot, Gemini, or a
custom executable; Claude is representable in the external provider enum but is
not a wizard choice. Setup performs explicit discovery, permits a numbered or
custom model choice, validates direct executable/model paths where applicable,
and qualifies using `Reply with exactly: OK`. Native qualification disables tools
and reserves 32 output tokens; external qualification uses no retries, a
30-second idle limit, 300-second attempt limit, and 64-KiB output bound.
Qualification success means the transport/process call succeeded; it does not
verify that the returned answer equals `OK`, populate capability-test lists, or
authorize later work. `--force` permits saving after qualification failure, not
after cancellation (`src/setup.rs:24-270`).

Separate exported `ModelProfile`, `load_profiles`, `upsert_profile`, and
`run_setup_wizard*` APIs still operate a command-template TOML array-of-tables
store, with a default `sav/config.toml` path. The CLI's shared registry resolution
does not fall back to that store. These are distinct observed library interfaces,
not interchangeable shared-registry schemas.

### Native model/runtime interfaces

The model boundary provides typed messages, tool definitions/proposals, requests,
finish classifications, optional provider usage/identities, ordered text/reasoning
deltas, and cloneable cooperative cancellation. A model tool descriptor contains
no executor. `ModelTransport::stream_with_deadline` defaults to ignoring the
override; direct HTTP transport overrides it (`src/model.rs`).

`AgentSession::next_request` selects `ToolChoice::None` when no tools were supplied
and `ToolChoice::Auto` otherwise. Host instructions remain the leading system
message; reasoning effort, tool definitions, and the selected model identity are
carried into the request (`src/runtime/session.rs:301-325`).

`runtime::NativeRuntime` consumes an `AgentSession`, transport, injected
`ToolExecutor`, fallible `EventSink`, cancellation token, context manager, optional
`Recorder`, and optionally a private `ControlMailbox`. The executor owns effects
and policy. There is no implicit process fallback or registry reload inside the
loop. Recording is optional; recorder defaults for some observation hooks are
no-ops, so durability depends on the supplied implementation.

`RunSummary` separates final answer, turns, executed tools, cancellation,
turn exhaustion, budget exhaustion, and failure. Success requires an answer
without an interrupted/failed disposition. Streamed text is provisional;
only a complete validated normal-stop answer becomes a final answer.
Operational events distinguish provider, estimated, and unavailable token
accounting. Live input and prior provider total are separate counters, while live
output adds the current attempt's character-derived estimate to accepted prior
output. Provider totals are retained independently rather than reconstructed as
input plus output (`src/runtime/session.rs:85-120`,
`src/runtime/driver.rs:419-432`).

### Observation and control interfaces

`RunJournal` writes version-one JSONL records with run ID, sequence, and an event
object containing a bounded type identifier. Owner-controlled `run_start` and
`run_end` delimit the diagnostic lifecycle. It is not a canonical checkpoint,
tool grant, or executable replay format. `JournalFollower` reads the original
held descriptor and reports explicit terminal completion, not completion at EOF
(`src/observation/journal.rs`).

`ControlServer` exposes only schema-one, nonzero-ID `Cancel` and `Guide` requests.
The private socket pathname is an explicit process-control capability, separate
from a journal path. Replies correlate request IDs and distinguish queueing,
cancellation requested, and rejection; queueing is not model delivery.
`bind_runtime_controls` rejects guidance/cancellation when no run is active and
never turns guidance into a new idle task (`src/observation/mod.rs:15-39`).

### Representative existing helpers

Prompt acquisition accepts direct text, regular non-link UTF-8 files, stdin, or
an explicitly invoked editor, with a 1-MiB nonblank prompt bound. Editor selection
uses `VISUAL`, then `EDITOR`, then `vi` and executes argv without a shell
(`src/prompt.rs`).

Command-template rendering tokenizes quotes without shell evaluation and expands
prompt, JSON prompt, context paths, target directory, and explicit reasoning
effort placeholders. Structured external argv instead substitutes recognized
placeholders in one pass, expands standalone `{context_files}`, retains unknown
placeholders literally, and bounds the rendered result to 256 arguments/2 MiB.
The two rendering APIs have different substitution/default semantics
(`src/command.rs`, `src/registry.rs:243-299`).

Catalogs preserve first occurrence/order of duplicate IDs, cap unique entries at
128, and discard a current-model ID absent from the catalog. HTTP discovery uses
Ollama `/api/tags` or llama-server `/v1/models`. Copilot/Gemini ACP discovery
starts one acknowledged host process, exchanges correlated `initialize` and
`session/new` requests with no MCP servers, and sends no inference prompt.
Unsupported provider-to-client requests, wrong IDs, malformed records, excess
output, and timeout fail discovery (`src/catalog.rs`).

The separate trajectory API appends/replays `TrajectoryEvent` JSONL and the
CLI `replay` summarizes those events; it does not execute recorded tools.
Unlike `RunJournal`, that recorder reopens a pathname, follows normal filesystem
resolution, and has no comparable record/total size, private-file, sequence, or
durability enforcement (`src/trajectory.rs`).

GBNF helpers generate grammars for primitive/object/array/enum schemas and tool
selection, not a full JSON Schema validator. The mixed optional-property branch
uses a repeatable property alternative rather than enforcing all required names
or uniqueness. No explicit depth/node/output cap is implemented in this helper;
it is distinct from direct transport's bounded output-schema validator
(`src/gbnf.rs`).

`offline_rust` returns fixed initialization/wrapper script text for a closed
`RustTool` set. Wrappers select an existing toolchain and inject offline,
locked, vendored Cargo resolution, including the delegated Clippy companion;
the module does not itself install, run, or sandbox tools (`src/offline_rust.rs`).

## Observed requirements and constraints

These are implementation-enforced conditions and caller obligations, not a
comparison with external intent.

- Native HTTP accepts only ASCII `http://` numeric-loopback endpoints with an
  explicit nonzero port, no user information/query/fragment, and no provider path
  other than an optional trailing slash. There is no hostname resolution,
  authentication configuration, proxy, redirect, remote HTTPS, or cloud SDK
  integration in this transport.
- Direct model requests bound messages to 1024, tools to 128, aggregate message
  text and encoded request to 8 MiB, tool descriptions to 16 KiB, and response
  bytes to a configured maximum at most 16 MiB. Output tokens, when present,
  must be 1–1,048,576. Model selectors must be nonblank, control-free ASCII
  and at most 256 bytes. Output schemas require object nodes, a supported keyword subset,
  at most 256 KiB, depth 32, and 4096 nodes; callable tool choice cannot be
  combined with an output schema (`src/direct_transport.rs`).
- Requests/streaming have overall deadlines, slot/first-token watchdogs, and
  optional semantic-progress cadence checks. Heartbeats and empty metadata do
  not count as token progress. Cancellation and socket deadlines are polled;
  callbacks and custom transports remain trusted, synchronous collaborators.
- Runtime limits validate positive wall time at most 24 hours, estimated
  token budget at most one billion, reserve at most 1,048,576, and turns 1–500.
  Defaults are 24 hours, 100 million estimated tokens, 1024 reserve, and 500
  turns. These are whole-prompt limits; guidance does not refresh them.
- Context accounting counts serialized canonical request bytes, escaping,
  tools, and framing plus response reserve using a four-bytes-per-token
  heuristic. It is neither an exact tokenizer nor a universal upper bound.
  Provider usage is separate from the precharged attempt budget.
- A complete turn must be a nonblank tool-free `Stop`, or nonempty `ToolCalls`.
  At most 32 calls with unique bounded non-NUL IDs, bounded names, object
  arguments, and at most 1 MiB encoded arguments per call are accepted.
  Invalid, length-limited, filtered, unknown, or inconsistent completions cannot
  directly dispatch tools (`src/runtime/session.rs:621-665`).
- Mailbox pending tasks/guidance share 32 messages and 1 MiB of text. Active
  guidance is at most 64 KiB; idle task text may use the full text bound.
  Editing/withdrawal is permitted only before claim. IPC narrows guidance to
  16 KiB and rejects blank text and terminal controls except newline/tab.
- Live journals cap a newline-inclusive record at 64 KiB, total bytes at
  64 MiB, and each follower poll at 256 records. IPC frames cap at 20 KiB;
  the server gives an accepted client a 250-ms exchange deadline, and client
  calls require a positive timeout at most five seconds.
- Process supervision validates idle time at most 3600 seconds, optional
  per-attempt time at most 24 hours, retries at most ten, and combined output
  at most 16 MiB. An absent attempt timeout is allowed. The observed opaque
  execution API explicitly forbids retries.

## Observed internal design and failure paths

### Native execution, accounting, and controls

The runtime starts a prompt-deadline watcher, owns the mailbox for the run,
attempts a session-start record, then prepares each request through
`ContextManager::prepare`. Preparation validates complete tool-call/result
groups, preserves system messages and outstanding user goals, retains the newest
safe unit, and compacts eligible older groups transactionally. Summaries are
bounded lossy user-role history explicitly labeled non-authoritative. Failure
leaves the supplied request and rolling summary unchanged. Legacy `compact` and
`maybe_compact` interfaces lack this full-request/reserve guarantee.

Before each provider attempt, estimated request cost plus output reserve is
deducted from the shared budget without refunds on interruption/failure.
Transient transport failures use deterministic capped exponential backoff;
attempt deadlines grow with attempt number but are clamped by remaining prompt
time. A length finish may regenerate with doubled reserve only if it still
fits context; no tools from the length-limited response run. Guidance preserves
the current attempt number/reserve rather than resetting the allowance
(`src/runtime/driver.rs:648-899`).

Generation-rate timing uses a `DecodeClock` spanning decoded-event observations,
subtracting callback handling time. First-event wait, terminal wait after the last
event, retry backoff, and tool execution are outside the observed decode interval.
A single buffered event has no measured interval and produces a zero rate rather
than division by a near-zero placeholder. Timing accumulates across failed and
length-regenerated attempts and into the run accumulator before steering/error
handling; live averages also include earlier attempts in the current turn.
Post-turn generation and average rates both use cumulative accepted output over
accumulated observed decode seconds. This is an observation convention, not
provider-internal generation timing or complete discarded-attempt token usage.
Elapsed prompt time starts with the prompt budget, including initial recording
(`src/runtime/session.rs:85-155`, `src/runtime/session.rs:699-742`,
`src/runtime/driver.rs:366`, `src/runtime/driver.rs:676-805`,
`src/runtime/driver.rs:906-936`).

A separate `Operation` token mirrors prompt cancellation, mailbox shutdown, or
pending guidance at approximately 10-ms intervals. Guidance interrupts quiet
generation and backoff without cancelling the whole prompt or interrupting an
already executing effect. Partial interrupted model output is not added as an
assistant message. Pending later calls from a superseded tool turn receive
explicit rejected results, preserving call/result pairing.

Mailbox locking linearizes submission classification, claim/edit/withdraw,
dispatch readiness, and final-answer completion. Guidance receives correlated
accepted/claimed/delivered, withdrawn, or dropped observations. The bridge's
acceptance reply is earlier and distinct from these delivery observations.
Delivery records are attempted before another provider request/effect.
Required recording failures stop subsequent work. A dispatch-record hook runs
before the final mailbox/cancellation recheck and host executor invocation.
The readiness point is not a grant; guidance arriving after that point belongs
to an already-started dispatch.

Non-repeatable effects use canonical action hashes and an eight-entry repeat
ring, progressing to rejection and a stalled-proposal circuit breaker.
Host-declared repeatable observations bypass the effect breaker and can emit
pagination guidance. The runtime does not automatically replay a tool,
prove filesystem change, invoke observation-invariant/reasoning detection, or
apply a temperature change merely because the shared detector supports those
operations (`src/runtime/driver.rs:515-610`, `src/loop_detection.rs`).

Tool previews include observed exit/status/timeout/cancellation/output-limit
flags and are bounded to an approximately JSON-encoded 8-KiB envelope.
Invalid UTF-8/NUL-bearing output is replaced with byte-count/SHA-256 metadata,
not lossy binary payload. Text is not generically secret-redacted. Full
`ToolOutcome` data still reaches a recorder, whose storage/redaction policy is
owned by the host (`src/runtime/session.rs:347-412`).

On exit the driver drains withdrawal/drop notices, ends mailbox ownership,
clears invalid final answers, and attempts terminal recording even after an
inner failure. Recorder terminal failure returns a recording error including
the original failure description. Some errors return before a terminal sink
event; callers must handle the returned `Result`, not rely exclusively on
`Finished`/`PromptEnd`/`Failed`. Watcher drops notify and join their threads.
Executors/transports/sinks/recorders must cooperate: Sav cannot preempt a blocked
injected callback or force cancellation of an arbitrary executor.

### Bounded live journal and local IPC

Journal creation serializes/validates initial metadata before reserving a
no-clobber filename, then writes and synchronizes the start record. Path opening
walks ancestor directories with held descriptors and `openat` no-follow flags;
the leaf is nonblocking, close-on-exec, and checked as a regular file.
Creation requests owner-only read/write permissions. The writer and follower
retain original descriptors across pathname replacement
(`src/observation/journal.rs:317-385`).

Record serialization stops at its byte bound before append. Validation failures
do not append; actual write/sync failure poisons the writer. Explicit
checkpoints synchronize prior diagnostics before host effects. Finish appends and
synchronizes a bounded terminal disposition. Total-capacity exhaustion does not
reserve room for a final record, so completion recording can itself fail.

The follower retains partial live tails, enforces version/identity/contiguous
sequence, exactly one initial start, bounded event types and terminal disposition,
and rejects data after termination. Malformed polling poisons further polls.
EOF without `run_end` or with a partial final record is incomplete; it is not
proof of rollback, failure-free execution, or known effect disposition.

Controls use a generated private directory (0700), Unix socket (0600), and one
owned listener thread. A bounded newline frame is schema-validated before the
host callback; replies are validated/correlated before sending. Nonblocking
connect plus poll/read/write deadlines bound exchanges. Malformed requests do
not invoke the callback. Server drop sets shutdown, joins the listener, and
removes the owned directory/socket (`src/observation/control.rs`).

The control callback is trusted to enqueue/acknowledge promptly; its execution
is not itself time-limited. The pathname must remain outside agent context and
journals, which this generic mechanism cannot enforce for its caller. There is
no peer-credential authentication, per-request deduplication, or same-UID
isolation. Client metadata checks cover the socket/final parent, not a
descriptor-anchored full ancestor walk. Diagnostic/event payloads are not
generically redacted or safe terminal-rendering output.

### Opaque supervision and cancellation

Supervision uses `Command`/literal argv, null stdin, piped stdout/stderr, and a
fresh process group. No implicit shell is involved, although an explicitly
selected shell/executable retains its own semantics and ambient host authority.
`run_supervised_observed` accepts a cancellation token and fallible live byte
observer; bytes remain opaque and are never decoded into native tool authority
(`src/supervisor.rs:349-369`).

Two nonblocking reader threads use an atomic combined output budget and a
16-slot bounded channel with 4096-byte chunks. Monitoring polls cancellation,
optional wall timeout, child exit, output, and idle/repetition conditions.
Observer failure stops monitoring. Cleanup kills the owned process group,
waits for the child, drains accepted output, and joins readers on normal and
monitor-error paths. Drain timeout is one second; escaped descendants retaining
output produce `OutputStreamsRetained` rather than an indefinitely joined reader.
There is no containment or termination guarantee for a descendant that escapes
the process group (`src/supervisor.rs:465-770`, `src/supervisor.rs:866-907`).

General supervision may retry idle/repetition failures, with caller-visible
prior-effect uncertainty notices; nonzero exit, output overflow, cancellation,
and attempt timeout are terminal. The observed opaque API refuses any nonzero
retry allowance. Cancellation/attempt-timeout errors take priority after cleanup.

Signal handling installs one process-global SIGINT/SIGTERM handler. Both signals
set a shared atomic flag and forward SIGINT to the single registered group.
The two installation calls are the documented unsafe sites; installation failure
is logged rather than returned. Concurrent independent supervisors/watchers
share one group slot and a consuming interrupt flag, not a per-run signal
registry (`src/interrupt.rs`, `src/runtime/session.rs:708-742`).

## Bounded repair observations, unresolved findings, and limits

These conclusions come from current source paths, not implementer descriptions
or reproduced test runs. No statement determines compliance with external intent.

### Re-inspected mechanisms

- **External-profile retry policy:** `src/main.rs:692-701` derives zero retries
  for an external profile and returns an invalid-policy error for positive
  explicit retries. Both forwarding and JSON capture use this derived policy.
  `tests/registry_cli_policy.rs:111-149` checks default one-attempt behavior after
  a repetition failure, positive-retry refusal before spawn, and explicit zero,
  in both output modes. The source no longer exhibits the previously observed
  profile retry bypass. Explicit command retries remain a distinct caller-chosen
  authority surface (`tests/registry_cli_policy.rs:152-188`).
- **Profile model bounds:** `src/main.rs:574` now calls
  `native.transport_bounded(timeout, arguments.max_response_bytes)`.
  `src/registry.rs:147-166` takes the smaller profile/caller deadline and passes
  the caller output cap into validated transport construction. Profile mode
  rejects explicit slot/TTFT overrides in CLI parsing instead of silently
  accepting them (`src/main.rs:164-171`). Source tests cover unary/streaming
  response overflow, a short caller deadline, and invalid/inapplicable values
  before provider contact (`tests/registry_cli_policy.rs:209-335`). The earlier
  ignored-bound mechanism is absent from the re-inspected path.
- **Tool-free native composition:** `src/runtime/session.rs:316-320` selects
  `None` for an empty tool list, satisfying the direct validator's condition at
  `src/direct_transport.rs::validate_request`. Tests assert both choice branches and invoke
  that production validator with a no-tool session request
  (`src/runtime/accounting_tests.rs:45-71`). That directly covers validation
  composition, not an end-to-end runtime/network session.
- **Live counters and timing:** the driver supplies distinct cumulative input,
  provider total, and accepted output (`src/runtime/driver.rs:425-432`).
  Live output is cumulative, and retry decode timing is accumulated outside the
  attempt loop and into the shared run state before error/steering disposition
  (`src/runtime/session.rs:85-155`, `src/runtime/driver.rs:676`,
  `src/runtime/driver.rs:803-805`). Counter, production-loop, first-token/
  presentation exclusion, and retry-time tests are present at
  `src/runtime/accounting_tests.rs:90-400`. The previously observed counter
  conflation and retry-local timing reset are absent from these paths.
- **Native selector consistency:** `NativeModel::validate` and inference
  `validate_request` now call the same `validate_model_selector` helper
  (`src/registry.rs:96`, `src/direct_transport.rs:710-724`). The helper rejects
  blank, over-256-byte, non-ASCII, or control-bearing values before inference
  I/O. Registry tests reject 257-byte/non-ASCII values through both parsing
  and explicit native validation, and accept exactly 256 bytes
  (`tests/registry.rs:39-55`). Direct-transport tests reject those values plus
  newline, NUL, and whitespace-only selectors without connecting, for both
  providers and unary/streaming paths (`tests/model_transport.rs:539-571`).
  Capacity discovery retains its separately scoped bounded/control-free
  model-ID check (`src/direct_transport.rs:222-234`); this observation does
  not imply all provider discovery identities use the inference selector rule.

No new concrete failure was identified in this bounded inspection of those
repairs. This is not an assertion that every timing, authority, or lifecycle
interleaving is tested.

### Unresolved independent finding

**Concurrency/lifecycle limitation: process signal ownership is singular.**
   Registration overwrites one global PGID (`src/interrupt.rs:88-94`).
   Supervisor cleanup clears it unconditionally
   (`src/supervisor.rs:299-300`, `src/supervisor.rs:551`), even though a
   conditional-clear helper exists. Concurrent runs can lose another live
   run's forwarding registration or consume its interrupt flag. Callers need
   serialized ownership or independent cooperative tokens; no such serialization
   is enforced by these public supervision APIs.

Additional boundaries requiring caller judgment are the non-sandboxed external
process authority, secret-bearing event/output handling, trusted nonblocking
callbacks, heuristic context/token estimates, public snapshot mutability,
non-transactional concurrent registry updates, partial-schema GBNF behavior,
and the less restrictive separate trajectory API described above.

## Test-source coverage and execution limitations

The inspected test sources provide the following evidence of intended checks.
The workspace run below supplies aggregate passing execution evidence, but does
not by itself map each source assertion to a named executed test:

| Source | Observed test cases |
| --- | --- |
| `tests/registry.rs` | Whole-profile precedence, source/digest snapshot stability after file change, schema/type/endpoint/credential/bounds refusal, native selector rejection at 257 bytes/non-ASCII through parsing and explicit validation, exact 256-byte acceptance, disabled profiles, malformed/missing sources, symlink upsert refusal, literal one-pass argv, read-only inspection, and one profile-selected native CLI request. |
| `tests/registry_cli_policy.rs` | External-profile one-attempt/default/explicit-zero semantics, positive retry refusal before spawn, preserved explicit-command retry choices, unary/streaming caller response/deadline bounds, and pre-contact rejection of inapplicable watchdogs/invalid limits. |
| `src/runtime/accounting_tests.rs` | No-tool/with-tool request shape, production direct-validation composition, deterministic decode-clock arithmetic, cumulative live input/output/provider totals, first-token/presentation/backoff exclusion, retry decode accumulation, two-turn production-loop counters/rates, and initial-recording inclusion in elapsed time. |
| `tests/runtime_controls.rs` | Quiet-generation interruption, provisional-output exclusion, edit/withdraw/queue bounds, retained active-effect result and rejected later calls, shutdown, backoff attempt preservation, recording failure before presentation/dispatch, dispatch-recording guidance race, withdrawal after interruption, final-answer/submission classification, retained token charge, attempt cap, and shared wall deadline. |
| `tests/observation.rs` | Live checkpoint/tail following, held-descriptor replacement behavior, 256-record batches, sequence/version/run/link/special-file rejection, atomic bounded serialization, private socket modes/drop cleanup, bounded idle client/malformed request handling, late-guidance rejection, and total journal capacity refusal. |
| `tests/external_supervision.rs` | Opaque byte delivery, cancellation/observer-failure termination, retry refusal, and pre-cancel refusal before spawn for the observed library API. |
| `tests/supervisor.rs` | General retry uncertainty, nonzero no-retry, idle/attempt/output limits, process-group descendant cleanup, and escaped retained-pipe termination of the supervisor wait. |
| `tests/model_transport.rs`, `tests/model_capacity.rs`, `tests/loaded_model.rs` | Provider wire mapping, explicit/non-success finish handling, output bounds/schema fields, native selector rejection before connection for both providers and unary/streaming paths, reasoning separation, malformed/duplicate/truncated response refusal, streaming/chunking, cancellation/deadlines/cadence, selected-model serving capacity, and loaded/router model identification. |
| `tests/command.rs`, `tests/profiles.rs`, `tests/setup.rs`, `tests/catalog.rs`, `tests/cli.rs` | Representative argv/JSON rendering, command-profile persistence, setup qualification/force/selection and acknowledgment paths, HTTP/ACP discovery correlation, and CLI acknowledgment/output/profile-store behavior. Some CLI/catalog cases were indexed by test name rather than fully traced. |
| `tests/gbnf.rs`, `tests/trajectory.rs`, `tests/loop_detection.rs`; source-local unit tests | Grammar string-shape/error cases, trajectory roundtrip/error cases, hash/repeat-detector cases, retry arithmetic, assistant final-answer helper, legacy context compaction, signal forwarding, and wrapper-script content assertions. |

No Sav-local dedicated tests of `ContextManager::prepare` malformed-group,
transactional failure, or first-request reserve boundaries were found in the
inspected sources; runtime-control tests exercise successful preparation
indirectly. The new CLI policy and accounting tests cover the formerly missing
repair cases described above. Their timing assertions use deterministic clock
arithmetic or bounded synthetic sleep fixtures, not actual provider decode
telemetry. The new no-tool case directly checks validation but does not execute
the native loop through a real HTTP endpoint. No newly inspected dedicated
regression checks decode-time retention specifically across guidance or
length-regeneration, nor concurrent signal-owner isolation.

### Inspected pre-repair workspace execution evidence

The caller reported that
`CARGO_TARGET_DIR=/opt/target cargo test --offline --locked --workspace --no-fail-fast --quiet`
exited 0. The observer read and mechanically summarized the supplied log at
`/home/stefan/.copilot/session-state/13dd58ac-9d6a-4316-9d9b-bada72cc2b4c/files/workspace-tests-refreshed.log`:
102 test-result summaries, all `ok`, totaling **1687 passed, 0 failed, and
14 ignored**. Those totals corroborate the supplied report; they are
workspace-wide, not a Sav-only count. The caller identified the ignored cases
as existing; their provenance was not independently checked against history.
This run predates the currently observed repairs and must not be treated as
evidence that the repaired workspace has passed its full suite.

The caller additionally reported successful workspace all-target Clippy with
`-D warnings`, ordinary workspace rustdoc, and strict Sav/Skott rustdoc. Their
logs were not inspected. Strict whole-workspace rustdoc was reported to encounter
unchanged warnings in other components; that is not recorded as a successful
strict workspace gate, nor were those peer sources or their change status
inspected.

### Reported post-repair targeted execution evidence

Implementers reported **41 targeted CLI/registry tests** and **103 runtime tests**
passing, together with strict Sav Clippy and formatting. No corresponding output
was supplied for inspection in this refresh, so these remain reported results,
not observer-run or independently log-verified results. At that refresh full
post-repair workspace validation had not yet been run according to the caller;
a subsequent reported run is distinguished below. No test
selection, coverage percentage, or current workspace-wide gate is inferred from
those counts.

### Reported execution before the final selector follow-up

The orchestrator reported **1743 passed, 0 failed, 14 existing ignored tests,
and 104 successful target summaries**, plus successful strict workspace all-target
Clippy, formatting, release build, ordinary documentation, and strict Sav/Skott
documentation gates. No corresponding logs were inspected in this follow-up.
These are reported pre-follow-up results, not execution evidence for the latest
selector changes. The fresh package gate and final integrated rerun were still
pending when supplied; neither is recorded as completed. The observer ran no
additional checks.

This execution evidence does not resolve the source-based findings or establish
coverage of real provider accounts, installed external agents, filesystem faults,
same-UID adversaries, arbitrary callback stalls, non-Linux operation, or every
host integration. No peer implementation, production code, or test code was
changed or inspected beyond the stated source boundary.

## Long-session source-observation supplement (2026-10-28)

**Evidence boundary:** Source/test observations only. No commands, tests, or builds were executed. Test assertions are not executed proof; these observations do not certify compliance.

`AgentSession` owns conversation messages, model identity, system instructions, tool definitions, and the current answer. `ContextManager` retains summary and compaction count across its caller-controlled lifetime. Each runtime invocation separately initializes task budgets, progress totals, retry state, unattended-turn accounting, and action tracking.

Defaults impose **no turn ceiling, wall cutoff, or cumulative-token cutoff**, with a 1,024-token response reserve. Default retries permit three attempts with two-second initial exponential backoff, capped at thirty seconds. Attempt deadlines grow with attempt number, subject to remaining task time. Length termination may regenerate with a doubled output reserve when context capacity permits.

The mailbox allows 32 pending submissions and 1 MiB combined text. Active guidance is bounded to 64 KiB; idle task submissions may consume the full byte allowance. Editing/withdrawal ends at claim. Actual delivered guidance renews unattended-turn and generation-attempt allowances, not task time, cumulative token charges, or reported turn totals. Interrupted attempts retain conservative estimated-input-plus-reserved-output charges.

Generation uses operation-scoped cancellation monitored for guidance and task cancellation, including quiet providers. Executing tools receive task cancellation instead: guidance does not interrupt an already-started effect. Dispatch recording precedes execution and another control check. Stale undispatched calls receive paired rejection results. Only complete validated turns authorize tools; earlier effects are not rolled back.

Advisory repeated-read tracking uses a FIFO capped at **1,024 distinct hashes**. Duplicates do not refresh their position; another distinct insertion evicts the oldest. Repeatable reads bypass the separate effect breaker. Forgetting a hash removes advisory memory, not read permission. Both structures are task-local.

Context preflight estimates serialized bytes plus framing at four bytes per token, includes response reserve, validates complete tool/result groups, and preserves systems, outstanding goals, and the newest group. Capacity-based retention starts above approximately 75% utilization and targets approximately 65%. Summaries are bounded to 4,000 characters, lossy, and nonauthoritative. Irreducible history fails atomically, including at the 1,024-message boundary.

Direct transport separately bounds request/message text to 8 MiB, responses to 16 MiB, tools to 128, and individual deadlines to 24 hours. Journals bound records to 64 KiB and rotate into no-clobber 64-MiB segments without an aggregate segment cap. Followers retain partial tails and original descriptors, validate continuations, and return at most 256 records per poll. EOF alone remains incomplete.

Terminal records now force a tail check even in the final batch slot. Currently readable trailing bytes cause failure before terminal success returns; `end_of_input()` also rejects previously failed followers. The inspected regression asserts clean-tail acceptance and garbage/newline rejection at record counts 256 and 512, bounded batches, and failed-follower finalization rejection. Earlier inspected assertions cover guidance accounting, FIFO eviction, rotation, and malformed continuations.

### Source-derived counter addendum

**Sav addendum — source-derived:** `ContextManager::prepare` saturating-increments its counter once when successful preparation removes history or changes the rolling summary—not once per removed turn. No-op preparations and errors leave the counter unchanged; errors also preserve the request and summary. Successful no-ops may still set `max_output_tokens`. Legacy `compact` increments on its rolling branch, not its short-history no-op. Skott’s `protected_message_count_limit_is_exact_and_failure_is_atomic` asserts that 1,024 protected messages succeed without compaction or message changes; 1,025 yield `InvalidModelTurn` with the entire request unchanged. Both cases assert an empty summary and zero counter.

No commands, tests, or builds were executed; these are source observations and test-source assertions, not compliance certification.

## 2026-11-03 capacity fixture observations

Independent `sav-fixture-observer` inspected only `tests/model_capacity.rs`,
`tests/model_transport.rs:1690-1765`, and `src/direct_transport.rs:210-350`.
It excluded intent, queues, prior records/reviews, history, logs and peers.
No tests or other checks were executed by the observer.

- llama-server discovery first requests `/models`, selects an exact model `id`,
  and reads `context_length`. Only the literal HTTP 404 error pattern triggers
  model-qualified `/props` fallback. Standalone capacity reads runtime `n_ctx`,
  not `n_ctx_train`.
- Ollama requests `/api/ps`, matching `name` or `model`; untagged requested
  names also match `:latest`. Its fixture does not expect a llama-server probe.
- Test assertions cover query escaping, absent/runtime capacity, invalid
  numeric/string metadata, model matching, cancellation and unsafe endpoints.
  The slow-header assertion returns 32768 after a 15250-ms standalone delay,
  following router 404, within a configured 25-second transport budget.
- These assertions are not executed results. This scope does not exercise
  successful router discovery or non-404 router failures. Helper internals and
  constant values were not inspected. Blocking fixture accepts have no separate
  timeout, and the observed slow-header test used single request reads.

After observation, the implementing context replaced the slow-header fixture's
single reads with complete, 4096-byte-bounded header reads for both exact routes
and made response-write failures explicit. The observer did not reinspect that
follow-up. No transport authority or deadline semantics were changed.

The separate source-blind `sav-fixture-comparator` found no demonstrated scoped
contradiction between local intent, these observations and attributed execution.
It retained successful-router/non-404 coverage and helper-inspection limits;
test and lint outcomes were attributed, not independently verified. At comparison
time the complete-header-read follow-up remained an observation gap.

A subsequent clean-slate `sav-header-observer` read only the final slow-header
test. It observed sequential `/models` 404 and `/props?model=cold-model` 200
requests, complete one-byte-at-a-time header reads capped at 4096 bytes with
three-second read timeouts, explicit response-write failures, and the 15250-ms
delay with a configured 25-second budget and `Some(32768)` assertion. It ran
nothing; this closes the narrow source-observation gap, not production
deadline/elapsed-time verification.

The implementing context's final all-feature workspace nextest run passed
2219 tests with zero failures and 15 existing skips. Strict workspace Clippy,
formatting and the workspace documentation test passed. These are attributed
execution results, not acceptance, review receipts or broad certification.

## Workspace offline wrapper observation — 2026-11-07

Independent `source-only-live-records` read `offline_rust.rs`, its inline tests,
export and Cargo manifest without intent, queues, prior repository IMPL,
docs/reviews, chat/session checkpoints or Git history/diffs. It ran no
tests/builds and characterized no other Sav subsystem. These are scoped
extracts of its source-derived record, not implementer certification.

`INITIALIZE` creates private selection settings and links mounted read-only
registrations/default facade; it copies no compiler installation and installs
nothing. `RustTool` limits rendering to eight fixed tools; rendering itself has
no I/O. Quoted argv and fixed tool names are passed through native Rustup
selection, including explicit leading `+name`, rather than command evaluation.

`wrapper` uses `/usr/bin/rustup` and adds offline/locked Cargo and Clippy flags.
`workspace_wrapper` uses mounted `/rust/rustup` and adds offline without forced
locked resolution. Explicit caller `--locked` remains forwarded. Both use fixed
`/rust/vendor` source resolution and optional fixed native config; neither
requires vendor receipts, hashes Cargo.lock nor inventories packages.
Cargo working-directory and compiler source remapping remain quoted,
environment-controlled conveniences, not authorization. Delegated Clippy
strips only its leading subcommand token.

The generator grants no host authority and has no supervision, recovery or
resource catalogue. Missing native resources/commands fail through shell/exec
status. Optional tools can be rendered when absent. Isolation, no-install
policy, read-only ownership and safe host environment are caller obligations;
offline/locked wrapper text is not mandatory network confinement or a guard
against direct alternate executables.

Inline tests assert rendered strings, not native shell execution. Observed
Skott consumer tests execute lock resolution, vendored Clippy and native
compile/fmt/check/test/doc chains with independent optional-component failure.
Parent-attributed final Galla+Sav+Skott 1046/1046 passed
`d98adaee-bb82-463d-849b-a366a791ee8a`; explicit isolation and exclusive checkout
passed `42ed4b28-e551-48a6-8a73-816bab9bfe25` and
`c901e06d-9fe5-4523-90da-50145bd8433b`. Strict checks and matching consumer
release binaries passed. These are not independent executions, protected-
consumer certification, acceptance or review receipts.

### Separate source-blind comparison

`source-blind-live-comparison` compared current local intent and fresh
independent observations with attributed execution results, without raw source,
test source, old repository IMPL, queues, Git/history or prior reviews. It ran
nothing. Workspace offline/no-forced-lock versus protected locked rendering,
literal selection/argument handling and caller-owned authority correspond
within this bounded wrapper scope. Unobserved protected consumers and scripts
alone are not independently qualified isolation/network guarantees.

The separate Skott lost-update qualification and linked-root snapshot gap
remain for explicit human arbitration; they are not resolved by wrapper string
tests or attributed consumer success. No acceptance, receipt, certification or
accepted-revision/revalidation update is implied by completed review work.

## Native wrapper observation (2026-11-07 UTC)

Independent source-only observer `d38462f8-d2f9-4d78-a5bb-c512f6458890`
derived the Sav section of
[`native-cache-observation.md`](../docs/reviews/native-cache-observation.md).
It excluded intent, queues, prior records/reviews and history and executed no
checks. Observed initialization copies only rustup settings into private
administration and links read-only installations/native data. Protected wrappers
inject offline/locked resolution; workspace wrappers inject offline only.
Callers retain validation, mounting and execution authority. Scripts alone
provide no supervision or installation authority. No acceptance is inferred.

Separate source-blind comparer `a6add327-2a55-4006-b3f6-b2750041ff26`
established scoped script correspondence, not execution/isolation certification,
in [`native-cache-comparison.md`](../docs/reviews/native-cache-comparison.md).
