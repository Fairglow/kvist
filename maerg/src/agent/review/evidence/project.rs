//! Read-only, lazily loaded project-wide snapshot for architect sessions.
//!
//! The architect may inspect every component's source, tests, intent
//! documents and `TODOS.yaml`, the project architecture and root contract,
//! and peer/dependency source. Nothing here is writable: the snapshot is a
//! plain in-memory index of file contents taken on first inspection, and
//! only bounded pages ever leave the host through `evidence_requests`.
//!
//! Traversal is bounded and refuses links, exactly like the review source
//! snapshot, so a hostile or malformed tree cannot expand the scope.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Component, Path, PathBuf};

use serde_json::{Value, json};

use super::super::redact;
use super::EvidenceRequest;
use super::inspection::Inspection;

const PAGE: usize = 4096;
const MAX_FILE_BYTES: u64 = 4 * 1024 * 1024;
const MAX_FILES: usize = 20_000;
const MAX_TOTAL_BYTES: u64 = 512 * 1024 * 1024;
const MAX_DEPTH: usize = 24;
const MAX_SEARCH_MATCHES: usize = 32;

/// Skip directories that never contain reviewable intent or source.
const SKIPPED_DIRS: &[&str] = &[
    ".git",
    ".kvist",
    ".kvist-recovery",
    ".skott",
    "target",
    "node_modules",
    "vendor",
    "dist",
    "__pycache__",
    ".review-scratch",
    ".repro-tui",
    ".work-docs",
    ".agents",
    ".config",
    ".zed",
    ".github",
    ".go-offline-native-cache",
];

/// Compact index entry: one file's location and size, for the initial map.
#[derive(Clone, Debug)]
pub(crate) struct ArchitectIndex {
    /// Project-relative path of the file.
    pub(crate) path: String,
    /// Byte length of the file.
    pub(crate) bytes: usize,
    /// Line count of the file.
    pub(crate) lines: usize,
}

/// Read-only project-wide snapshot. Loaded once, on first inspection.
pub(crate) struct ArchitectSnapshot {
    /// Project-relative path -> file contents.
    files: BTreeMap<String, String>,
    /// First-prompt index: paths, byte and line counts, grouped by area.
    index: Vec<ArchitectIndex>,
}

impl ArchitectSnapshot {
    /// Paged, read-only inspection: list, read or search project files.
    pub(super) fn inspect(
        &self,
        operation: Inspection,
        request: &EvidenceRequest,
        redactions: &[String],
    ) -> Value {
        let path = request.path.as_str();
        if path.len() > PAGE || path.chars().any(char::is_control) {
            return json!({"error": "invalid inspection path"});
        }
        let display = redact(path, redactions);
        let prefix = request.prefix.as_deref().unwrap_or_default();
        let offset = request.start_byte.unwrap_or(0);
        let cursor = request.cursor.unwrap_or(0);
        let valid_query = request.query.as_deref().filter(|query| {
            !query.trim().is_empty() && query.len() <= 256 && !query.chars().any(char::is_control)
        });
        let in_scope = |file: &str| path == "." || Path::new(file).starts_with(path);
        match operation {
            Inspection::ListFiles => {
                let files = self
                    .index
                    .iter()
                    .filter(|entry| in_scope(&entry.path))
                    .filter(|entry| {
                        entry
                            .path
                            .rsplit('/')
                            .next()
                            .is_some_and(|name| name.starts_with(prefix))
                    })
                    .map(|entry| {
                        json!({
                            "path": redact(&entry.path, redactions),
                            "bytes": entry.bytes,
                            "lines": entry.lines,
                        })
                    });
                page(&display, "files", files, cursor)
            }
            Inspection::ReadFile => {
                let Some(text) = self.files.get(path) else {
                    return json!({"path": display, "error": "not in the project snapshot; list `.` and use a returned path"});
                };
                if request.start_line.is_some() || request.end_line.is_some() {
                    let (start, end) = match (request.start_line, request.end_line) {
                        (Some(start), Some(end))
                            if start > 0 && end >= start && end - start < 1200 =>
                        {
                            (start, end)
                        }
                        _ => {
                            return json!({"path": display, "error": "give a one-based line range of at most 1200 lines"});
                        }
                    };
                    let text = redact(text, redactions);
                    let lines: Vec<&str> =
                        text.lines().skip(start - 1).take(end - start + 1).collect();
                    if lines.is_empty() {
                        return json!({"path": display, "start_line": start, "error": "range starts past end of file"});
                    }
                    return json!({
                        "path": display, "start_line": start,
                        "end_line": start + lines.len() - 1, "lines": lines,
                    });
                }
                let text = redact(text, redactions);
                if offset > text.len() || !text.is_char_boundary(offset) {
                    return json!({"path": display, "error": "start_byte must be a valid UTF-8 boundary"});
                }
                let mut end = text.len().min(offset.saturating_add(PAGE));
                while !text.is_char_boundary(end) {
                    end -= 1;
                }
                let next = (end < text.len()).then_some(end);
                json!({
                    "path": display, "start_byte": offset, "end_byte": end,
                    "next_byte": next, "content": &text[offset..end],
                })
            }
            Inspection::SearchFiles => {
                let Some(query) = valid_query else {
                    return json!({"path": display, "error": "search_files requires a nonblank literal query of at most 256 bytes"});
                };
                let mut matches: Vec<Value> = Vec::new();
                for (file, text) in &self.files {
                    if !in_scope(file) {
                        continue;
                    }
                    for (index, line) in text.lines().enumerate() {
                        if line.contains(query) {
                            matches.push(json!({
                                "path": redact(file, redactions),
                                "line": index + 1,
                                "text": redact(line, redactions),
                            }));
                        }
                    }
                    if matches.len() >= MAX_SEARCH_MATCHES {
                        break;
                    }
                }
                let total = matches.len();
                let page = matches
                    .into_iter()
                    .skip(cursor)
                    .take(MAX_SEARCH_MATCHES)
                    .collect::<Vec<_>>();
                let next = (cursor + page.len() < total).then_some(cursor + page.len());
                json!({
                    "path": display, "query": query, "matches": page,
                    "total": total, "next_cursor": next,
                })
            }
        }
    }

