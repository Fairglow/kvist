# Live tool output

**Status:** Proposal. Dispatch narration is implemented; rendered
result streaming is proposed here.

Krona can show completed, bounded navigator reads on request. This is not a
protected-run event feed. For live output, consume redacted events from
the existing run owner or journal and render them locally through Blad;
do not send the event stream to the navigator or make an observer the
run owner. Until an observer is qualified, use Bark or the direct CLI.
Standalone Skott, native machine output, and opaque stderr/terminal
streams keep their existing contracts.

[Forma RFC-0006](../../.kvist/proposals/RFC-0006/proposal.md) defines the
presentation boundary: render agent tool activity only in Skott
session views, with links from Bark rather than duplicate tool lines.
Bark keeps command and task progress; Krona keeps request-level outcomes.
This split does not change native machine streams or evidence. Bounded
tool-result payloads beyond the existing native feed remain the separate
proposal below.

## Current state (implemented)

- Verification stages stream verbatim live output to stderr on a
  terminal (`LiveVerification`), collapsing into a one-line summary.
- Agent tool dispatch is narrated as regular tool output
  (`tool: <name> <redacted target>`) via `LiveRun::propose_tools`,
  using the existing redacted, bounded preview. Content is never
  echoed.

## Proposed: rendered live result content

Render tool *results* through Blad as they arrive, choosing a format
only when the payload's format is known:

| Payload | Known format | Rendering |
| --- | --- | --- |
| `read_file` page | source text | syntax-highlighted via `render_document` |
| `list_files` | listing | plain, one path per line |
| `search_files` | matches | plain with file/line markers |
| `edit_file`/`write_file` outcome | JSON envelope | `render_output` (JSON → YAML) |
| `request_dependency` outcome | JSON envelope | `render_output` |
| unknown / unstructured | none | verbatim text, never guessed |

### Why this is not trivial

- Broker execution is atomic per batch: results arrive whole, not as
  a stream. "Live" would mean *as each batch completes*, which is
  already the granularity of `tool_result` journaling. True
  mid-execution streaming would require a streaming broker protocol
  and a sandbox that emits partial results — a protocol change, not
  a presentation change.
- Content must stay redacted and bounded exactly as in the journal:
  the preview path already redacts and caps at 256 bytes per field;
  result rendering needs the same treatment plus page-budget limits
  (`read_preview`), or an overly broad search could flood the
  terminal with unredacted file bodies.
- The TUI (Skott) already consumes `tool_result` events through the
  presentation feed; CLI narration must not double-report when both
  are active. Gate on `presenting()` or on stderr being a terminal.

### Impact and considerations

- Benefit: the operator can spot an overly broad search or a wrong
  file immediately, instead of after the turn ends.
- Risk: rendering guesses (e.g. treating arbitrary text as Markdown)
  garble output — hence the known-format table above and a verbatim
  fallback. Never render what you do not recognise.
- Cost: a bounded, redacted result-preview function shared with the
  journal path, plus tests asserting redaction and the format table.
  No protocol or sandbox changes are needed for batch-granularity
  rendering.
