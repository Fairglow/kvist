<!-- kvist-implementation-record-version: 1 -->
# Component Implementation Record

## Observed public contract

# Source-only observation

## Scope
Evidence supplied: one named contract verification and three excerpts from src/display.rs. The snapshot lists 66 source files but only a prioritized path map, so full source behavior is not visible.

## Verified test behavior
The supplied evidence reports that tests/blad/contract.rs test_tool_call_inspection_and_cli_mapping passed under cargo test --offline --locked --test kvist-contract.

The test:
- builds a kvist.task_list ToolCallRecord with JSON arguments, a unified diff patch, and non-empty stdout and stderr values that lack trailing newlines.
- renders into bytes through blad display render_tool_record with default RenderOptions.
- parses the styled output and checks ordering: Tool Call heading, Equivalent CLI header, Parameters, Patch, stdout, stderr.
- checks the parameters section contains the status, open, and 10 values, and that status and limit are not on the same line.
- checks the patch section contains the diff file headers, hunk header, and the changed-line markers.
- checks the stdout section contains its marker but not the stderr marker, while the stderr marker appears later in the full text.
- checks the styled output has a foreground style for a JSON value and different styles for the added and deleted patch lines.
- builds a non-Kvist sibling.search record and checks it has a Tool Call heading but no Equivalent CLI text.

## Verified source excerpts
src/display.rs:
- ToolCallRecord has fields name, arguments, patch, and at least one standard-output field; the excerpt truncates before a stderr field.
- render_tool_record writes a Tool Call heading using record.name.
- It writes an Equivalent CLI line only when canonical_cli(record.name) yields Some.
- It writes Parameters, calls pretty_json on record.arguments, and starts MarkdownRenderer::with_options with a clone of options to render the document.

## Not established from evidence
- canonical_cli mapping: not shown; cannot verify why kvist.task_list maps or how unrelated names are excluded beyond the passed test assertion.
- pretty_json implementation: not shown; cannot verify JSON parsing behavior, whitespace behavior, or syntax routing.
- Patch rendering and added/deleted styling: not shown in source excerpts; only observed through the passed test.
- stdout/stderr section boundaries and stream separation implementation: not shown; only observed through the passed test.
- standalone CLI behavior: not observed; the test exercises the library interface only.
- tests/blad/public-inputs.md contract text: not provided.

## Discrepancies
No direct discrepancy was observed between the three source excerpts and the passed test. Remaining source lines are missing, so full implementation compliance is not established.

## Missing evidence for stronger conclusion
- src/display.rs lines implementing canonical_cli, pretty_json, the Patch section, stdout/stderr sections, and style handling.
- tests/blad/public-inputs.md if exact contract wording is needed.

## Observed requirements and constraints

Only source/test evidence was supplied. This is observation, not acceptance.

## Observed internal design and failure paths

Source evidence digest: sha256:59693603f6996846c3a32ad28a3c2e4cc50d6a80c781eb114103722344b0285d

See the independent report for observations and evidence limitations.

### Host-owned document sources (scoped source-only observation)

`src/viewer.rs` accepts already-read text, a source name, an optional
explicit format, and resolved rendering options. The source name detects
syntax without opening the path. `src/viewport.rs` draws inside the
supplied viewport. The viewer ignores function keys assigned by a host.
The public contract fixture in `../tests/blad/contract.rs` checks
syntax detection with a nonexistent path and explicit-format precedence
with a supplied heading palette. It does not establish the parent
workspace's source scope, activity delivery, or component acceptance.
