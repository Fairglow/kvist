# First-Class Markdown Transcripts for Skott and Krona

**Status:** Proposal for human review, not an accepted architecture decision.
Aligned with [Blad: Extended Terminal Viewer](blad-extended-viewer.md),
[Consolidated Runtime State](runtime-state-and-session-consolidation.md), and
[Krona](skott-kvist-mcp.md).

**Scope:** Workspace-agent conversation display, private history, structured
session envelopes, and explicit continuation in **Skott** (`skott/`) and
**Krona**; never Kvist intent, human approval, or canonical verification
evidence.

Krona's shipped transcript is in memory; the bookmark saves a view locator,
not conversation state. A returning `:bark` handoff retains the visible
Krona transcript but does not import Bark's command history, terminal
answers, diagnostics, or approvals. Persisting or continuing conversations
is a separate proposed capability for both Krona and standalone Skott.

---

## 1. Recommendation

Use **CommonMark Markdown for message bodies, a small versioned YAML manifest
for trusted session structure, and Blad (`blad.library/v1`) as the shared
semantic renderer for live and historical transcripts**. Do not persist raw
terminal ANSI escape sequences, and never reconstruct trusted speaker roles from
agent-authored headings, quotes, or fences.

- **Reuse Blad—do not build a second viewer:** Earlier sketches proposed a
  standalone `transcript_view` child crate. Under Kvist's current architecture
  (`RFC-0004` and [Blad: Extended Terminal Viewer](blad-extended-viewer.md)),
  **Blad (`kvist-blad`)** already owns CommonMark/GFM parsing, `syntect` syntax
  highlighting, Mermaid text diagrams, theme selection, and copy-paste-clean
  rendering with **no right-edge vertical scrollbar** (position is shown in the
  bottom status line). Skott should layer *session identity, logical focus,
  fold state, streaming reconciliation, and safe continuation* on top of
  `blad.library/v1`.
- **Store transcripts under Kvist's consolidated scope-aware paths:** Per
  [Consolidated Runtime State](runtime-state-and-session-consolidation.md),
  managed project transcripts live in `<project>/.kvist/transcripts/`
  (gitignored) and standalone transcripts live in
  `$XDG_DATA_HOME/kvist/transcripts/`.
- **Deliver in stages:** structured storage & atomic commit ordering; unified
  Blad rendering with source-derived re-theming; selectable folds and
  long-history indexing; then explicit conversation continuation.

---

## 2. Why Markdown Bodies Need a Typed Session Envelope

Markdown is the right message-body format: editor-readable, portable, and
palette-independent. However, plain Markdown alone is **not** a trusted session
envelope: an assistant can emit `## User`, `---`, a `thinking` fence, or a
blockquote as ordinary answer text. Those tokens cannot establish speaker
identity, distinguish a final answer from an intermediate tool turn, or bind a
tool result to its call.

| Option | Pros | Cons | Recommendation |
| :--- | :--- | :--- | :--- |
| One unconstrained `.md` file | Best standalone viewer support | Ambiguous speaker boundaries; poor crash recovery and indexing | **Export only**, never executable session state |
| YAML manifest + `.md` bodies | Explicit trusted roles, original Markdown, independent parsing, lazy loading, atomic crash safety | Multiple files and strict publish ordering | **Preferred canonical conversation record** |
| JSON/NDJSON event journal | Strong appendable framing and typed hashes | Escaped multiline bodies are poor for reading | Keep for the existing operational journal, separate from human transcripts |

### Proposed storage layout

Stored inside `<project>/.kvist/transcripts/<session_id>/` (managed project) or
`$XDG_DATA_HOME/kvist/transcripts/<session_id>/` (standalone):

```text
session-2026-12-20T16-00-00Z-example/
  session.yaml        # Host-owned typed session envelope
  messages/
    000001.md         # Raw UTF-8 Markdown body (no ANSI escapes)
    000002.md
  attachments/
    000003.txt        # Literal tool outputs or binary summaries
```

```yaml
schema_version: 1
kind: skott-conversation
session_id: session-2026-12-20T16-00-00Z-example
canonical_evidence: false
status: completed
markdown_profile: commonmark-gfm-subset-v1
parent_session: null
entries:
  - id: message-000001
    sequence: 1
    prompt: 1
    kind: user
    media_type: text/markdown
    path: messages/000001.md
    sha256: "sha256:..."
    bytes: 31
    complete: true
    truncated: false
  - id: message-000002
    sequence: 2
    prompt: 1
    kind: assistant
    disposition: final
    media_type: text/markdown
    path: messages/000002.md
    sha256: "sha256:..."
    bytes: 184
    complete: true
    truncated: false
```

### Crash safety and integrity rules

- **Body-first atomic publish:** Write message bodies to private same-directory
  temp files, `sync_all()`, and publish before atomically replacing
  `session.yaml`. A crash must never make a partial assistant answer appear
  `complete: true`.
