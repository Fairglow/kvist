# Independent review report

Task: `deny-egress-security-audit`. Attempt: `attempt-0001`. Recorded at: `2026-12-07T08:26:57Z`.
Source evidence digest: `sha256:007ac4163762f2ec1dee5ae5d1e8fa60709cb8ad749339b3be22f8b8ee71f1d2`.

This is agent-written advisory evidence, not human acceptance or verified facts. Inspect current source/evidence freshness before acting.

## Source-only observation

Not a separate observation phase for this audit.

## Comparison or audit

# Deny-egress security audit (focused)

Prioritized question: Does the admission path enforce the deny-only egress profile (`network.mode=deny` and empty `allowed_sources`)?

## Verified observations
- Named check `tests/galla/contract.rs:140` `contract_deny_egress` is reported passed by `cargo test --offline --locked --test kvist-contract`.
- The supplied assertion admits a baseline `deny`/empty `allowed_sources` request, rejects `mode='allow'`, and rejects `deny` with one populated, well-formed `cargo-registry` source. The rejection cases call `assert_only_network_varied`, whose helper body is not shown, so fixture isolation is not independently line-verified.

## Source observations
- `src/validation.rs:184-192` rejects any mode other than `NetworkMode::Deny`, then returns `Ok(())`. The visible snippet does not call `allowed_sources.is_empty()` or otherwise reject a populated source list.
- `src/protocol.rs:198-206` shows `NetworkConfig` contains `mode` and `allowed_sources`. The nearby `Resources` struct has `#[serde(deny_unknown_fields)]`, but the excerpt does not show serde attributes for `NetworkConfig` or the request root, so strict closed parsing of the network profile is not directly verified.

## Suspected, not settled
- If `src/validation.rs:184-192` is the only network validation, the no-sources rule would be unenforced. The passed contract test indicates another validation or parsing layer rejects populated sources, but the exact enforcement point is absent. This is a suspected source-coverage gap, not a verified egress allowance.
- Unknown-field strictness for `NetworkConfig` is suspected unverified, not a demonstrated bypass.

## Missing evidence / exact checks
- Exact source line rejecting non-empty `allowed_sources` under `deny` (expected in `src/validation.rs` or a called network-profile validator).
- `#[serde]` attributes for `NetworkConfig` and the version-one request root.
- Source excerpts for private namespace, confined IPC, descriptor lifetime, pathname scoping, and ACP relay capability.
- `REQUIREMENTS.md#SR-REQ-PROTOCOL-BOUNDARY` text if the requirement intent itself must be independently verified; the supplied test comments reference it but are not controlling.

## Coverage limits
- The snapshot lists 39 source files, but only the two source excerpts above and the named contract assertion were supplied. No verified conclusion can be drawn for namespace isolation, IPC confinement, descriptor lifetime, pathname scoping, or unqualified host combinations.
- `REVIEW_TASK.json` was used only to identify the task; it was not treated as requirement or result evidence.

## Decision
No in-scope unresolved choice requiring human authority is apparent from the supplied evidence. The supplied named check asserts the deny-only profile, and the partial source does not contradict the test result but does not independently show the full enforcement.

Raw machine evidence: deny-egress-security-audit.attempt-0001.json

