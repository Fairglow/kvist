<!-- kvist-implementation-record-version: 1 -->
# Component Implementation Record

## Observed public contract

Aggregate of 2 evidence fragments; not acceptance.

## Synthesis of fresh source-only fragment observations

Scope: Two supplied fragment observations were synthesized. This is source-only observation; no execution result is accepted as a pass/fail conclusion, and no prior review or acceptance is implied.

### Verified from fragment 1
- `cache::promote` stages under a trusted parent, uses `RENAME_NOREPLACE`, re-verifies source and staging, and returns `Durability`. Tests assert reuse, collision, and modes.
- `enforcement::inspect_and_promote_cache` does not invoke `cache::promote`; when promotion is enabled it returns an error, and tests assert that wording.
- Session `owns_process_group` returns true. No spawned-payload reap test appears in this fragment.
- Proxy/network tests exercise loopback `CONNECT`, headers, and timeouts. Many native/resource executable tests are `#[ignore]` because they require an outer host.

### Verified from fragment 2
- `support/mod.rs` `test_revision` documentation says test binary, but code reads `CARGO_BIN_EXE_galla`; therefore it returns the runner digest. As a consequence, test-only stale revisions would not be detected by that value.
- `schema_and_identity.rs` has non-ignored schema tests and ignored outer-host identity tests. A comment says a policy test will fail until runtime verifies policy, but runtime source is absent, so the outcome is unknown.
- `session_mode.rs` and `security_audit_session_mode.rs` assert `galla::session` validation, stdio, IPC, cancellation, loopback/egress, and legacy rejection. Outer-host/exec tests are ignored.
- Two recorded verifications both have `matches_current_source_scopes:false`. First: success, `toolchain_e2e` 4 passed / 0 ignored, but the supplied fragment marks two native tests `#[ignore]`. Second: success, compiles session tests, shows unit `session::tests` passing, but truncates before integration results. Current-source pass is not established.

### Concrete discrepancies and limitations
- Documentation/code mismatch in `test_revision`: docs say test binary, code uses the `galla` runner executable. Source-only evidence does not establish which target was intended.
- The first verification summary says 0 ignored while the visible fragment marks two native tests ignored. This may be a scope mismatch, missing test list, or outdated result, but it cannot be reconciled from the supplied fragments.
- The policy-test comment predicts failure until runtime verifies policy, but runtime source is missing, so no conclusion can be drawn.
- The second verification is truncated before integration results; compile/unit success does not establish full current-source test passage.
- Ignored outer-host tests limit assurance for identity, execution, and native behavior. Non-ignored tests only establish source-level behavior in the supplied excerpts.

### Tradeoffs and design implications, without inferring intent
- If `test_revision` is meant to detect stale test-side code, using the runner digest may miss test-only changes. Using a test-binary digest, or tracking both runner and test digests, would broaden detection but may increase coupling, build complexity, or maintenance burden.
- `enforcement::inspect_and_promote_cache` rejecting promotion rather than invoking `cache::promote` keeps inspection non-mutating. If the intended design is for that path to promote, the missing call is a functional gap. Source-only evidence does not establish the intended enforcement behavior.
- `cache::promote` itself appears to implement staged, collision-safe promotion with durability reporting, but its integration into the observed enforcement path is absent in the supplied fragments.

### Missing evidence
- Full execution logs and complete test lists/scopes for the recorded verifications.
- Full `tests/scaffold.rs`, complete `tests/support`, Cargo manifests, schema files, and runtime policy source.
- Current-source scope mapping for the recorded verification results.
- Any spawned-payload reaping test, if expected for session process-group behavior.

### Decision status
No concrete human decision is required by the supplied source-only evidence. The discrepancies and missing evidence are follow-up clarifications, not a blocker with materially different approved paths. If the intent of `test_revision` or the enforcement promotion path is challenged in a later phase, that may become a concrete decision point.

## Observed requirements and constraints

Only source/test evidence was supplied. This is observation, not acceptance.

## Observed internal design and failure paths

Source evidence digest: sha256:132aacfbf4135b9d2a73c0b17252543db8616b30088aeffa9116e498bf60f91e

See the independent report for observations and evidence limitations.