- **Safe YAML subset & no symlinks:** Reject symlinks (`O_NOFOLLOW`), enforce
  strict `deny_unknown_fields` parsing without custom tags/aliases, and bound
  message sizes explicitly. Digests detect inconsistency; they do not
  authenticate an untrusted record as canonical Kvist evidence.
- **Provider reasoning & tool outputs:** Provider-emitted reasoning gets its own
  typed entry only when actually supplied and recording is enabled. Tool results
  remain literal text or explicit binary summaries—never automatically parsed as
  Markdown—while trusted host-generated tool cards render through Blad.
- **Bounded checkpoints:** Do not rewrite `session.yaml` on every streamed
  token; persist on turn/checkpoint boundaries and mark interrupted staging
  files visibly partial.

### Human-readable Markdown export (`session.md`)

On explicit export, generate a standalone `session.md` (never a second
authority) using `## Prompt N` / `### User` / `### Assistant` headings,
`<details><summary>Provider reasoning</summary>...</details>` for optional
viewer folding, and fence lengths strictly greater than any matching run inside
literal content so agent prose can never break out of host containers. Namespace
or isolate per-message reference-link definitions and footnotes.

---

## 3. Rendering via Blad, Streaming, and Re-Theming

All live and historical transcript rendering delegates to **Blad**
(`blad.library/v1`):

- **Clean terminal ergonomics:** Omit right-edge vertical scrollbars (per
  `ROOT_CONTRACT.md` and [Blad: Extended Terminal Viewer](blad-extended-viewer.md))
  so mouse selection copies clean text; display scroll position in the bottom
  status line (`[ 45.2%] L1-35/120 SCROLL`).
- **Streaming reconciliation:** Markdown cannot always be finalized on a single
  newline (tables, setext headings, unclosed fences, late reference links).
  Coalesce token deltas on the UI cadence, render only the bounded active
  message provisionally with literal-safe fallback, and reconcile the complete
  message on turn completion.
- **Source-derived re-theming:** Raw persisted bodies contain zero ANSI escapes.
  Cache rendered output keyed by `(message_revision, width, theme, fold_state)`.
  Changing the active theme or terminal width invalidates the view cache and
  re-renders cleanly from raw Markdown source. Strip/escape untrusted terminal
  control sequences before display.

---

## 4. Logical Focus, Folding, and Long-History Scale

- **Focus separate from scroll:** Logical focus targets messages, foldable
  reasoning/tool/code regions, and links. Width and theme changes preserve both
  focus and fold expansion state.
- **History defaults:** Collapse provider reasoning and verbose tool output by
  default; show code blocks with a bounded preview and expandable remainder;
  always keep prompts, final answers, failures, and truncation warnings visible.
- **Search & copy:** Search matches inside folded regions and auto-reveals the
  containing block when navigated to. Copy and export always operate on raw
  original source text, never truncated fold placeholders.
- **Scale & benchmark targets (to verify before ship):** Lazy-load message
  bodies so listing 1,000 indexed sessions completes within 250 ms; navigate a
  100,000-line fixture within 50 ms p95 input-to-frame; stay under 128 MiB peak
  RSS on a 20 MiB fixture; never silently drop tail characters.

---

## 5. Safe Continuation: Context Import, Not Action Replay

Offer **Continue as a new session**, never *"resume execution"*:

1. Load selected `complete: true` user prompts and validated final assistant
   answers as historical conversation context under a **fresh current system
   prompt, current tool registry, and current authority**.
2. Record `parent_session` and imported message IDs as provenance while keeping
   the original session immutable.
3. Exclude provider reasoning and raw tool traffic by default; never replay tool
   effects, restore credentials, apply stale policy, or treat historical text as
   system instructions or acceptance evidence.
4. Warn explicitly if the source session had an interrupted tool dispatch with
   uncertain workspace effects, and instruct the new session to revalidate live
   files before acting.
5. Never import failed, provisional, or truncated answers as completed results.

---

## 6. Phased Delivery Plan

| Phase | Scope | Verification evidence |
| :--- | :--- | :--- |
| **1. Schema & structured store** | Define `session.yaml` + `messages/*.md` under `.kvist/transcripts/` and `$XDG_DATA_HOME/kvist/transcripts/`; body-first atomic publish and deterministic export. | Crash-order tests, symlink/size-bound rejection, delimiter/spoofing tests, lazy session listing, and no-log privacy tests. |
| **2. Unified Blad rendering** | Render both live turns and history via `blad.library/v1` with source-derived re-theming and no vertical scrollbar. | Live/history equivalence, light/dark theme switching, resize/copy cleanliness, and terminal-escape sanitization fixtures. |
| **3. Streaming, folds & scale** | Provisional active-message reconciliation, logical focus, fold previews, reveal-on-search, and lazy-indexed long history. | Chunk-boundary equivalence fixtures and 1,000-session / 100,000-line / 20 MiB benchmark gates. |
| **4. Explicit continuation** | New-session context import with explicit scope preview, confirmation, provenance, and uncertain-effect warnings. | Proof of zero tool replay, zero authority carryover, and rejection of incomplete/truncated turns. |
