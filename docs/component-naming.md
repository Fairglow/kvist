# Component Naming

> Rationale and source of truth for the Kvist component names. Every component
> is named after a plant part, and each part is chosen because it mirrors the
> role that component plays in the system.

## Why a botanical theme?

The workspace originally had four components with interchangeable, self-describing
but forgettable names — `agent_runner`, `agent_runtime`, `engine`,
`sandbox_runner`. Those names told you what each component *does*, but not *which
one is which*.

The new names keep that one-to-one correspondence (each name still maps to exactly
one component) while giving each component an identity. The theme is a growing
plant: the workspace resolves to a single stem built from a **tip, a medium, a
core, a shell, a leaf, and the roots that feed it.**

## The naming convention

Every component is identified by a plant part, and that single word drives all
four naming surfaces:

- **Directory** — the bare plant part: `maerg/`, `sav/`, `galla/`, `skott/`,
  `blad/`, `roetter/`.
- **Package** (Cargo `name`) — `kvist-<part>`: `kvist-maerg`, `kvist-sav`,
  `kvist-galla`, `kvist-skott`, `kvist-blad`, `kvist-roetter`. The `kvist-`
  prefix keeps every published crate in the product namespace.
- **Library** (crate name used in `use` paths) — the bare plant part: `maerg`,
  `sav`, `galla`, `skott`, `blad`, `roetter`. Consumers write
  `use sav::…` / `use roetter::…`; the manifest maps the package to the lib via
  `[lib] name = "…"`.
- **Binary** — the bare plant part (`sav`, `galla`, `skott`, `blad`), with one
  deliberate exception: the root component's binary is the **product name**
  `kvist`, not `maerg`. No binary carries a `-run` / `-runner` / `-tool`
  suffix; the plant part alone is the executable name.

The plant part is chosen to mirror the component's responsibility. The name is
memorable rather than self-documenting, so this document is the source of truth
and must be kept in sync with the code.

## The components

| Component (old → new) | Directory | Package | Library | Binary | Plant part | Role |
| --- | --- | --- | --- | --- | --- | --- |
| `agent_runner` → **skott** | `skott/` | `kvist-skott` | `skott` | `skott` | bud / sprout / shoot | the active growth tip |
| `agent_runtime` → **sav** | `sav/` | `kvist-sav` | `sav` | `sav` | sap / resin | the fluid runtime medium |
| `engine` → **maerg** | `maerg/` | `kvist-maerg` | `maerg` | `kvist` *(product name)* | pith / marrow | the vital core channel |
| `sandbox_runner` → **galla** | `galla/` | `kvist-galla` | `galla` | `galla` | gall | the protective quarantine shell |
| *(new) Markdown viewer → **blad*** | `blad/` | `kvist-blad` | `blad` | `blad` | blade / leaf | the visual surface you read |
| *(new) shared deps → **roetter*** | `roetter/` | `kvist-roetter` | `roetter` | *(library)* | root / roots | the part that draws in what the stem needs |

## Each component

### skott — bud / sprout / shoot
- **Was:** `agent_runner`
- **Role:** the interactive/headless workspace agent — the part that actually
  executes and pushes new work out along the branch.
- **Why the name:** a shoot is the active growth tip, where the system does its
  moving. It consumes what `sav` carries and drives the rest of the stem to grow.

### sav — sap / resin
- **Was:** `agent_runtime`
- **Role:** the reusable, provider-neutral runtime the other components depend on —
  prompt acquisition, command rendering, process supervision, profiles, model
  transport.
- **Why the name:** sap is the fluid that carries activity, nutrition, and
  instructions through a living stem. Nothing would move without it flowing.

### maerg — pith / marrow
- **Was:** `engine`
- **Role:** project artifacts, discovery, validation, status, queues, policy, task
  lifecycle, evidence, and CLI dispatch — the coordinating core.
- **Why the name:** the pith is the innermost structural channel of a stem; it
  sustains and coordinates everything. This is the central piece the rest is
  organized around.

### galla — gall
- **Was:** `sandbox_runner`
- **Role:** the independently installed Linux enforcement boundary — strict request
  validation and Bubblewrap isolation for approved tasks.
