# Persistent Memory Infrastructure for Kvist: Pure-Rust, Git-Native Architecture Proposal

> **Architecture Direction:** A 100% pure-Rust, Git-committed, zero-database persistent memory subsystem for **Kvist** (`Fairglow/kvist`), inspired by the 3-tier agent memory model (Immutable Log → Consolidated Index → Prefix-Cache-Safe Hot Context) and aligned with the Agent Skill specification (Markdown + YAML front-matter).

---

## 1. Executive Summary

**Does Kvist benefit from persistent memory infrastructure?**  
**Yes—when built as a deterministic, Git-native, human-auditable memory hierarchy rather than an opaque binary database or vector store.**

For a pure-Rust harness focused on structured autonomous agent design, SQLite (`libsqlite3`) is the wrong foundation: it introduces C FFI, produces unmergeable binary blobs, and creates a second source of truth that drifts from Git.

Instead, Kvist should store its curated persistent memory as **plain Markdown files with YAML front-matter** committed directly to Git (e.g., `.kvist/memory/`), paired with:
1. **A minimal, pure-Rust in-process BM25 search engine** that weights front-matter fields (`title`, `tags`, `aliases`) higher than body text.
2. **An MCP-compatible tool surface** (`memory_list`, `memory_search`, `memory_read`, `memory_write`, `memory_deprecate`) so agents *pull* memory on demand without breaking LLM prefix caching.
3. **An offline Memory Janitor** that runs between tasks—using deterministic Git diffs (`last_verified_commit`) to detect stale notes, normalize terminology, and replace duplicated code with canonical links.

---

## 2. Adapting the 3-Tier Architecture to Pure Rust & Git

| Tier | Original Video Concept | Kvist Pure-Rust / Git Equivalent | Tracked in Git? |
| :--- | :--- | :--- | :--- |
| **L2: Immutable Event Log** | SQLite + FTS5 WAL | Append-only JSONL session logs (`.kvist/logs/*.jsonl`) + Git commit history | Optional / Local (`.gitignore` by default) |
| **L1: Consolidated Memory** | Dreamed Index / Wiki | Curated Markdown + YAML front-matter notes (`.kvist/memory/*.md`), maintained by the **Memory Janitor** | **Yes** (human-readable, PR-reviewable, reproducible) |
| **L0: Hot Cache** | Static Session Context | Deterministic, token-budgeted index header ($\le 1,500$ tokens) built from active L1 front-matter at turn 0 | Generated at runtime (immutable per session) |

### Why This Solves All Four Failure Modes
1. **The Synonym Wall:** Solved by explicit `aliases` in YAML front-matter (maintained by the Janitor) + BM25 token weighting, without needing vector embeddings.
2. **Wiki Bloat & Write Races:** Working agents capture raw discoveries via `memory_write` but are forbidden from reorganizing the corpus mid-task; the single-writer **Memory Janitor** consolidates, deduplicates, and prunes between tasks.
3. **The Prefix-Cache Tax:** L0 is injected once at turn 0 and **never mutated** during a session. Agents pull L1 notes via MCP tool calls appended to the conversation tail, preserving 90%+ KV prefix cache hit rates.
4. **Staleness & Drift:** Every note records `sources` (file paths) and `last_verified_commit`. Kvist detects stale notes deterministically via `git diff` before spending a single LLM token.

---

## 3. Search Strategy: `rg` vs. Pure-Rust BM25

A key design decision is whether to shell out to `rg` (ripgrep) or implement search directly in Rust.

| Criterion | Shelling out to `rg` | Pure-Rust Front-Matter + BM25 Index |
| :--- | :--- | :--- |
| **Dependencies** | Requires `rg` installed on user's `PATH` | **Zero external binaries**; 100% self-contained Rust |
| **Structure Awareness** | Blind to YAML front-matter vs. Markdown body | **Field-weighted** (`title` / `aliases` / `tags` > `body`) |
| **Ranking** | Raw file/line order (noisy for agents) | **BM25 relevance ranking** (rare terms & high-signal matches first) |
| **Filtering** | Awkward regexes to exclude `status: deprecated` | Native structured filtering (`status`, `tags`, `sources`) |
| **Speed (50–2,000 notes)** | ~5–15 ms (including process spawn) | **~1–5 ms** in-process |

### Verdict: **Implement Pure-Rust BM25**
Yes, implementing a lightweight **BM25** scorer in Rust is the right call. It takes ~120 lines of dependency-free Rust, eliminates external binary assumptions, respects YAML front-matter semantics (`status: active`, `aliases`, `tags`), and gives agents ranked, high-signal results instead of raw grep dumps.

*(Note: If L2 raw JSONL logs ever grow to tens of thousands of entries and need full-text search, you can later add `tantivy`—a pure-Rust Lucene equivalent—as a disposable, gitignored cache in `.kvist/cache/`.)*

