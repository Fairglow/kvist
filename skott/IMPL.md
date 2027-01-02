<!-- kvist-implementation-record-version: 1 -->
# Component Implementation Record

## Observed public contract

Aggregate of 3 evidence fragments; not acceptance.

# Synthesized source-only observations

Phase: source-only observation for three fragments. These are new observations, not prior reviews or acceptance. No build/test execution evidence was provided; all pass/fail claims remain unknown.

## Fragment 1
- Partial source: tui/app.rs ends mid-format!; later fragments absent.
- Tests observed encode constraints:
  - CLI: host-turn/host-exec constraints and headless prompt requirement.
  - Config resolver: local precedence then XDG.
  - BlockBuffer: paragraph and fence flushing.
  - file_tools: no-follow, bounded pages, atomic replace, strict patch.
  - session_log: private no-clobber files.
- Suspected unverified discrepancies:
  - ToolPolicy::from_policy_table appears private in config but is called via crate::tools::ToolPolicy in Config::validate.
  - sandbox::filter_environment may allow caller-provided HOME/PATH to override sandbox defaults.
  - rust_environment test comment claims same-length fixtures, but observed byte lengths differ.
  - file_tool.rs uses nix::libc flags while other files use nix::fcntl::OFlag.
- Missing: full TUI, sav/galla contracts, build/test output.

## Fragment 2
- Fragment starts mid-expression; earlier source absent.
- TUI app/render/mod/startup/theme files include unit tests for event folding, stats formatting, reasoning collapse/resize/theme, menu keys, OSC-52 clipboard, layout backgrounds, turn-cap resolution.
- compliance_review_progress_visibility.rs contains #[test] functions with comments only and no assertions; they would pass trivially if compiled.
- progress_display_boundary.rs redefines local bounded_text/printable and does not call production crate functions, so it does not verify the live/transcript pipeline.
- compliance_review_transcript_scoping_rotation.md is prose; referenced transcript_recording.rs is absent, so claims are unverified.
- Integration tests reference CARGO_BIN_EXE_skott, git, and network behavior, but no execution output is provided; pass/fail unknown.

## Fragment 3
- Fragment is Rust test source; test_evidence is empty, so no run results or pass/fail are observable.
- Tests assert sandbox/toolchain/file/registry/CLI/PTY/steering/subprocess behavior through SandboxExecutor, ToolRegistry, HostExecutor, canonical_path, etc.
- Many tests require host prerequisites: bwrap, rustup, galla runner, cargo-nextest, native Rust registry, repo justfile, nextest.toml, installed toolchains/targets.
- Some tests spawn the current test binary, PTYs, tempdirs, and subprocess fixtures; they assert bounded output, cancellation, cleanup, and no host leakage.
- Missing: implementation modules, fixture scripts, config/justfile, Cargo.lock, test logs.

## Combined evidence limitations and tradeoffs
- The fragments are partial and do not establish a complete design, intended behavior, or runtime correctness.
- Source and test names show intended constraints, but absent execution evidence prevents verification.
- Several tests are weaker than they appear: comment-only tests provide no behavioral check, and a local-boundary test reimplements helpers instead of exercising production code.
- Integration and host-dependent tests encode valuable operational constraints but are not verifiable in this evidence set and may require privileged/host tooling.
- No concrete unresolved human decision is identifiable from the supplied fragments.

## Observed requirements and constraints

Only source/test evidence was supplied. This is observation, not acceptance.

## Observed internal design and failure paths

Source evidence digest: sha256:defd7384a3cbb3cb619cc3528d63fe710ba2a9ed3828a32b116d38226464c503

See the independent report for observations and evidence limitations.

### ACP relay connection failure and teardown (prior qualification)

The relay allows two seconds to connect to the configured loopback endpoint.
A connection failure interrupts ACP reads. Skott reports the endpoint and OS
error after teardown unless cancellation, cleanup, or observation takes
precedence. Skott cancels and joins the relay after the ACP session returns.

The opt-in `shared_copilot_edits_and_cancels_in_galla_with_local_inference`
test passed with installed Copilot and Galla. A scripted loopback HTTP
fixture, not a real model, drove a workspace edit and verified SIGINT exit
130. With the listener closed, Skott reported the refused endpoint and
exited unsuccessfully within ten seconds without falling back to the host.

### Shared external execution and provider relay (scoped source-only observation)

