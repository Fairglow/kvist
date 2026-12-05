<!-- kvist-implementation-record-version: 1 -->
# Component Implementation Record

## Observed public contract

# Source-Only Observation

## Verified from supplied evidence
- The snapshot reports 65 source files, but only a prioritized path map is provided. The note explicitly says exact lines should be requested before drawing source conclusions.
- A recorded prerequisite verification for blad-viewport-location-correction-contract-tests, attempt-0002, is success. The command is cargo test --offline --locked --test kvist-contract, the expected result is green, the listed regression tests are test_embedded_location_api and test_standalone_location_footer, and the source scopes are marked as matching current scopes.
- A second recorded prerequisite verification for blad-viewport-location-correction, attempt-0001, is success, but it is marked as not matching current source scopes. The contract_tests hash in that record differs from the current contract_tests hash, so that older success cannot be treated as current-state evidence.
- The supplied test excerpt from tests/blad/contract.rs contains two setup fragments. Lines 364-372 show test_standalone_location_footer creating a temporary fixture, writing a numbered document, starting pty::Viewer with plain text, width 72, and height HEIGHT, then setting body_rows to HEIGHT minus 2 and last_progression to negative infinity. Lines 396-404 show test_embedded_location_api constructing a Viewport with top 0, left 0, width 40, and height HEIGHT, with a comment referencing the embedding API and absence of standalone chrome.
- The requested source excerpts for src/viewport.rs and src/viewer_navigation.rs are not present. Both are marked as literal not found in this path, so no relevant implementation lines were observed.

## Not verified or only suspected
- The actual standalone location footer behavior cannot be verified from the supplied evidence.
- The actual embedded API location behavior cannot be verified from the supplied evidence.
- Any correction calculation, progression monotonicity, footer height reservation, or width and height handling cannot be verified because the relevant source lines and test assertions are missing.
- The test comment suggests intended rule coverage, but without exact source lines and assertion output, intended design and compliance are not established.

## Material discrepancies and missing checks
- Exact source lines from src/viewport.rs are missing. Needed checks include the functions or constants that compute location, apply correction, reserve footer rows, and consume viewport dimensions.
- Exact source lines from src/viewer_navigation.rs are missing. Needed checks include the navigation or scroll state transitions that update location.
- The contract test excerpt stops after setup code. The remaining assertions in tests/blad/contract.rs are needed to observe expected outputs, failure conditions, and progression checks.
- Definitions or observed behavior for HEIGHT, PLAIN_TEXT, numbered_document, and pty::Viewer::start are needed to connect test setup to source behavior.
- A current detailed test transcript or cargo test output for the contract target is missing. The recorded success field is metadata, not an observed test run transcript.
- The older successful prerequisite run has a different contract_tests hash, so it should not be used to certify the current snapshot.

## Conclusion
The supplied evidence verifies only that two relevant test functions appear in the contract excerpt and that a matching-scope prerequisite record is marked green. It does not verify the actual viewport location correction behavior, because the relevant source excerpts and full test assertions are absent.

## Observed requirements and constraints

Only source/test evidence was supplied. This is observation, not acceptance.

## Observed internal design and failure paths

Source evidence digest: sha256:fe1c283a82e1f59c5896a49c276bb886c26f92c98dc0374ca8dbdaf82697ff36

See the independent report for observations and evidence limitations.