---

## 4. Note Format (Agent Skill–Compatible)

Stored in `.kvist/memory/<id>.md`. Designed to be readable by humans, renderable in `kvist-blad`, and cleanly diffable in Git:

```markdown
---
id: sandbox-ro-mounts
title: Bubblewrap Read-Only Mount Invariants
status: active # active | deprecated | superseded
superseded_by: null
tags: [sandbox, bwrap, security, runner]
aliases: [bubblewrap, mount-flags, zero-trust]
sources:
  - crates/agent_runner/SPEC.md
  - crates/agent_runner/src/sandbox.rs
last_verified_commit: a1b2c3d
updated_at: 2026-12-12
---

## Summary
The sandboxed runner must mount the workspace read-only except for the active task's scratch directory.

## Invariants & Gotchas
- Binding `/proc` without `--unshare-pid` leaks host process metadata.
- Flag order matters: see [sandbox.rs](../../crates/agent_runner/src/sandbox.rs) for the exact `--ro-bind` sequence; reordering silently shadows inner mounts.
```

---

## 5. Pure-Rust BM25 Search Module Sketch

A minimal, zero-database, field-weighted BM25 implementation in pure Rust. It boosts matches in `title`, `tags`, and `aliases` so agents hit the right note even with short or partial queries.

```rust
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum NoteStatus {
    Active,
    Deprecated,
    Superseded,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NoteFrontMatter {
    pub id: String,
    pub title: String,
    pub status: NoteStatus,
    pub superseded_by: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub aliases: Vec<String>,
    #[serde(default)]
    pub sources: Vec<String>,
    pub last_verified_commit: Option<String>,
    pub updated_at: Option<String>,
}

#[derive(Debug, Clone)]
pub struct MemoryNote {
    pub path: PathBuf,
    pub meta: NoteFrontMatter,
    pub body: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SearchHit {
    pub id: String,
    pub title: String,
    pub status: NoteStatus,
    pub score: f64,
    pub tags: Vec<String>,
    pub snippet: String,
}

pub struct MemoryIndex {
    notes: Vec<MemoryNote>,
    /// Pre-tokenized weighted term frequencies per document
    doc_tf: Vec<HashMap<String, f64>>,
    doc_len: Vec<f64>,
    avg_doc_len: f64,
    /// Document frequency: number of docs containing each term
    df: HashMap<String, usize>,
}

impl MemoryIndex {
    /// Build an in-memory BM25 index from loaded Markdown notes.
    pub fn build(notes: Vec<MemoryNote>) -> Self {
        let mut doc_tf = Vec::with_capacity(notes.len());
        let mut doc_len = Vec::with_capacity(notes.len());
        let mut df: HashMap<String, usize> = HashMap::new();

        for note in &notes {
            let mut tf: HashMap<String, f64> = HashMap::new();

            // Field weighting: metadata carries higher signal than body prose
            Self::accumulate_tokens(&note.meta.id, 3.0, &mut tf);
            Self::accumulate_tokens(&note.meta.title, 3.0, &mut tf);
            for tag in &note.meta.tags {
                Self::accumulate_tokens(tag, 2.5, &mut tf);
            }
            for alias in &note.meta.aliases {
                Self::accumulate_tokens(alias, 2.5, &mut tf);
            }
            Self::accumulate_tokens(&note.body, 1.0, &mut tf);

            let len: f64 = tf.values().sum();
            for term in tf.keys() {
                *df.entry(term.clone()).or_insert(0) += 1;
            }

            doc_tf.push(tf);
            doc_len.push(len);
        }

        let avg_doc_len = if doc_len.is_empty() {
            1.0
        } else {
            (doc_len.iter().sum::<f64>() / doc_len.len() as f64).max(1.0)
        };

        Self { notes, doc_tf, doc_len, avg_doc_len, df }
    }

    /// Standard BM25 scoring (k1 = 1.5, b = 0.75) with optional status & tag filters.
    pub fn search(
        &self,
        query: &str,
        include_deprecated: bool,
        tag_filter: Option<&[String]>,
        limit: usize,
    ) -> Vec<SearchHit> {
        const K1: f64 = 1.5;
        const B: f64 = 0.75;

        let n = self.notes.len() as f64;
        if n == 0.0 {
            return Vec::new();
        }

        let query_terms: HashSet<String> = Self::tokenize(query).into_iter().collect();
        let mut hits = Vec::new();

        for (i, note) in self.notes.iter().enumerate() {
            if !include_deprecated && note.meta.status != NoteStatus::Active {
                continue;
            }
            if let Some(required_tags) = tag_filter {
                if !required_tags.iter().all(|t| note.meta.tags.contains(t)) {
                    continue;
                }
            }

            let mut score = 0.0;
            let tf_map = &self.doc_tf[i];
            let dl = self.doc_len[i];

            for term in &query_terms {
                let Some(&tf) = tf_map.get(term) else { continue };
                let doc_freq = *self.df.get(term).unwrap_or(&0) as f64;
                // BM25 IDF with +1 smoothing to avoid negative scores on small corpora
                let idf = ((n - doc_freq + 0.5) / (doc_freq + 0.5) + 1.0).ln();
                let denom = tf + K1 * (1.0 - B + B * (dl / self.avg_doc_len));
                score += idf * ((tf * (K1 + 1.0)) / denom);
            }

            if score > 0.0 {
                hits.push(SearchHit {
                    id: note.meta.id.clone(),
                    title: note.meta.title.clone(),
                    status: note.meta.status.clone(),
                    score,
                    tags: note.meta.tags.clone(),
                    snippet: Self::extract_snippet(&note.body, 200),
                });
            }
        }

        hits.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal));
        hits.truncate(limit);
        hits
    }

    fn accumulate_tokens(text: &str, weight: f64, tf: &mut HashMap<String, f64>) {
        for token in Self::tokenize(text) {
            *tf.entry(token).or_insert(0.0) += weight;
        }
    }

    fn tokenize(text: &str) -> Vec<String> {
        text.to_lowercase()
            .split(|c: char| !c.is_alphanumeric() && c != '_')
            .filter(|s| s.len() >= 2)
            .map(|s| s.to_string())
            .collect()
    }

    fn extract_snippet(body: &str, max_chars: usize) -> String {
        let trimmed = body.trim();
        if trimmed.chars().count() <= max_chars {
            trimmed.to_string()
        } else {
            format!("{}…", trimmed.chars().take(max_chars).collect::<String>())
        }
    }
}
```

