<!-- kvist-implementation-record-version: 1 -->
# Component Implementation Record

## Observed public contract

# Source-only observation

## Evidence status
- Snapshot says 36 source files, but only a path map and three supplied excerpts are usable for source conclusions.
- Four prerequisite checks report `cargo test --offline --locked` with result success. All have `expected_test_result` null and empty regression tests, so specific test names, assertions, and pass/fail details are not verified.
- Source scope hashes show only `session-lane-current-evidence-implement-code` matches current source scopes. The other three entries do not match; this is metadata, not an explanation of content differences.
- `budget_omissions` is false, so the supplied evidence should be treated as complete for this phase, but its source detail is limited to the supplied excerpts.

## Observed source
### src/session.rs 1-33
- The module documentation describes a versioned session mode beside one-shot v1.
- It states launch metadata is read on a dedicated descriptor rather than argv, payload stdio is reserved for ACP, an optional IPC capability may be granted for an inference relay, and the process group is owned and reaped on every outcome.
- It says the embedding host, Skott, holds session and cancellation capability, and that relay access is run-private sandbox loopback without host loopback sharing, general HTTP proxy, host socket directory, or host filesystem grant.
- The documentation also references a compliance review and claims 28 scoped audit tests in `tests/security_audit_session_mode.rs` and 25 tests in `tests/session_mode.rs`. Those counts and scopes are not independently verified here.
- No implementation code is visible in the excerpt, so actual metadata bounds, stdio reservation, IPC granting, process-group handling, or legacy rejection are not verified.

### src/enforcement.rs 1-40
- The module has `#![forbid(unsafe_code)]` and identifies Bubblewrap enforcement.
- It declares or uses submodules for host code, native cache, source, system layout, terminal, and transport; transport start is aliased to `start_network_guard_proxy`.
- `add_workspace_vendor_mask` is visible. In the shown fragment, it returns `Ok(None)` when phase is not Authoring. For Authoring, it searches grants for `/workspace`, `ReadWrite`, and `Authoring`; the remainder is not shown.
- No evidence is visible for network isolation, filesystem layout, seccomp, proxy enforcement, or process cleanup beyond module names.

### tests/session_mode.rs 1-40
- The test module documentation says the file contains focused failing regressions for `--kvist-sandbox-session-v1`, exercising `galla::session` and the executable boundary.
- It lists intended coverage for metadata bounds, reserved stdio, IPC grant and denial, process-group reap, cancellation, absence of host loopback or general egress, malformed or oversized metadata, and legacy rejection.
- It imports `galla::session::{self, SessionError}` and defines a digest helper.
- The documentation says the regressions fail closed because the session module and mode do not yet exist. This conflicts with the presence of a documented `src/session.rs` module in the supplied excerpt. Without test bodies or test output details, the current compile or runtime status is not verified.

## Verified versus suspected
- Verified: file paths, line ranges, documentation text, module attributes in the excerpts, and prerequisite metadata.
- Suspected or unverified: actual session-mode behavior, security properties, enforcement correctness, test outcomes, audit correspondence, and one-shot v1 compatibility.

## Missing evidence and discrepancies
- Test bodies and test names in `tests/session_mode.rs` and `tests/security_audit_session_mode.rs`.
- Current test output details, such as passed, failed, skipped, or ignored counts.
- `src/session.rs` implementation beyond the documentation, especially metadata validation, stdio reservation, IPC capability, cancellation, and process-group reap.
- `src/enforcement.rs` beyond line 40, including bwrap argument construction, network guard behavior, and host loopback isolation.
- Executable argument parsing for `--kvist-sandbox-session-v1` and legacy one-shot metadata rejection.
- A current test run with explicit expected results, because success alone does not identify which tests were present or what they asserted.
- Explanation of scope-hash mismatches for the enforcement lanes and session write-tests lane.

## Observed requirements and constraints

Only source/test evidence was supplied. This is observation, not acceptance.

## Observed internal design and failure paths

Source evidence digest: sha256:3cb289dba0afad8c6c06c7a68949024df6917b7d85ebf60f91d82a1c408739c8

See the independent report for observations and evidence limitations.
