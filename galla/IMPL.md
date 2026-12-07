<!-- kvist-implementation-record-version: 1 -->
# Component Implementation Record

## Observed public contract

# Source-only observation

## Verified observations
- The supplied named verification for `contract_deny_egress` in `tests/galla/contract.rs` is recorded as `passed` for the command `cargo test --offline --locked --test kvist-contract`.
- The supplied test excerpt describes a baseline request expected to be admitted when the network mode is deny and `allowed_sources` is empty. It then varies only the network block to use mode allow and expects rejection. It also varies only the network block to keep deny mode but populate `allowed_sources` with one well-formed `cargo-registry` entry and expects rejection.
- The test excerpt references `baseline_request()`, `admit()`, and `assert_only_network_varied()`. The supplied excerpt shows assertions, not the full implementations of those helpers.
- In `src/protocol.rs` lines 180-215, `Network` is a serde deserializable struct with `deny_unknown_fields`, containing `mode: NetworkMode` and `allowed_sources: Vec<AllowedSource>`. Nearby `AllowedSource` includes a `CargoGit` variant with `repository`, `revision`, and `identity`. `Resources` also has `deny_unknown_fields` and several numeric limit fields.
- In `src/validation.rs` lines 184-192, a validation function returns an error when `request.network.mode` is not `NetworkMode::Deny`; the error text forbids cross-boundary networking and refers to deny with no allowed sources. The visible excerpt then closes that function and begins `validate_argv`.

## Suspected but not verified
- The visible `src/validation.rs` excerpt enforces that the mode is deny, but it does not show code rejecting a populated `allowed_sources` list. Because the supplied test expects populated deny to fail and is marked passed, an additional check may exist outside the shown lines, but that is not verified by the supplied evidence.
- The supplied test comments cite `CONTRACT.md` and `REQUIREMENTS.md` line ranges, but those documents were not supplied, so the quoted contract text and requirement numbering cannot be verified.
- The `src/protocol.rs` comment for `allowed_sources` says the transport may contact sources in package-source mode. That wording does not, by itself, establish whether deny-only requests must have an empty source list; no intent is inferred from it.

## Missing evidence
- Exact lines in `src/validation.rs` that check whether `allowed_sources` is empty, if such a check exists, and the full function containing lines 184-192.
- Full `tests/galla/contract.rs` around line 140, including `baseline_request()`, `admit()`, and `assert_only_network_varied()`.
- Content of `src/private_network.rs`; the requested excerpt returned `literal not found in this path`, although the path map lists it with 113 lines.
- The cited `CONTRACT.md` and `REQUIREMENTS.md` passages.
- Raw test stdout/stderr beyond the supplied `passed` result.

## Discrepancies and limitations
- The test result and source path list are supplied as evidence, but the source snapshot is described as a prioritized path map only; broad source conclusions should not be drawn without exact lines.
- The visible protocol and validation excerpts are consistent with a deny-only network mode requirement, but they do not establish full validation of `allowed_sources` contents or emptiness.
- Source-only evidence cannot establish the intended design beyond the observed symbols, excerpts, and test result.

## Observed requirements and constraints

Only source/test evidence was supplied. This is observation, not acceptance.

## Observed internal design and failure paths

Source evidence digest: sha256:007ac4163762f2ec1dee5ae5d1e8fa60709cb8ad749339b3be22f8b8ee71f1d2

See the independent report for observations and evidence limitations.