Skott distinguishes profile selection from execution authority. Confined ACP
verifies the effect executable's SHA-256 and requests a Galla session; host
execution is explicit, not a fallback. The broker fixes the endpoint and
model, filters Chat Completions traffic, and requests one choice of at most
4,096 tokens. Listing does not connect. A confined hosted prompt checks the
private provider socket before launching the effect runtime; the broker checks
the socket again and verifies the peer UID on connection. The Galla listener
and Skott broker are run-scoped. The broker supplies neither credentials nor
a Copilot subscription connector.

Each confined run checks workspace entries relative to an open root with
`openat2`, rejecting links and mount crossings, including same-filesystem bind
mounts. This is a preflight: launch uses the workspace path, not the checked
descriptor. Hosted broker I/O errors, including timeouts, surface as provider
failures on uncancelled runs; `EndTurn` with zero completed exchanges is
rejected. That establishes an exchange, not that the provider authored the
final answer. Socket peer credentials establish UID, not account identity.
Local replies receive the configured model label without identity verification.

**Attributed execution evidence, not acceptance:** the public CLI suite passed
with Copilot and Gemini host fixtures. Installed Copilot and Galla performed a
tool edit and cancellation with synthetic model peers; the hosted fixture saw
the `apply_patch` result on the next inference request. Separately, the
installed ELF returned SDK protocol 4 to a framed `connect` in Galla with no
relay, model or account. Neither that handshake nor the tool fixture tested
subscription inference, account entitlement or a live provider's behavior.

### Host external prompt sessions (scoped observation)

With `--allow-host-execution` and without `--acp`, shared Copilot and Gemini
profiles run one unconfined subprocess per prompt in the workspace, passing
`--prompt=...` as a literal argument. Copilot uses `--yolo`, clears routing
and approval overrides, and parses JSONL; success requires a zero result, a
final answer, and verification of any explicitly selected model. Gemini
uses `auto_edit` and parses one JSON response. Native tool, context, token,
and turn controls are unsupported; runs do not retry. Optional journals
record redacted metadata, and token usage is provider-reported, not estimated.

Scripted fixtures verified transport selection, literal arguments, metrics,
journal redaction, and Copilot failures for permission denial, model
mismatch, missing result, and nonzero process exit. Targeted external-agent,
startup, public-contract, and headless CLI checks passed. No authenticated
provider was invoked.

The full Skott suite also ran. Its native control-socket location test and
the workspace-sandbox test (via Galla's log-routing contract test) failed.
The targeted fixture results are not component acceptance.

### Krona workspace (scoped source-only observation)

`src/krona/navigator.rs` exposes a fixed MCP read allowlist, a workspace
tool, and a terminal Kvist handoff proposal. The navigator does not call
`WorkspaceHost`; the frame receives the proposal after the worker joins.
`src/krona/native.rs` correlates live Bark results before starting fresh
interpretation with the original request and bounded observations. The
trusted, focus-bound approval path remains separate from handoff proposals.

`tabs.rs` separates view identity from its direct-key slot. Overflow tabs
remain reachable through the picker and cycling; the fixed Krona tab
cannot close. `terminal.rs` handles global input before dispatch to the
focused pane. Local documents enter `DocumentViewer::from_source` through
the host; opening one does not add its contents to the navigator context.
`session_log.rs` resolves private retained transcripts by native session
identifier and scope without opening a control endpoint. A retained
transcript is potentially sensitive operational history, not an execution
grant or protected evidence.

The Maerg PTY fixtures exercise focus, cancellation, native input,
retained inspection and reactive execution. The Blad embedding contract
fixture checks host-owned text, syntax precedence and resolved theme
settings. This is source and fixture evidence, not component acceptance.

The navigator gives the model a typed `verify --fix` handoff example.
It has no separate model-round cap: inference retains 90-second and
60,000-token budgets, and the ninth supplemental read is rejected without
ending the invocation. Successful admission registers the Bark tab without
changing focus; `Ctrl+B` focuses the same tab. Execution and cancellation
of admitted commands belong to Bark, not the navigator.

The 36 Maerg Krona contract cases passed in the observed run. A scripted
provider proposed `verify --fix`; the unconfigured fixture returned a
native verification failure without changing focus or editing the queue.
Another case dispatched a command after eight successful reads and a
ninth-read refusal. This does not establish live-model behavior or
successful verification of a configured project.
