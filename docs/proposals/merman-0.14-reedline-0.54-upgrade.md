# Merman 0.14 and reedline 0.54 upgrade: what is new, what was adopted, what is deferred

**Status:** Proposal / record. The version bumps themselves are shipped
(`merman 0.12 -> 0.14.0` in `blad`, `reedline 0.53 -> 0.54.0` in `maerg`);
this document records what the new versions change, what was adopted as
simple and easy in the same change, and what is deliberately deferred to
later work. It neither accepts a specific deferred change nor describes
unshipped behavior.

## Situation

`cargo upgrade --incompatible --dry-run` reported exactly two
incompatible upgrades, both minor-version bumps with real behavioral
changes underneath:

| Crate | Before | After | Consumer |
|-------|--------|-------|----------|
| `merman` | `0.12.4` (req `0.12`) | `0.14.0` (req `0.14`) | `blad` — Mermaid-to-text adapter in `blad/src/mermaid.rs` |
| `reedline` | `0.53.0` (req `0.53`) | `0.54.0` (req `0.54`) | `maerg` — interactive shell in `maerg/src/bark.rs` |

Both bumped cleanly at the API level: `cargo check` and the full
`kvist-maerg` test suite (1,014 tests) pass on reedline 0.54 with no
call-site changes. The merman bump needed one behavioral fix (below) and
three test expectations that pinned 0.12 output.

For Krona, diagram admission is a Blad library concern, shared with standalone
`blad`. Reedline changes remain Bark-specific; opening Bark from Krona gives
the same editor and completion behavior as standalone Bark, not a second
command grammar or a requirement to replace Krona's composer.

## What is new in merman 0.13 / 0.14

Merman 0.13 adopted Mermaid 13.0.0 input semantics and 0.14 adds the
binary `DrawListBin v1` (`MDLB`) format, font-engine and vendor-crate
upgrades, and Shoal layout polish. For Blad only the ASCII surface
matters, and three things changed there:

1. **All 35 families now project to spatial ASCII text with no trailing
   record dumps.** In 0.12, five families (C4, pie, architecture,
   requirement, ZenUML) rendered a spatial diagram *plus* a large
   "… records" evidence dump, which is why they were unadmitted. In
   0.13+ the ASCII backend emits the spatial projection alone
   (`AsciiProjection::Diagrammatic`, `AsciiOutputOutcome::Primary`).
   The `--mermaid-tree merman` debug view therefore differs from the
   default view by geometry, not by appended records.
2. **A new `CompatibilityPolicy` (`Mermaid12` / `Mermaid13`).** The
   0.13 default is `Mermaid13`, including a 5,000-edge default and —
   critically for a `Constrained` profile — a clamp that resets any host
   `maxEdges` override back to 500 (`max_edges_ceiling` in merman-core).
   Blad's adapter lifts `maxEdges` to `MAX_MODEL_ITEMS` so that its own
   `admit_model` stays the authoritative resource boundary; under the
   0.13 default that lift is silently undone and an over-limit flowchart
   fails at parse time as `Invalid` instead of `Resource`.
3. **A new `json`/`yaml` family** (one logical family, four headers:
   `json`, `json-beta`, `yaml`, `yaml-beta`) with collapsible-tree
   terminal outlines, and a `c4-beta` header.

### Adopted in this upgrade

- **Pinned `CompatibilityPolicy::Mermaid12`** in `build_renderer` — the
  upstream-documented rollback recipe for consumers that need the
  pinned Mermaid 12.4.1 parse contract. This restores the
  `Resource`-vs-`Invalid` distinction and keeps the adapter's ceilings
  authoritative. Revisit only if a Mermaid 13 syntax feature is wanted.
- **Admitted `pie`** (`diagram-pie` feature, `preflight` allowlist,
  `admit_model` ceilings: at most `MAX_NODES` slices, finite
  non-negative values with a positive total). It is the low-effort
  Group-A candidate from
  [`blad-remaining-mermaid-families.md`](blad-remaining-mermaid-families.md)
  and now renders through the ASCII backend like the other spatial
  families; degenerate data (empty, all-zero) is `Unsupported` rather
  than a text summary. Negative values are rejected at parse time.
