<!-- kvist-implementation-record-version: 1 -->
# Component Implementation Record

## Observed public contract

Aggregate of 2 evidence fragments; not acceptance.

Source-only synthesis of the two supplied fragments. These are observations derived in this phase, not prior reviews or acceptance.

## Verified source observations

Fragment 1 (cache/enforcement):
- `cache.rs` exposes `promote` and `inspect_source`.
- Cache tests assert immutable publication, reuse/collision behavior, checksum/bounds checks, and `Synced` durability.
- `enforcement.rs::inspect_and_promote_cache` returns `Err` whenever `cache.promotion.enabled` is set. It locates only a source grant; it does not construct `TrustedGenerationParent` or call `cache::promote`.
- `finish` converts that post-success error to exit 3.
- Enforcement tests assert error text contains “immutable cache-generation API” and “provider-owned generation-parent capability.” One test named or commented as verifying the primitive only asserts that error text, not an enforcement call into `cache::promote`.
- Separate tests call `cache::promote` directly.
- `protocol.rs::CachePromotion` contains only `enabled` and `source`; no generation-parent capability is represented on the wire in this fragment.

Fragment 2 (recorded runs/tests evidence):
- Two recorded runs identify different package identities: `galla v0.3.0` in `/workspace/component` and `kvist-galla v0.3.2` in `/rust/project/galla`.
- Both runs flag `matches_current_source_scopes: false`, meaning they are not current-source under the supplied evidence.
- `support::test_revision()` reads `CARGO_BIN_EXE_galla`, the same file as `runner_digest()`, despite documentation describing it as a test binary. In this fragment it equals `runner_digest` by construction.
- First run lists `system_toolchains_...` and `rustup_reports_...` as ok; current source marks both `#[ignore]`.
- First run executed 4 integration binaries; second executed 13, adding `schema_and_identity`, `security_audit_session_mode`, `session_mode`, and `test_lanes`.
- Fragment 2 begins truncated, and the second-run stdout is truncated.

## Combined underlying issue

The same gap recurs across both fragments: the supplied source and recorded evidence do not establish an end-to-end capability path. Fragment 1 shows the cache primitive exists and is tested directly, but enforcement does not wire a generation-parent capability into `cache::promote`; it only errors with capability-related text when promotion is enabled. Fragment 2 shows recorded runs that are not current-source and whose package identities differ from one another. Together, the evidence indicates that promotion and current-source behavior are not fully connected or established in the supplied materials.

## Reassessment of suggested characterization

The fragment description of enforcement promotion as “fail-closed/deferred” is supported by the observed `Err` behavior, but it is an inferred characterization, not verified intent. The source shows an error path and missing wire fields; it does not establish that deferral or fail-closed behavior is the intended design. This should not be promoted into a pause, acceptance, or design endorsement.

## Differing facts preserved

- Fragment 1 focuses on source-level cache/enforcement/protocol fields.
- Fragment 2 focuses on recorded run metadata, package names/paths/versions, source-scope flags, a revision helper, integration binary counts, and truncated outputs.
- The two recorded runs name different packages and versions; the fragments do not explain whether these represent the same artifact, different build contexts, or stale evidence.

## Not established

- Whether fail-closed or deferred cache promotion is intended design.
- Whether a generation-parent capability exists elsewhere, for example in missing `src/*`, schema, integration sources, or another fragment.
- Behavior of `galla::session` and `galla::protocol::{command,mount_plan}_identity`; only assertions are supplied, not implementation behavior.
- Schema JSON content and D-1/D-2 intent claims.
- Full session integration results and complete second-run stdout.

## Missing evidence

Missing `src/*` for session and protocol identity, missing schema, missing full second stdout, missing cross-fragment artifact metadata, and missing fragment 2/2 if it contains capability or integration details. Because of these limits, conclusions about intended enforcement wiring, current-source validity, package identity, and schema claims remain source-only observations, not verified design decisions.

## Observed requirements and constraints

Only source/test evidence was supplied. This is observation, not acceptance.

## Observed internal design and failure paths

Source evidence digest: sha256:132aacfbf4135b9d2a73c0b17252543db8616b30088aeffa9116e498bf60f91e

See the independent report for observations and evidence limitations.
