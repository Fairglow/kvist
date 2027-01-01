# Blad: remaining Mermaid families for text mode

**Status:** Proposed. This document neither accepts a specific change nor
describes shipped behavior. It records evidence gathered during the Merman 0.12
upgrade (2026-12-10) and the work needed to admit the Mermaid families that
still do not render in Blad's default text view.

This is a historical Merman 0.12 inventory. The
[0.14 upgrade](merman-0.14-reedline-0.54-upgrade.md) changed the upstream
rendering behavior and admitted `pie`. Use Blad's current admission list,
not this inventory, when determining what Krona and standalone Blad support.

## Background

The 0.4.0 Merman 0.12 upgrade admitted four new families — `block`,
`agentflow`, `usecase` and `swimlane` — because Merman 0.12's ASCII backend
projects them to **clean spatial text with no backend evidence records**,
which is exactly the contract Blad's default view requires (see
`blad/CONTRACT.md`, the "no vertical scrollbar / clean copy-paste" and
diagram-rendering sections, and the module header of `blad/src/mermaid.rs`).

Merman 0.12 covers 34 Mermaid families. Probing the 0.12.3 ASCII backend with
Blad's exact options (`AsciiColorMode::Plain`,
`AsciiGraphPresentation::Strict`) shows the remaining 20 unadmitted families
fall into three groups. The groups determine the cost of admitting each
family, because Blad's contract is that **the default view never shows backend
evidence records**, while `--mermaid-tree merman` (debug) may.

## Group A — spatial projection, but appends an evidence-record dump

These render a real spatial diagram, **then append a large "… records" /
"… data" trailer** (Merman's `retained reading records` path). Admitting them
as-is would violate the no-evidence contract in the default view, so each
needs one of:

- a **dedicated Blad projector** from the typed model (the same approach Blad
  already uses for `treeView`, `mindmap`, `gitGraph`, `gantt`, `timeline`,
  `journey`, `kanban`, `packet` and `xychart`), or
- an upstream Merman option to suppress the records trailer for spatial
  families (none exists in 0.12.3).

| Family | Header(s) | Merman 0.12.3 ASCII behavior | Effort to admit cleanly |
|--------|-----------|------------------------------|-------------------------|
| C4 | `C4Context`, `C4Container`, `C4Component`, `C4Dynamic`, `C4Deployment` | Spatial boxes + arrows, then `C4 records` dump | Medium: typed `C4DiagramModel`; projector or upstream option |
| Pie | `pie` | Proportion bars + legend, then `Pie data` dump | Low: `PieDiagramModel` is small (slices); projector is cheap |
| Architecture | `architecture-beta` | Grouped nodes/edges, then `Architecture records` dump | Medium: `ArchitectureDiagramModel` (nodes, groups, edges, alignment hints) |
| Requirement | `requirementDiagram` | Requirement/element boxes + relations, then `Requirement records` dump | Medium: `RequirementDiagramModel` |
| ZenUML | `zenuml` | Participant boxes + async/return messages, then `ZenUML records` dump | Medium: `ZenumlDiagramModel` (participants, groups, statements) |

**Recommendation:** `pie` is the clear first candidate — smallest typed model,
a genuinely useful terminal projection (proportion bars), and the projector is
low effort. The others follow the same pattern; prioritize by how often each
appears in the documents Blad actually renders (agent/DevOps docs favor C4 and
architecture; specs favor requirement; design notes favor ZenUML).

Note the debug escape hatch already works: `--mermaid-tree merman` shows these
families' native output **with** their records today, so nothing is lost — only
the clean default-view projection is missing.

## Group B — no ASCII/text support at all in Merman 0.12

These return `ASCII rendering does not support diagram type …`. They are
possible to admit only by writing a **Blad-owned projector from the typed
model** (no Merman text projection exists to reuse). This is the same class of
work as Blad's existing `xychart`/`packet` projectors, but with no upstream
spatial text to fall back on.

| Family | Header(s) | Notes |
|--------|-----------|-------|
| Sankey | `sankey`, `sankey-beta` | Flow magnitudes; a terminal rendering would be bar/ratio rows, not a true Sankey |
| Radar | `radar-beta` | Axes + curves; a table of axis values per curve is the honest text form |
| Quadrant chart | `quadrantChart` | 2-D positions; a 4-quadrant grid with plotted labels |
| Treemap | `treemap-beta` | Nested weighted rectangles; a nested indented list with sizes |
| Venn | `venn-beta` | Set overlaps; an intersection table |
| Cynefin | `cynefin-beta` | Practice categorization across domains; a domain→items table |
| Event modeling | `eventmodeling` | Timeline of typed events; a chronological event table |
| Ishikawa | `ishikawa-beta` | Cause taxonomy; a nested cause tree (closest to mindmap) |
| Railroad | `railroad-beta` | Grammar diagrams; a BNF-style listing is likely more useful than a drawing |
| Wardley | `wardley-beta` | Value-map positions; a coordinate table |
| Info | `info` | Static informational content, not a diagram — likely best left unsupported |

**Recommendation:** treat this group as individually scoped, small proposals
(one family each), only for families that demonstrably appear in real documents
users pipe through Blad. `ishikawa` (cause trees) and `eventmodeling`/`sankey`
(chronology/flow tables) are the most defensible in a text viewer; `info`
should probably be rejected deliberately.

## Out of scope / not recommended

- **SVG/native export** features new in Merman 0.12 (DrawList v1, NativeCompact,
  Auto mode, DirectPaint, outlined SVG) are irrelevant to a terminal text
  viewer and should not be wired in.
- **Shoal / Grid / Layered layout backends** are opt-in SVG layout engines; the
  ASCII backend already uses its own layout. No action needed.
- **Theme v2** (`extends`-based composable themes with contrast checks) is an
  opportunity to align Blad's `--theme`/`--theme-file` with Merman's Theme v2
  presets for colored diagrams, but it is a separate feature from family
  admission and is not part of this proposal.

## Acceptance criteria (per family, when one is scheduled)

1. The family renders in the default text view with **no backend evidence
   records** and no escape sequences (matches the existing
   `block_agentflow_usecase_and_swimlane_render_clean_spatial_text` contract in
   `blad/tests/mermaid_backend.rs`).
2. The family is admitted in `preflight` (header allowlist) and `admit_model`
   with bounded node/edge ceilings consistent with the existing spatial
   families (`MAX_NODES`/`MAX_EDGES`).
3. `--mermaid-tree merman` continues to expose Merman's native output.
4. `docs/USAGE.md` family table, `blad/CHANGELOG.md`, and this document are
   updated; a regression test pins the clean-rendering contract.
5. Krona and standalone Blad share the same family admission and resource
   bounds. Unsupported diagrams keep an understandable source/text fallback;
   narrower embedded views do not enable an alternate renderer.

## References

- `blad/src/mermaid.rs` — admission (`preflight`, `admit_model`) and rendering
- `blad/tests/mermaid_backend.rs` — clean-rendering contract tests
- `blad/CONTRACT.md` — diagram-rendering and clean-copy-paste contracts
- `blad/docs/USAGE.md` — the Mermaid family table
- Merman 0.12 changelog — `retained reading records` (evidence dumps),
  20-family DrawList/DirectPaint, Theme v2
