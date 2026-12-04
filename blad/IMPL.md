<!-- kvist-implementation-record-version: 1 -->
# Component Implementation Record

## Observed public contract

## Source-only observation

I only have 62 path entries, two prerequisite records, and partial excerpts. I did not execute the tests or inspect the full source.

### Recorded verification
- The record for blad-polyglot-source-contract-tests, attempt-0014, states success for cargo test --offline --locked --test kvist-contract, expected green, with regression test test_polyglot_source_detection_and_highlighting. Its source scopes are marked as matching the current snapshot.
- The record for blad-polyglot-source-render-documents, attempt-0013, states success for cargo test --offline --locked, expected green, with regression display::tests::source_document_rendering_preserves_wrap_and_line_numbers. Its source scopes are marked as not matching the current snapshot; specifically, the contract_tests hash differs from the matching record, so this broad green result should not be treated as current full-suite evidence.

### Observed excerpts
- tests/blad/contract.rs, around lines 175-223, contains test_polyglot_source_detection_and_highlighting. It renders the same source content through Fixtures::new('polyglot') as a Rust path, an extensionless script, and a Rust path with explicit Python syntax. It compares role/style helpers: ordinary_name is checked separately from fn in the Rust rendering and from def in the Python rendering. For fn and def, it expects the Rust rendering styles to differ from the Python rendering styles, and the explicit Python rendering styles to equal the Python rendering styles. It then renders a literal line under an unknown extension and under a Rust extension with an unsupported syntax, and expects exactly one style for that literal. That is consistent with a plain/no-emphasis expectation, but the excerpt does not show the style value or fallback source.
- The same file begins test_diff_and_log_highlighting near line 220 using a diff fixture. The supplied excerpt stops before the test assertions, so no diff or log behavior can be observed.
- src/display.rs, around lines 1053-1101, contains source_document_rendering_preserves_wrap_and_line_numbers. It calls Document::render_typed with width 17, a line-number flag, default render options, and document_syntax(None, Some(path), source). For a Rust source string it asserts multiple wrapped lines, gutter 2 when numbers are on, width limit 14, a 38; ANSI sequence in the first clipped line, and that the concatenated plain line text equals the original source. With numbers off it asserts gutter 0, content width 16, width limit 16, a 38; sequence, and the same plain-text fidelity. It starts a notes.unknown literal case, but the excerpt ends before the assertion completes.
- src/display.rs, around lines 384-392, shows production-looking code where current_source computes source from content, stream, and stdin_tab, then a render closure calls Document::render_typed with cols, line_numbers, width_limit, options, and document_syntax(syntax, path, source). This only shows that syntax is passed into typed rendering; it does not show how syntax is selected, whether shebangs are considered, or how unsupported syntax is handled.
- src/markdown.rs: the requested literal was not found, so no Markdown-specific source behavior can be observed from the supplied material.

### Suspected but not source-verified
- The contract test seems intended to pin polyglot syntax precedence: explicit syntax overrides extension, and extension overrides a foreign shebang. This is inferred only from test assertions, not from the implementation.
- The display test seems intended to verify that source documents preserve wrapping, line numbers, syntect-style ANSI styling, and plain-text content. This is inferred from assertions, not from complete rendering source.
- The unknown or unsupported syntax case seems intended to prevent syntax emphasis for ordinary text, but the fallback implementation and exact style meaning are not shown.

### Missing checks and discrepancies
- No full source is available for document_syntax, current_source, Fixtures::render, styles_for, assert_distinct_roles, shebang detection, the syntax registry, unsupported-syntax fallback, or Markdown handling. The coverage note says only a prioritized path map is shown, so exact-line source conclusions are unavailable.
- No full test bodies or per-test logs are available. The prerequisite records summarize green outcomes and list regression tests, but they do not prove that --test kvist-contract executed the named test against the current contract_tests content.
- The broad cargo test record is not aligned with the current source scopes because its contract_tests hash differs from the record marked current. A current full-suite green result is missing.
- src/markdown.rs content for the requested literal is missing, so Markdown or plain-text behavior in that path cannot be confirmed.
- No evidence verifies that a style count of one means plain rather than a single non-syntax highlight; the assertion alone is insufficient.

Without those checks, the supplied material supports only the recorded outcomes and the limited observed test/source excerpts above.

## Observed requirements and constraints

Only source/test evidence was supplied. This is observation, not acceptance.

## Observed internal design and failure paths

Source evidence digest: sha256:31a88b8e8bb9ffc77e89526dd1bf5186129cc8b0ba12bfce99a9508e045608e1

See the independent report for observations and evidence limitations.