---

## 6. MCP-Compatible Tool Schemas

Exposing memory via a compact, MCP-compatible tool surface keeps Kvist interoperable with the Agent Skills ecosystem and preserves prompt prefix caching.

```json
[
  {
    "name": "memory_list",
    "description": "List available project memory notes (IDs, titles, tags, status). Use this first for cheap overview/discovery.",
    "inputSchema": {
      "type": "object",
      "properties": {
        "status": {
          "type": "string",
          "enum": ["active", "deprecated", "superseded", "all"],
          "default": "active"
        },
        "tag": {
          "type": "string",
          "description": "Optional tag to filter notes."
        }
      }
    }
  },
  {
    "name": "memory_search",
    "description": "BM25 relevance-ranked search across memory note titles, tags, aliases, and bodies.",
    "inputSchema": {
      "type": "object",
      "required": ["query"],
      "properties": {
        "query": { "type": "string" },
        "tags": {
          "type": "array",
          "items": { "type": "string" }
        },
        "include_deprecated": { "type": "boolean", "default": false },
        "limit": { "type": "integer", "default": 5, "maximum": 20 }
      }
    }
  },
  {
    "name": "memory_read",
    "description": "Read the full YAML front-matter and Markdown body of a specific memory note by ID.",
    "inputSchema": {
      "type": "object",
      "required": ["id"],
      "properties": {
        "id": { "type": "string" }
      }
    }
  },
  {
    "name": "memory_write",
    "description": "Create or update a memory note for durable architectural invariants, non-obvious gotchas, or key decisions. Do NOT duplicate source code; link to canonical files instead.",
    "inputSchema": {
      "type": "object",
      "required": ["id", "title", "tags", "sources", "body"],
      "properties": {
        "id": {
          "type": "string",
          "pattern": "^[a-z0-9-]+$",
          "description": "Kebab-case unique identifier (maps to .kvist/memory/<id>.md)."
        },
        "title": { "type": "string" },
        "tags": { "type": "array", "items": { "type": "string" } },
        "aliases": { "type": "array", "items": { "type": "string" } },
        "sources": {
          "type": "array",
          "items": { "type": "string" },
          "description": "Repo-relative file paths this note depends on (used for Git staleness detection)."
        },
        "body": { "type": "string", "description": "Concise Markdown content with relative links to source files." }
      }
    }
  },
  {
    "name": "memory_deprecate",
    "description": "Mark an obsolete or incorrect memory note as deprecated or superseded without deleting Git history.",
    "inputSchema": {
      "type": "object",
      "required": ["id", "reason"],
      "properties": {
        "id": { "type": "string" },
        "reason": { "type": "string" },
        "superseded_by": {
          "type": "string",
          "description": "Optional ID of the newer note that replaces this one."
        }
      }
    }
  }
]
```

---

## 7. The Memory Janitor: Deterministic Staleness + System Prompt