- **Why the name:** a gall is an isolated, hardened protective capsule a plant forms
  around an encroaging organism so it cannot affect the rest of the tree. The
  sandbox runner is exactly that: a sealed, hardened boundary that quarantines
  untrusted execution so it can't reach the tree.

### blad — blade / leaf
- **Role:** the Markdown-viewer TUI — the terminal UI for reading and navigating
  rendered Markdown.
- **Why the name:** a blade is the outer, formatted surface of a stem that you
  actually see and read — the right name for a viewer that turns structured content
  into something legible.

### roetter — root / roots
- **Role:** the shared, headless library that owns locked dependency acquisition
  and offline readiness — it reaches down into the native Cargo registry and Git
  caches and draws the material the rest of the stem needs.
- **Why the name:** roots are the part of a plant that reaches into the soil and
  takes in what the stem needs, feeding the sap (`sav`) that carries it upward.
  The name is the Swedish plural *rötter* with the umlaut stripped to `roetter`,
  matching the `maerg` spelling of *märg*; the doubled vowel keeps it reading as a
  foreign plural and sidesteps the English "rot" (decay) association.

## Subdirectory-level renames

Not every rename is a whole component. A few are narrower — a single source
directory inside a component — and they live under that component's subtree:

| Old | New | Scope | Meaning |
| --- | --- | --- | --- |
| `engine/shell` → **bark** | subdirectory of `engine/` (now `maerg/`) | `engine/src/shell*` → `maerg/src/bark*` | durable, protective outer shell through which the outside world touches the tree |

- **Was:** `engine/shell` (the `shell.rs` module plus `shell/` subdirectory inside
  the `engine` component crate).
- **Now:** `bark` (`maerg/src/bark.rs` and `maerg/src/bark/`), the durable,
  protective outer shell through which the outside world touches the tree.
- **Why the name:** bark is the protective exterior of the stem — distinct from
  the pith/marrow core (`maerg`) it surrounds. It mirrors the shell's role as the
  boundary where commands, prompts, and the user meet the workspace.
- **Wiring:** `maerg/src/lib.rs` declares `pub mod bark;` and no `shell` module
  path remains anywhere in the crate. The rename moved files and updated every
  internal reference; remaining occurrences of the word "shell" in this crate are
  comments and user-facing strings (e.g. the `kvist shell` command), which are
  deliberately left as-is.

## Proposed interface and subsystem names

These are not new peer components, crates, or binaries. Use the plain-language
label with a name on first introduction; do not make users learn Swedish to
find a command.

| Name | Meaning | Role |
| --- | --- | --- |
| [Krona](proposals/skott-kvist-mcp.md) | Crown or canopy, as in *trädkrona* | The proposed primary Kvist workspace; a mode of Skott's TUI, not the workflow authority. |
| Bark | The tree's protective exterior | The deterministic Kvist command shell, with completion, help and settings. |
| [Sovra](proposals/decision-engine.md) | Sift or select | Maerg's decision subsystem; “Decisions” in the UI, `decision` in the CLI. |
| [Forma](proposals/proposal-lifecycle.md) | Shape or form | Maerg's proposal subsystem; “Proposals” in the UI. |

Use the new terminology in display text and the `REQ-SOVRA-*` requirement
locators. Preserve existing task IDs, regression selectors and evidence
references.

## Notes and tradeoffs

- **Stands out, but isn't self-documenting.** `agent_runner` told you its job;
  `skott` tells you nothing until you read this file. Keep this document updated as
  the source of truth.
- **Short names carry collision risk.** `sav` visually resembles "save", and short
  words are easy to mistype in CLI usage or scripts. Consider whether that's
  acceptable where these names surface.
- **Name vs. path vs. ID.** A component still maps to a directory, a crate, and (for
  the root) a stable ID. Decide which of each a rename touches so nothing is left
  inconsistent.
- **A deliberate touch:** `skott`, `galla`, `blad`, and `roetter` are genuine Swedish
  words for the plant parts they name — fitting for an author named Lindblad
  (blad = leaf, lind = linden/birch). `maerg` is the umlaut-stripped spelling of
  *märg* (marrow) and `roetter` of *rötter* (roots); the doubled vowels keep them
  reading as foreign rather than as English "marg" or "rot". This makes the set
  read as chosen rather than random.