- Updated the debug-mode tests that pinned 0.12's record dumps and the
  `mindmapCircle` shape token to assert 0.14's spatial geometry.

### Not adopted, and why

- **SVG / DrawList / export surfaces** (`svg`, `parity-svg`,
  `rough-svg`, `native-compact`, `png`/`jpeg`/`pdf`, `DrawListBin v1`,
  Shoal/ELK/Dagre layout backends, `layout-shoal` default). Blad is a
  terminal text viewer; it enables only `ascii` plus per-family
  features. Nothing to wire in.
- **Width-bounded fallback** (`AsciiViewportPolicy::with_max_width` +
  `OverflowPolicy::Fallback` — readable fallback text in `Plain` mode
  for narrow viewports). Deliberately unused: Blad's contract is that
  viewport width is not a layout bound; callers scroll complete,
  unwrapped rows (`width_never_truncates_or_reflows_completed_rows`).
  Adopting it would reflow completed rows and break that contract.
- **Mermaid 13 input semantics** (`CompatibilityPolicy::Mermaid13`,
  `json`/`yaml` admission). Deferred with the pin above; the `json`
  family is interesting for a terminal viewer (collapsible trees) but
  needs its own admission and projection work, not a flag flip.
- **`ascii_capabilities()` / `ascii_supported_diagram_types()`** query
  APIs. Blad keeps its own bounded allowlist (`preflight` + `admit_model`)
  because capability support alone does not imply the resource ceilings
  and HTML/entity rules Blad enforces. Could replace the allowlist
  later if the allowlist grows unwieldy.

## What is new in reedline 0.54

Reedline 0.54 is a large internal rewrite of the painter (a new frame
painter with a cell grid, status/footer/menu row budgeting) plus a
handful of new public APIs. The public trait surface used by maerg —
`Prompt`, `Hinter`, `Completer`, `Reedline`, `IdeMenu`, keybindings —
is unchanged, which is why the bump needed no call-site changes.

New public surface in 0.54:

- **`Prompt::render_prompt_footer(screen_width)`** — lines painted on
  rows *below* the input, below the status line and above any menu.
  The footer gives way first when a menu needs the rows, is hidden in
  history search, and is hidden with the hints once a line is
  submitted. Lines wrap at the screen width; SGR is kept when coloring
  is on.
- **`MenuPlacement`** (`Block` / `Anchored { column, width }`) — menus
  can anchor to the cursor column instead of taking a block of rows.
  `IdeMenu` now returns `Anchored` for non-empty menus.
- **`FileBackedHistory::with_file_read_only`** (and the SQLite
  equivalent) — load a history file without ever writing to it, for
  read-only or full filesystems.
- **`Reedline::with_frame_painter` / `TerminalTakenSignal`** — opt into
  the new frame painter and signal when a completer has taken the
  terminal.
- Unix input now uses `signal-hook` for terminal input handling;
  `jiff` 0.2 -> 1.0 and `rusqlite` 0.41 -> 0.43 (dependency-only).

### Adopted in this upgrade

- **Key hints moved to the prompt footer.** The shell previously
  painted key hints as ghost text on the input line (via a custom
  `KvistHinter`), reserving columns for the prompt and the right-hand
  status badge — a workaround for reedline rendering nothing below the
  input. `KvistPrompt::render_prompt_footer` now returns the same
  whole-group, drop-from-the-tail `key_hints` line, sized to the
  screen width reedline passes in; the footer needs no reservation
  because it is not on the prompt's line, and reedline drops it first
  when a completion menu needs the rows. `KvistHinter` is back to a
  thin wrapper over `DefaultHinter`, and the badge-width bookkeeping
  (`KEY_HINT_PROMPT_RESERVE`, the shared `Arc<Mutex<usize>>`) is gone.

### Not adopted, and why

- **`MenuPlacement::Anchored` / `with_frame_painter`.** The default
  painter already draws the `IdeMenu` anchored in 0.54; the frame
  painter is an opt-in experiment upstream. The shell's menu sizing and
  hint behavior are already covered by the existing keybinding tests;
  switching painters is a behavior change with no measured win here.
