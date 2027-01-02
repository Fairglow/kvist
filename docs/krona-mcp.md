# Krona private MCP interface

Kvist uses MCP `2025-11-25` over a private stdio subprocess. Initialize,
send `notifications/initialized`, then use `tools/list`, `tools/call` or
`ping`. Each line is one UTF-8 JSON-RPC message; stdout is protocol only.
Requests are limited to 4 KiB and responses to 256 KiB. The host bounds
waiting and cancels/reaps its child on disconnect. The root is explicit
and fixed for the connection. This is not an authorization credential or
a supported third-party integration.

The local client allows 8 seconds for protocol control replies and 75
seconds for evidence reads. These are client deadlines, not tool latency
guarantees or Bark command deadlines. A single file page is usually small;
checkout inspection depends on repository and retained evidence size.
In particular, `kvist.status` can take about a minute on a large or busy
checkout. A smaller page bounds the response, not the inspection work.

Tool success is structured content with `schema_version: 1`, `data`, and
an optional `next_cursor`. A list's cursor identifies the projection and
offset; a changed projection requires restarting the list. Tools reject
unknown fields, invalid selectors and stale cursors. JSON-RPC errors
describe protocol faults; tool errors return `isError` with a stable code.
The codes are `InvalidArguments`, `NotFound`, `EvidenceUnavailable`,
`InvalidRevision` (checkout replaced), and `StaleCursor`. `tools/list`
publishes each closed input schema and the version-one output envelope
schema. Sav receives the same allowlisted names with dots replaced by
underscores (for example, `kvist_document_resolve`). The host fixes that
mapping; a model cannot request arbitrary RPC methods.

| Tool | Inputs | `data` |
| --- | --- | --- |
| `kvist.status` | optional `component`, `limit`, `cursor` | project state and component summary page |
| `kvist.task_get` | `component`, `task_id` | current task phase, state, requirements and dependencies |
| `kvist.run_get` | `component` | retained component checkpoint and in-progress task count; does not assert a live worker |
| `kvist.document_resolve` | `locator` | local document path and content digest; not the body |
| `kvist.file_read` | project-relative `path`, optional byte `offset` | up to 1024 bytes from a regular file, with `encoding` (`utf-8` or `hex`), `content` and `next_offset` (`null` at EOF) |
| `sovra.list` | optional `component`, `limit`, `cursor` | paused task summaries, with incomplete queues reported explicitly |
| `sovra.get` | `component`, `task_id` | current paused task, without preparing a response |
| `forma.list` | optional `component`, `limit`, `cursor` | open proposal summaries |
| `forma.get` | `id` | proposal status, revision, digest and drift, without the body |

Pages default to 12 rows and can contain at most 24. Use the exact
component path shown by status, or `.` for the root component. Document
locators include canonical root and component workflow Markdown, numeric ADR
IDs (`docs/decisions/0016`), and Forma RFC IDs (`RFC-0001`), optionally with
a unique Markdown heading anchor. Opening a document uses a local view;
explicit file reads are separate and disclose the returned page to the
configured navigator. File reads reject absolute paths, parent traversal,
symlinks and non-regular files. No MCP tool stages, applies, launches, or
confirms an operation. The terminal can preview a frozen Sovra plan through
a distinct in-process Maerg interface; that interface and its exact apply
capability are not MCP methods or model tools. Krona does not adopt pending
decision transactions. Recovery and preparation remain operator paths.
`Ctrl+B` focuses Bark in the shared workspace and is not an MCP operation.
Manual Bark commands and output are not fed back into the navigator.

The conversation's `kvist_command` tool is host-local, not part of MCP.
Use it first for requested Kvist operations, including `status`; MCP is
for supplementary reads and background workspace inspection. The navigator
does not open an MCP connection until it needs a read. A failed MCP lookup
is not a failed Bark command.
Agent-backed commands such as `task run` have no predictable elapsed time
and are not subject to the navigator's MCP deadline.
For example it accepts
`{"steps":[{"arguments":["component","accept","src/example"]}],"boundary":"batch"}`.
Arguments have no executable prefix or shell syntax. The proposal ends
the navigator invocation, and Maerg validates and records it before Bark
runs it with native dispatch. A later step may consume an approved typed
binding, such as `recovery_approval` from an earlier project recovery preview.
A reference is not authority: the current operator request supplies consent,
and native policy validates the materialized command. For explicit dismissal,
use a batch containing `["decision","COMPONENT","dismiss","TASK"]` followed by
`["decision","COMPONENT","dismiss","TASK","--approve","{approval}"]` with
`{"kind":"decision_dismissal_approval","step":0}` on the apply step. For a
preview, use only the first step. No reason is required.
Bark owns prompts. Delegated responses ignore interactive format settings:
Bark presents JSON by default or explicit `--format yaml` and never Markdown.
At a command or batch boundary, a fresh navigator gets correlated JSON, not
the command transcript, operator answers, or live tool feed. Results that
fit the navigator's context are forwarded intact after redaction and command
projection. If the request will not fit, Krona reduces optional context and
marks excerpts or omissions without hiding whether a command ran or how it
ended. A large result does not stop a Bark step or change its disposition. For
`decision COMPONENT options --task TASK`, use `result.details.alternatives`
inside the command response for advisory choices; `truncated: true` on the
alternatives object means their text is excerpted. The complete response
remains in Bark.
If a command accepted native input, its result body stays in Bark; the
navigator gets the disposition and an explicit omission.