    /// The compact starting map: every file, its size and line count.
    pub(crate) fn index_text(&self) -> String {
        json!({
            "project_index": self.index.iter().map(|entry| {
                json!({"path": entry.path, "bytes": entry.bytes, "lines": entry.lines})
            }).collect::<Vec<_>>(),
            "note": "Read-only project snapshot. List, read and search with evidence_requests; nothing here is writable.",
        })
        .to_string()
    }
}

fn page<I: IntoIterator<Item = Value>>(display: &str, key: &str, items: I, cursor: usize) -> Value {
    let all: Vec<Value> = items.into_iter().collect();
    let total = all.len();
    let page_items: Vec<Value> = all.into_iter().skip(cursor).take(64).collect();
    let next = (cursor + page_items.len() < total).then_some(cursor + page_items.len());
    json!({ "path": display, key: page_items, "total": total, "next_cursor": next })
}

/// Loads the snapshot from `root`, refusing links and bounding the walk.
/// Files that are not valid UTF-8 or exceed the per-file cap are skipped
/// (reported in the index only when readable); unreadable entries are
/// skipped rather than failing the whole session.
pub(crate) fn load(root: &Path) -> Result<ArchitectSnapshot, String> {
    let metadata = fs::symlink_metadata(root)
        .map_err(|error| format!("cannot inspect project root: {error}"))?;
    if metadata.is_symlink() || !metadata.is_dir() {
        return Err("project root must be a real directory".into());
    }
    let mut files: BTreeMap<String, String> = BTreeMap::new();
    let mut total_bytes: u64 = 0;
    let mut pending: Vec<(PathBuf, usize)> = vec![(root.to_path_buf(), 0)];
    while let Some((path, depth)) = pending.pop() {
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(_) => continue,
        };
        if metadata.is_symlink() || depth > MAX_DEPTH {
            continue;
        }
        if metadata.is_dir() {
            let entries = match fs::read_dir(&path) {
                Ok(entries) => entries,
                Err(_) => continue,
            };
            let mut children: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
            children.sort();
            for child in children.into_iter().rev() {
                let name = child
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or("");
                if name.starts_with('.') && SKIPPED_DIRS.contains(&name) {
                    continue;
                }
                if SKIPPED_DIRS.contains(&name) {
                    continue;
                }
                pending.push((child, depth + 1));
            }
            continue;
        }
        if !metadata.is_file() || metadata.len() > MAX_FILE_BYTES {
            continue;
        }
        if files.len() >= MAX_FILES {
            break;
        }
        if total_bytes.saturating_add(metadata.len()) > MAX_TOTAL_BYTES {
            break;
        }
        let relative = match path.strip_prefix(root) {
            Ok(relative)
                if !relative
                    .components()
                    .any(|part| matches!(part, Component::ParentDir)) =>
            {
                relative.to_string_lossy().replace('\\', "/")
            }
            _ => continue,
        };
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(_) => continue,
        };
        let Ok(text) = String::from_utf8(bytes) else {
            continue;
        };
        total_bytes = total_bytes.saturating_add(text.len() as u64);
        files.insert(relative, text);
    }
    let index = files
        .iter()
        .map(|(path, text)| ArchitectIndex {
            path: path.clone(),
            bytes: text.len(),
            lines: text.lines().count(),
        })
        .collect();
    Ok(ArchitectSnapshot { files, index })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_indexes_source_and_intent_and_skips_hidden_state() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("skott/src")).unwrap();
        fs::write(dir.path().join("ROOT_CONTRACT.md"), "root\n").unwrap();
        fs::write(dir.path().join("skott/CONTRACT.md"), "contract\n").unwrap();
        fs::write(dir.path().join("skott/src/main.rs"), "fn main() {}\n").unwrap();
        fs::create_dir_all(dir.path().join(".kvist")).unwrap();
        fs::write(dir.path().join(".kvist/secret"), "no\n").unwrap();
        let snapshot = load(dir.path()).unwrap();
        let paths: Vec<&str> = snapshot
            .index
            .iter()
            .map(|entry| entry.path.as_str())
            .collect();
        assert!(paths.contains(&"ROOT_CONTRACT.md"));
        assert!(paths.contains(&"skott/CONTRACT.md"));
        assert!(paths.contains(&"skott/src/main.rs"));
        assert!(!paths.iter().any(|path| path.starts_with(".kvist")));
    }

    #[test]
    fn inspect_pages_reads_and_searches() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("a.txt"), "one\nneedle\nthree\n").unwrap();
        let snapshot = load(dir.path()).unwrap();
        let list = snapshot.inspect(
            Inspection::ListFiles,
            &EvidenceRequest {
                path: ".".into(),
                start_line: None,
                end_line: None,
                query: None,
                operation: Some(Inspection::ListFiles),
                start_byte: None,
                cursor: None,
                prefix: None,
            },
            &[],
        );
        assert_eq!(list["total"], 1);
        let found = snapshot.inspect(
            Inspection::SearchFiles,
            &EvidenceRequest {
                path: ".".into(),
                start_line: None,
                end_line: None,
                query: Some("needle".into()),
                operation: Some(Inspection::SearchFiles),
                start_byte: None,
                cursor: None,
                prefix: None,
            },
            &[],
        );
        assert_eq!(found["matches"][0]["line"], 2);
    }
}