### Deterministic Pre-Pass (Zero LLM Tokens)
Before invoking the Memory Janitor LLM between tasks (via `kvist memory tidy`), Kvist runs a fast Rust + Git check:
1. For each `active` note with `sources` and `last_verified_commit`, run `git diff --name-only <last_verified_commit>..HEAD -- <sources>`.
2. Flag any note whose referenced files changed or were deleted.
3. Flag any broken relative Markdown links inside `.kvist/memory/*.md`.
4. Only pass **flagged notes** (plus any newly created notes from the last session) to the Janitor.

### Memory Janitor System Prompt
```markdown
You are the Kvist Memory Janitor. Your job is to maintain `.kvist/memory/` as a concise, accurate, high-signal knowledge base for autonomous coding agents and human engineers.

You run BETWEEN tasks. You have read-only access to the repository and read/write access to `.kvist/memory/` via the memory tools.

## Core Principles
1. **Link, Never Duplicate:** If a note copies code blocks, CLI flags, or spec tables that already exist in the repository, replace the copy with a concise summary and a relative Markdown link to the canonical source file (e.g., `[sandbox.rs](../../crates/agent_runner/src/sandbox.rs)`).
2. **Verify Against Truth:** For every note flagged as stale by Git, inspect the changed `sources` files.
   - If the note is still accurate, update `last_verified_commit` to `HEAD`.
   - If the codebase changed, update the note to match reality and update `last_verified_commit`.
   - If the concept was removed or replaced, call `memory_deprecate` with a clear reason and `superseded_by` ID.
3. **Normalize Taxonomy & Defeat Synonyms:** Consolidate duplicate tags (e.g., prefer `sandbox` over `sandboxing`) and populate `aliases` with alternative terms developers or agents might search for.
4. **Prevent Bloat:** Merge overlapping notes into a single canonical note. Keep each note focused, scannable, and under ~300 words whenever possible.
5. **Security Hygiene:** Immediately strip any accidental secrets, API keys, local absolute paths, or ephemeral task chatter.

## Output
After completing your updates, output a brief bulleted changelog of notes verified, updated, merged, or deprecated so the user can review the Git diff cleanly.
```

---

## 8. SWOT Analysis (Pure-Rust, Git-Native Edition)

| | **Helpful (to Kvist's goals)** | **Harmful (to Kvist's goals)** |
| :--- | :--- | :--- |
| **Internal** | **Strengths**<br>• **100% Pure Rust:** Zero C FFI, zero external binaries (`rg`/SQLite), fast clean builds.<br>• **Git-Native & Reproducible:** Every memory state is tied to a Git commit, diffable in PRs, and revertible.<br>• **Deterministic Staleness:** `sources` + `last_verified_commit` catches outdated notes with zero LLM cost.<br>• **Human-Readable:** Markdown + YAML front-matter renders natively in `kvist-blad` and matches Agent Skills. | **Weaknesses**<br>• **Not for massive raw logs:** Plain-file BM25 is ideal for 50–2,000 curated notes, not millions of raw telemetry rows.<br>• **Janitor LLM cost:** Periodic consolidation still requires a small, fast LLM call when sources change.<br>• **Discipline required:** Working agents must be prompted not to spam `memory_write` with trivial notes. |
| **External** | **Opportunities**<br>• **Team-shared agent memory:** Committing `.kvist/memory/` lets every developer's Kvist agent inherit the same architectural context.<br>• **MCP / Agent Skills interoperability:** Any MCP-compatible agent can read/search Kvist's memory out of the box.<br>• **Clean separation of concerns:** L1 lives in Git; optional L2 raw logs stay local. | **Threats**<br>• **Merge conflicts on busy repos:** Two parallel branches editing the same memory note could conflict (mitigated by one-file-per-note kebab-case IDs).<br>• **Indirect prompt injection:** Untrusted PRs could try to sneak malicious instructions into `.kvist/memory/` (mitigated by PR review + data-only delimiters). |

---

## 9. Phased Implementation Plan

1. **Phase 1 — Storage & Pure-Rust BM25 (`kvist-memory` / `kvist-rot`):**
   * Define `NoteFrontMatter` + Markdown parser (YAML front-matter split + `serde_yaml`).
   * Implement the in-process `MemoryIndex` with field-weighted BM25.
   * Add CLI commands: `kvist memory list`, `kvist memory search <q>`, `kvist memory check` (Git staleness + broken link checker).
2. **Phase 2 — MCP Tool Surface & Static L0 Injection:**
   * Expose `memory_list`, `memory_search`, `memory_read`, `memory_write`, and `memory_deprecate` to Kvist's agent loop.
   * Generate a static, token-budgeted L0 summary of active note titles/tags at session start (immutable for the session to protect prefix caching).
3. **Phase 3 — The Memory Janitor (`kvist memory tidy`):**
   * Wire up the deterministic Git diff pre-pass.
   * Run the Janitor agent over flagged/new notes between tasks, leaving clean diffs for human review or automated commit.