# Blad Feature Showcase

This document exercises Blad's terminal rendering profile. From the repository
root, open it with `blad blad/docs/EXAMPLES.md`, or use `blad docs/EXAMPLES.md`
inside `blad/`. See the [user's guide](USAGE.md) for exact profiles and limits.
This is not a CommonMark/GFM conformance suite: raw HTML is omitted, images
show alternative text only, and inline code has no dedicated table-cell
styling. Tables honor delimiter alignment and bold/italic/strikethrough.

## Headers

# Heading 1
## Heading 2
### Heading 3
#### Heading 4
##### Heading 5
###### Heading 6

## Text Formatting

This is **bold** and this is *italic*. You can combine them: ***bold italic***.

This is ~~strikethrough~~ text.

You can also use `inline code` for commands, variables, and identifiers.

## Links and Images

[GitHub](https://github.com) is a web link.

This is an autolink: https://example.com

The [user's guide][guide] is a reference-style local link.
Jump to [task lists](#task-lists) or follow the [math profile](USAGE.md#limited-mathematical-text).
Following an external URL is an explicit viewer action, not a render-time fetch.

[guide]: USAGE.md

![Alt text](https://example.com/image.png)

The image contributes its alternative text only; no graphic is downloaded.

## Code Blocks

```bash
# Shell script example
for file in *.md; do
    echo "Processing $file"
    blad "$file"
done
```

```python
# Python example
def fibonacci(n):
    """Generate Fibonacci sequence up to n terms."""
    a, b = 0, 1
    sequence = []
    for _ in range(n):
        sequence.append(a)
        a, b = b, a + b
    return sequence

print(fibonacci(10))
```

```rust
// Rust example
fn main() {
    let numbers = vec![1, 2, 3, 4, 5];
    let doubled: Vec<i32> = numbers.iter().map(|x| x * 2).collect();
    println!("{:?}", doubled);
}
```

## Tables

| Feature | Supported | Notes |
|---------|-----------|-------|
| Headers | ✅ | H1-H6 with color coding |
| Bold/Italic | ✅ | Combined formatting |
| Table emphasis | ✅ | **bold**, *italic*, ~~strike~~ and ~~***combinations***~~ |
| Code blocks | ✅ | 50+ languages via syntect |
| Tables | ✅ | Whole-word wrapping and delimiter alignment |
| Math | ✅ | Bounded inline/display text subset |
| Mermaid | ✅ | Admitted spatial text subset plus bounded tree/mindmap trees |

Left/center/right delimiter markers below align both headers and body cells:

| Left marker | Center marker | Right marker |
|:------------|:-------------:|-------------:|
| First | Second | Third |

### Complex Table

| ID | Status | Description | Priority |
|----|--------|-------------|----------|
| BUG-123 | Open | Fix memory leak in parser | High |
| FEAT-456 | In Progress | Add keyboard shortcuts | Medium |
| DOC-789 | Done | Update user guide | Low |

## Blockquotes

> This is a simple blockquote.
> It can span multiple lines.

### GFM Alerts

> [!NOTE]
> This is a note with important information.

> [!TIP]
> Here's a helpful tip for users.

> [!IMPORTANT]
> This information is crucial to know.

> [!WARNING]
> Be careful with this setting.

> [!CAUTION]
> This action cannot be undone.

## Task Lists

Checked and unchecked state remains visible as `[x]` and `[ ]`, including
with `--dump` or monochrome output.

- [x] Complete initial setup
- [x] Write documentation
- [ ] Add more examples
- [ ] Test on different terminals

## Footnotes

This sentence has a footnote[^1] and another one[^2].

[^1]: This is the first footnote.
[^2]: This is the second footnote.

## Superscript and Subscript

Chemical formula: H~2~O

Mathematical notation: x^2^ + y^2^ = z^2^

Combined: E=mc^2^

Unsupported script characters fall back as a complete span: x^2q^ → x^(2q).
Code stays literal: `H~2~O`, and `~~strikethrough~~` is not subscript syntax.

## Math Expressions

### Inline Math

The famous equation $E=mc^2$ relates energy and mass.

The quadratic formula is $x = \frac{-b \pm \sqrt{b^2-4ac}}{2a}$.

### Display Math

$$\int_0^\infty e^{-x^2} dx = \frac{\sqrt{\pi}}{2}$$

$$\sum_{n=1}^\infty \frac{1}{n^2} = \frac{\pi^2}{6}$$

### Greek Letters

$\alpha$ $\beta$ $\gamma$ $\delta$ $\epsilon$ $\zeta$ $\eta$ $\theta$

$\pi$ $\rho$ $\sigma$ $\tau$ $\phi$ $\chi$ $\psi$ $\omega$

### Operators

$\le$ $\ge$ $\ne$ $\approx$ $\equiv$ $\infty$ $\in$ $\notin$ $\subset$ $\supset$

### Source fallback

Unsupported commands preserve the whole expression with an explanation:
$\unknown{x}$.

Optional root indices are outside the admitted grammar: $\sqrt[3]{x}$.
Use `--math source` to preserve all original expressions instead of projecting.

## Mermaid Diagrams

The spatial families (flowchart, sequence, state, class, ER) use a bounded
native text renderer, not a browser or external Mermaid executable. The
tree-shaped families (treeView, mindmap) render as bounded trees through the
same adapter. Some syntax/topologies fall back to visible source; see the
[complete Mermaid profile](USAGE.md#mermaid-diagrams). Use Left/Right for
overflow, `--diagram-charset ascii` for structural ASCII, or `--mermaid source`
to inspect authored source.

### Flowchart

```mermaid
flowchart TD
    A[Start] --> B{Is input valid?}
    B -->|Yes| C[Process data]
    B -->|No| D[Show error]
    C --> E[Generate output]
    D --> F[Exit]
    E --> F
```

### Sequence Diagram

```mermaid
sequenceDiagram
    User->>Blad: Open file
    Blad->>Parser: Parse markdown
    Parser->>Renderer: Render to terminal
    Renderer-->>Blad: Display output
    Blad-->>User: Show document
```

### State Diagram

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> Loading: Open file
    Loading --> Displaying: Parse complete
    Displaying --> Editing: Press 'e'
    Editing --> Displaying: Save and close
    Displaying --> [*]: Press 'q'
```

### Class Diagram

```mermaid
classDiagram
    class MarkdownRenderer {
        -options: RenderOptions
        +render(content, writer)
        +render_markdown(content, writer)
    }
    class RenderOptions {
        theme
        color_depth
        plain
        math
        mermaid
    }
    MarkdownRenderer --> RenderOptions
```

### ER Diagram

```mermaid
erDiagram
    DOCUMENT ||--o{ SECTION : contains
    DOCUMENT {
        string id
        string title
    }
    SECTION {
        int id
        string content
    }
```

The `||` and `o{` cardinalities remain explicit text, not crow's-foot graphics.

### Tree View

The `treeView-beta` header is required (it is what Merman detects). Nested
entries indent by two spaces. Blad renders the tree with its own bounded
projection, so the output is clean — no model-evidence framing.

```mermaid
treeView-beta
blad/
  src/
    lib.rs
    main.rs
    mermaid.rs
  tests/
    mermaid_backend.rs
  Cargo.toml
  README.md
```

Renders as:

```text
└── blad
    ├── src
    │   ├── lib.rs
    │   ├── main.rs
    │   └── mermaid.rs
    ├── tests
    │   └── mermaid_backend.rs
    ├── Cargo.toml
    └── README.md
```

Use `--diagram-charset ascii` for the ASCII connector set
(`+--`/`` `-- `` instead of `├──`/`└──`).

### Mind Map

`mindmap` entries also indent by two spaces; the first node is the root.
Mermaid node-shape markers (`(...)`, `[...]`, `((...))`) are parsed by Merman
as shape information and are not shown in the label.

```mermaid
mindmap
  root
    Rendering
      Tree view
      Mind map
    Backlog
      Git graph
      Gantt
```

Renders as:

```text
root
├── Rendering
│   ├── Tree view
│   └── Mind map
└── Backlog
    ├── Git graph
    └── Gantt
```

### Inspecting Merman's native output

Blad has its own projections for families such as `gitGraph`, `gantt` and
`packet`. To inspect the backend instead, use the debug view. It shows
Merman's branch tracks, timelines and bit grids alongside semantic records:

```bash
blad --dump demo.md --mermaid-tree merman
```

For example, this source shows a `Gantt timeline (elapsed time)` view followed
by `Gantt records` with each task's exact dates and details:

```mermaid
gantt
dateFormat YYYY-MM-DD
title Plan
task1 : 2024-01-01, 3d
task2 : 2024-01-04, 2d
```

## Horizontal Rules

---

A horizontal rule separates sections.

***

A stronger rule, rendered as a heavy line. `~~~` is a code fence, not a rule.

## Lists

### Unordered

- First item
- Second item
  - Nested item
  - Another nested
- Third item

### Ordered

1. First step
2. Second step
   1. Sub-step A
   2. Sub-step B
3. Third step

## Escaping Special Characters

\*Not italic\* but **this is bold**.

\$5.00 is literal currency; numeric-only inline `$5$` also remains literal.
Explicit display mathematics is different: $$5$$

Use backslashes to escape: \# not a heading

## Long Lines and Wrapping

Lorem ipsum dolor sit amet, consectetur adipiscing elit. Sed do eiusmod tempor incididunt ut labore et dolore magna aliqua. Ut enim ad minim veniam, quis nostrud exercitation ullamco laboris nisi ut aliquip ex ea commodo consequat. Duis aute irure dolor in reprehenderit in voluptate velit esse cillum dolore eu fugiat nulla pariatur.

## Mixed Content

Here's a paragraph with **bold**, *italic*, and `code` all together. You can also include a [link](https://example.com) and inline math like $x^2$ in the same line.

> A blockquote can contain **formatted text**, [links](https://example.com), and even `code`.

## YAML Frontmatter

A leading `---` block is recognized as YAML frontmatter and displayed as
syntax-highlighted literal source — including its delimiters — before the
rendered Markdown body. It has no schema, configuration or execution effects.

```markdown
---
title: Frontmatter example
tags: [demo, blad]
published: 2026-12-10
---

# Body

The header above stays literal; this body renders normally.
```

A `+++` block is recognized the same way as TOML frontmatter:

```toml
+++
title = "TOML frontmatter example"
tags = ["demo", "blad"]
+++

# Body

The TOML header above stays literal; this body renders normally.
```

## Empty Lines and Spacing

This paragraph ends here.

And this is a new paragraph after a blank line.

---

## Polyglot Files and Trusted Formats

This showcase is one Markdown document among the formats Blad renders. Open
the repository's own files to exercise the rest:

```bash
# Source code: detection picks the grammar from the extension or shebang
blad --line-numbers blad/src/main.rs
blad blad/ci/verify_package.py

# Structured data: TOML, JSON, YAML and dozens of other grammars
blad blad/Cargo.toml
blad deny.toml
blad --input-format json Cargo.lock

# Unified diffs and patches: color-coded additions, deletions and hunks
git diff | blad
git diff | blad --input-format diff

# Logs: dimmed timestamps and severity colors
blad /var/log/syslog
journalctl -f | blad --input-format log
```

When the input has no recognizable filename, extension or content — a pipe, a
process substitution, a generator's stdout — name the format instead of
letting Blad guess:

```bash
cat events.json | blad --input-format json
./generate-docs | blad --input-format markdown
git show HEAD | blad --input-format diff
```

`--input-format` accepts `markdown`, `plain`/`text`, `diff`/`patch`,
`log`/`syslog` and every bundled syntect grammar by name, alias or extension.
An unknown format fails before any input is read; it is never silently
reinterpreted. See the [user's guide](USAGE.md#choosing-the-input-format) for
the full precedence.

---

*End of Blad feature showcase.*
