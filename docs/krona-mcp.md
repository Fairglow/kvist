# Krona private MCP interface

Kvist uses MCP `2025-11-25` over a private stdio subprocess. Initialize,
send `notifications/initialized`, then use `tools/list`, `tools/call` or
`ping`. Each line is one UTF-8 JSON-RPC message; stdout is protocol only.
Requests are limited to 4 KiB and responses to 256 KiB. The host bounds
waiting and cancels/reaps its child on disconnect. The root is explicit
and fixed for the connection. This is not an authorization credential or
a supported third-party integration.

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
`Ctrl+B` opens the normal foreground shell from Krona and is not an MCP
operation. Bark commands and output are not fed back into the navigator.

The conversation's `kvist_command` tool is host-local, not part of MCP.
It accepts `{"arguments": ["component", "accept", "src/example"]}` (no
executable prefix or shell syntax). A current explicit request is authority
to invoke the Kvist commands needed for that request. The host runs only
public Kvist commands in the pinned scope, never a shell or direct edit.
Captured commands get closed stdin and use the CLI's JSON response path.
Native interactive commands hand the terminal to the operator. For an
explicitly requested effect, the navigator can resolve exact plan
references from returned Kvist data and pass them without user re-entry.
A reference is not authority: the current user request supplies consent
and the command validates the reference. The host reports observed exit and
dispatch outcomes; `Ctrl+V` adds invocation arguments and YAML results.