- **`with_file_read_only` history.** The shell's history is
  intentionally writable (`.kvist/history`); the read-only constructor
  is for consumers that must not write. No use case in maerg today.
- **`TerminalTakenSignal`.** Only relevant when a completer takes over
  the terminal; `KvistCompleter` never does.
- **Helix / vi visual-mode selection work** in 0.54's edit modes. The
  shell runs Emacs mode only; modal editing is out of scope.

## Deferred proposals (later work, not scheduled)

1. **Admit the remaining Group-A families now that they are clean.**
   C4, architecture, requirement and ZenUML are capability-reported as
   `Diagrammatic` primaries in 0.14 (checked via `ascii_capabilities`
   in a scratch probe; not yet enabled in `blad`). Each needs the
   `diagram-*` feature, a `preflight` entry and an `admit_model`
   ceiling, following the pie pattern — but each model shape differs,
   and `support_level` is `Partial` with a structured-text fallback, so
   each needs a representative-input check that the `Diagrammatic`
   gate accepts before it is admitted. Separate, individually testable
   changes; C4 is the most valuable for agent/DevOps documents. See
   [`blad-remaining-mermaid-families.md`](blad-remaining-mermaid-families.md).
2. **Admit the `json`/`yaml` family** under Mermaid 13 semantics,
   which requires lifting the `Mermaid12` pin for that family (or a
   second renderer). A collapsible JSON/YAML tree is a natural terminal
   form; admission must decide how `collapseDepth` interacts with Blad's
   own bounds.
3. **Group-B families** (sankey, radar, quadrant, treemap, venn,
   cynefin, eventmodeling, ishikawa, railroad, wardley) are no longer
   "no ASCII support": 0.13+ capability data reports a `Diagrammatic`
   primary for every one of them (only `info` remains `StructuredText`
   / summary), and sankey and wardley render diagrammatically in a
   scratch probe. They still need admission work, but it is now the
   same shape as item 1 — feature, allowlist entry, model ceiling, and
   a representative-input check that the primary projection is
   diagrammatic and clean — not a Blad-owned projector. The remaining
   risk is per-family: `Partial` support, structured-text fallbacks
   for dense/degenerate scenes, and model ceilings that have not yet
   been sized. `info` is a static informational diagram, not a
   diagram; leave it unsupported deliberately.
4. **Re-evaluate the `Mermaid12` pin** when Mermaid 13 syntax Blad
   actually needs appears in real documents, or when the `json` family
   (item 2) is admitted. Until then the pin is load-bearing for the
   resource-error contract.
5. **Read-only history for read-only checkouts** — if `kvist shell`
   is ever expected to run against a project directory that must not
   be written, `with_file_read_only` is the upstream mechanism; today
   the shell degrades to in-memory history when the file cannot be
   opened, which is sufficient.

## Verification

- `cargo check -p kvist-blad -p kvist-maerg` — clean.
- `cargo test -p kvist-blad --test mermaid_backend` — 44 passed
  (including the new `pie_renders_clean_percentage_bars`).
- `cargo test -p kvist-maerg --lib` — 1,014 passed, including the new
  `prompt_footer_carries_key_hints_fitting_the_screen_width`.
- `cargo fmt --check` — clean.

## References

- Merman 0.13.0 / 0.13.1 / 0.14.0 changelogs and the
  `V012X_TO_V0130_UPGRADE_GUIDE` / `V013X_TO_V0140_UPGRADE_GUIDE`
  (upstream, `docs/release/`).
- Reedline 0.54.0: `examples/prompt_footer.rs`,
  `src/prompt/base.rs` (`render_prompt_footer` docs),
  `src/menu/mod.rs` (`MenuPlacement`), `src/history/file_backed.rs`
  (`with_file_read_only`).
- `blad/src/mermaid.rs` — `build_renderer` (compatibility pin),
  `preflight`, `admit_model`.
- `maerg/src/bark.rs` — `KvistPrompt::render_prompt_footer`,
  `KvistHinter`, `build_editor`.
