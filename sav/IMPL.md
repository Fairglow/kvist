<!-- kvist-implementation-record-version: 1 -->
# Component Implementation Record

## Observed public contract

# Source-Only Observation Report

## Evidence and limits
Only supplied excerpts were available: `src/security_audit.rs` lines 1-40, `src/runtime/context.rs` lines 1-40, and `tests/compliance_review_layered_runtime.md` lines 1-33. The snapshot lists 71 source files, but most cited files and implementation bodies were not included. No tests were executed; this is source-only observation.

## Verified excerpt facts

### `src/security_audit.rs`
- The module describes itself as observational and says it avoids self-certification.
- It defines `AUTHORIZATION_DELEGATED` and `GUIDANCE_CLASSIFICATION_ATOMIC`.
- It states that tool execution authorization is delegated to a host-supplied `ToolExecutor`, citing `src/runtime/session.rs` and `src/runtime/driver.rs`.
- It states that guidance versus task classification is atomic under a mutex and that claimed guidance cannot be edited or withdrawn, citing `src/runtime/control.rs`.
These are verified as statements in the excerpt, not verified as implementation behavior.

### `src/runtime/context.rs`
- `estimate_tokens` uses a deterministic UTF-8 byte heuristic with `BYTES_PER_TOKEN` equal to 4 and `div_ceil`.
- Overhead constants are present for request, message, and tool-definition framing.
- Module documentation says `ContextManager::prepare` is the authoritative budget boundary, preserves system instructions and the latest user goal, and fails if the canonical request plus response reserve does not fit.
- The excerpt does not show `prepare`, response-reserve calculation, tool-group validation, or compaction behavior.

### `tests/compliance_review_layered_runtime.md`
- The record contains a verdict that the ownership and authority boundary is maintained on source.
- It asserts that model and adapter types do not authorize effects, enable capabilities, or carry credentials.
- It asserts that no Kvist, Rig, or provider-SDK type is imported.
- It records an open arbitration item M-1: capability-state and redacted-event interfaces are defined but not yet consumed by the loop.
- It records a methodological deviation: a source-derived comparison rather than the source-blind runbook pass.

## Suspected but not established
- The security-audit invariants are plausible, but the referenced implementation files are not in the excerpt set. The claim that Sav never authorizes tool effects cannot be proven from 40 lines of documentation.
- The compliance verdict is a markdown assertion in the supplied test record, but the source-only evidence supplied here does not independently verify imports, type roles, or loop consumption.
- Context budget behavior remains unverified beyond the heuristic and documented intent.

## Discrepancies and coverage gaps
- `security_audit.rs` cites `session.rs`, `driver.rs`, and `control.rs`, which are absent from the supplied path map or excerpt set.
- `context.rs` documents `prepare` as authoritative, but the implementation is not visible.
- The compliance record asserts absence of provider-SDK imports and credential carriers, but no import scan, dependency list, or full source view is provided.
- No executable test evidence was supplied to confirm behavior; only a markdown compliance record is present.

## Missing checks
To establish intended design, the reviewer would need exact excerpts for: `ToolExecutor` definition and call sites, `ControlMailbox` claim/edit/withdraw logic, `ContextManager::prepare` budget and reserve logic, tests asserting delegated authorization and context preflight, and dependency/import evidence for provider-neutral boundaries.

## Conclusion
No concrete defect is verified from the supplied excerpts. The evidence shows documentation of authority delegation, heuristic context estimation, and a compliance record with open items. Source-only observation cannot certify the stated security or compliance invariants.

## Observed requirements and constraints

Only source/test evidence was supplied. This is observation, not acceptance.

## Observed internal design and failure paths

Source evidence digest: sha256:5d1e6fd9c42f0cc725487705ddcc83639b6334c9c9ae3de5e1ae0db72f7bd38e

See the independent report for observations and evidence limitations.

### ACP reported model identity (scoped source-only observation)

When supplied an expected model, the driver checks `session/new` results
and `config_option_update` notifications for a conflicting
`models.currentModelId` or model option's `currentValue`. Skott supplies this
expectation for shared profiles with an explicit non-`auto` model. A scripted
test covers both opening-response mismatch forms and asserts that no prompt is
sent. A mismatch reported during a turn can only stop work from that point.
Model reporting remains optional; a matching report is a peer assertion, not
live account or inference evidence.

### Source-only observation: local control endpoint

`observation::ControlServer` binds under a fresh private directory in
`/tmp` without using the caller's `TMPDIR`. It protects the socket and holds
the directory until shutdown; its drop path stops and joins the listener
before directory cleanup. The external contract case checks privacy, a
control exchange, and normal shutdown cleanup with a checkout-local
`TMPDIR`. It does not assert cleanup after abrupt process termination or
prove that an acknowledged request arrived at a model.
