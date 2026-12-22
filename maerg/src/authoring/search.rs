use std::{
    borrow::Cow,
    ffi::OsStr,
    fs::{self, File},
    io::{self, Read},
    os::fd::AsRawFd,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use nix::fcntl::{OFlag, open, openat};
use nix::sys::stat::Mode;
use sav::{ToolDefinition, ToolIntent};
use serde_json::{Map, Value, json};

use super::{
    EXCLUDED_READ_DIRS, MAX_CONTENT_BYTES, MAX_DESTINATION_DEPTH, ReadOutcome, ReadRecord,
};

const MAX_VISITS: usize = 20_000;
const MAX_BYTES: usize = 16 * 1024 * 1024;
const MAX_MATCHES: usize = 32;
const TIME: Duration = Duration::from_secs(2);
const MAX_QUERY: usize = 256;
pub(super) const FLAGS: OFlag = OFlag::O_PATH
    .union(OFlag::O_NOFOLLOW)
    .union(OFlag::O_CLOEXEC);

#[derive(Default)]
pub(super) struct Budget {
    started: Option<Instant>,
    visits: usize,
    bytes: usize,
}

enum Stop {
    Bound(&'static str),
    Io(io::Error),
}

impl From<io::Error> for Stop {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl Budget {
    fn check(&self) -> Result<(), Stop> {
        if self.started.is_some_and(|start| start.elapsed() >= TIME) {
            Err(Stop::Bound("two-second scan deadline"))
        } else {
            Ok(())
        }
    }

    fn visit(&mut self) -> Result<(), Stop> {
        self.check()?;
        if self.visits == MAX_VISITS {
            return Err(Stop::Bound("10,000-entry scan limit"));
        }
        self.visits += 1;
        Ok(())
    }
}

pub(super) fn definition() -> ToolDefinition {
    ToolDefinition {
        name: "search_files".into(),
        description: "Find a literal string in working-scope files with 1-based line numbers. Start with a specific file or directory; narrow the query or directory when results are partial.".into(),
        parameters: json!({
            "type":"object","additionalProperties":false,"required":["path","query"],
            "properties":{
                "path":{"type":"string","description":"Component-relative file or directory, or a listed dependency source path; prefer a narrow path."},
                "query":{"type":"string","minLength":1,"maxLength":MAX_QUERY,"description":"Single-line literal substring."},
                "file_pattern":{"type":"string","minLength":1,"maxLength":MAX_QUERY,"description":"Optional literal substring of the file path."}
            }
        }),
    }
}

pub(super) fn argument_error(obj: &Map<String, Value>) -> Option<String> {
    if obj
        .get("path")
        .and_then(Value::as_str)
        .is_some_and(|path| path.chars().any(char::is_control))
    {
        return Some("`path` must not contain control characters".into());
    }
    for key in ["query", "file_pattern"] {
        if key == "file_pattern" && !obj.contains_key(key) {
            continue;
        }
        if !obj.get(key).and_then(Value::as_str).is_some_and(|text| {
            !text.trim().is_empty()
                && text.len() <= MAX_QUERY
                && !text.chars().any(char::is_control)
        }) {
            return Some(format!(
                "`{key}` must be a nonblank single-line literal of at most {MAX_QUERY} bytes"
            ));
        }
    }
    if obj
        .keys()
        .any(|key| !matches!(key.as_str(), "path" | "query" | "file_pattern"))
    {
        return Some("use only `path`, `query`, and optional `file_pattern`".into());
    }
    None
}

pub(super) fn authorize(
    root: &Path,
    intent: &ToolIntent,
    obj: &Map<String, Value>,
    budget: &mut Budget,
    flat: bool,
) -> Result<ReadRecord, String> {
    budget.started.get_or_insert_with(Instant::now);
    let (resolved, path) =
        super::resolve_safe_read_path(root, &super::string_arg(obj, "path", false)?, true, flat)?;
    let relative = resolved
        .strip_prefix(root)
        .map_err(|error| error.to_string())?;
    observe(path, intent, obj, budget, &[], |scan, path| {
        scan.walk_scope(root, relative, path, flat)
    })
}

pub(super) fn in_node(
    node: &File,
    path: String,
    intent: &ToolIntent,
    obj: &Map<String, Value>,
    budget: &mut Budget,
    redactions: &[String],
    allowed: impl Fn(&str, &fs::Metadata) -> bool,
) -> Result<ReadRecord, String> {
    observe(path, intent, obj, budget, redactions, |scan, path| {
        scan.walk(node, path, 0, false, &allowed)
    })
}

fn observe(
    path: String,
    intent: &ToolIntent,
    obj: &Map<String, Value>,
    budget: &mut Budget,
    redactions: &[String],
    scan_scope: impl FnOnce(&mut Search<'_>, &str) -> Result<(), Stop>,
) -> Result<ReadRecord, String> {
    budget.started.get_or_insert_with(Instant::now);
    let mut scan = Search {
        budget,
        query: obj
            .get("query")
            .and_then(Value::as_str)
            .ok_or("missing search query")?,
        filter: obj.get("file_pattern").and_then(Value::as_str),
        redactions,
        matches: Vec::new(),
        skipped: 0,
    };
    let partial = match scan_scope(&mut scan, &path) {
        Ok(()) if scan.skipped == 0 => None,
        Ok(()) => Some("some entries were outside the searchable file scope"),
        Err(Stop::Bound(reason)) => Some(reason),
        Err(Stop::Io(error)) => {
            return Ok(ReadRecord {
                outcome: ReadOutcome::Failed,
                call_id: intent.id.clone(),
                tool: intent.name.clone(),
                path: path.clone(),
                content: format!(
                    "Cannot search `{path}`: {error}. Check the path with `list_files` or choose a narrower scope."
                ),
            });
        }
    };
    let mut content = match partial {
        Some(reason) => format!(
            "Partial search: {reason}; {} entries skipped. Do not assume complete coverage; narrow `path`, `query`, or `file_pattern`.\n",
            scan.skipped,
        ),
        None => format!(
            "Search complete for `{path}`: {} matching line(s).\n",
            scan.matches.len()
        ),
    };
    for matched in scan.matches {
        content.push_str(&matched);
    }
    Ok(ReadRecord {
        outcome: ReadOutcome::Inspection,
        call_id: intent.id.clone(),
        tool: intent.name.clone(),
        path,
        content,
    })
}

struct Search<'a> {
    budget: &'a mut Budget,
    query: &'a str,
    filter: Option<&'a str>,
    redactions: &'a [String],
    matches: Vec<String>,
    skipped: usize,
}

pub(super) fn descriptor_path(node: &File) -> PathBuf {
    PathBuf::from(format!("/proc/self/fd/{}", node.as_raw_fd()))
}

pub(super) fn child(parent: &File, name: &OsStr) -> io::Result<File> {
    openat(parent, Path::new(name), FLAGS, Mode::empty())
        .map(File::from)
        .map_err(Into::into)
}

pub(super) fn child_directory(parent: &File, name: &OsStr) -> io::Result<File> {
    openat(
        parent,
        Path::new(name),
        FLAGS | OFlag::O_DIRECTORY,
        Mode::empty(),
    )
    .map(File::from)
    .map_err(Into::into)
}

impl Search<'_> {
    fn walk_scope(
        &mut self,
        root: &Path,
        relative: &Path,
        path: &str,
        flat: bool,
    ) -> Result<(), Stop> {
        self.budget.check()?;
        let mut node = File::from(
            open(root, FLAGS | OFlag::O_DIRECTORY, Mode::empty()).map_err(io::Error::from)?,
        );
        let mut depth = 0;
        for name in relative.components() {
            self.budget.check()?;
            let next = child(&node, name.as_os_str())?;
            node = next;
            depth += 1;
        }
        self.walk(&node, path, depth, flat, &|_, _| true)
    }

    fn walk(
        &mut self,
        node: &File,
        path: &str,
        depth: usize,
        flat: bool,
        allowed: &impl Fn(&str, &fs::Metadata) -> bool,
    ) -> Result<(), Stop> {
        self.budget.check()?;
        let meta = node.metadata()?;
        if !allowed(path, &meta) {
            return Ok(());
        }
        if meta.is_dir() {
            if flat && depth != 0 {
                return Ok(());
            }
            if depth == MAX_DESTINATION_DEPTH {
                self.skipped += 1;
                return Ok(());
            }
            let mut names = Vec::new();
            let mut entries = fs::read_dir(descriptor_path(node))?;
            loop {
                self.budget.check()?;
                let Some(entry) = entries.next() else { break };
                self.budget.visit()?;
                let name = entry?.file_name();
                if let Some(name) = name.to_str()
                    && !EXCLUDED_READ_DIRS.contains(&name)
                    && !name.chars().any(char::is_control)
                {
                    names.push(name.to_owned());
                } else {
                    self.skipped += 1;
                }
            }
            names.sort_unstable();
            for name in names {
                self.budget.check()?;
                let opened = child(node, OsStr::new(&name))?;
                let relative = if path == "." {
                    name
                } else {
                    format!("{path}/{name}")
                };
                self.walk(&opened, &relative, depth + 1, flat, allowed)?;
            }
        } else if !meta.is_file() {
            self.skipped += 1;
        } else if self.filter.is_none_or(|filter| path.contains(filter)) {
            if meta.len() > MAX_CONTENT_BYTES as u64 {
                self.skipped += 1;
                return Ok(());
            }
            self.scan_file(node, path, meta.len() as usize)?;
        }
        Ok(())
    }

    fn scan_file(&mut self, node: &File, path: &str, len: usize) -> Result<(), Stop> {
        let available = MAX_BYTES - self.budget.bytes;
        if len >= available {
            return Err(Stop::Bound("8 MiB data scan limit"));
        }
        let bound = available.min(MAX_CONTENT_BYTES + 1);
        let mut file = File::open(descriptor_path(node))?.take(bound as u64);
        let mut bytes = Vec::new();
        let mut buffer = [0; 8192];
        loop {
            self.budget.check()?;
            let n = file.read(&mut buffer)?;
            if n == 0 {
                break;
            }
            self.budget.bytes += n;
            bytes.extend_from_slice(&buffer[..n]);
        }
        if bytes.len() == available {
            return Err(Stop::Bound("8 MiB data scan limit"));
        }
        if let Ok(text) = std::str::from_utf8(&bytes)
            && bytes.len() <= MAX_CONTENT_BYTES
            && !bytes.contains(&0)
        {
            let text = if self.redactions.is_empty() {
                Cow::Borrowed(text)
            } else {
                Cow::Owned(crate::presentation::redact(text, self.redactions))
            };
            for (index, line) in text.lines().enumerate() {
                self.budget.check()?;
                if let Some(index_in_line) = line.find(self.query) {
                    if self.matches.len() == MAX_MATCHES {
                        return Err(Stop::Bound("32-line result limit"));
                    }
                    let start = line[..index_in_line]
                        .char_indices()
                        .rev()
                        .nth(31)
                        .map_or(0, |(offset, _)| offset);
                    let snippet = line[start..]
                        .trim()
                        .chars()
                        .take(160)
                        .map(|ch| if ch.is_control() { ' ' } else { ch })
                        .collect::<String>();
                    self.matches
                        .push(format!("{path}:{}: {snippet}\n", index + 1));
                }
            }
        } else {
            self.skipped += 1;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn narrow_searches_share_entry_and_byte_bounds_in_one_turn() {
        let project = tempfile::tempdir().unwrap();
        fs::write(project.path().join("a.rs"), "needle").unwrap();
        fs::write(project.path().join("b.rs"), "needle").unwrap();
        let mut budget = Budget {
            visits: MAX_VISITS - 1,
            bytes: MAX_BYTES - 7,
            ..Budget::default()
        };
        let search = |path, budget: &mut Budget| {
            let intent = ToolIntent {
                id: "bounded".into(),
                provider_id: None,
                name: "search_files".into(),
                arguments: json!({"path":path, "query":"needle"}),
            };
            authorize(
                project.path(),
                &intent,
                intent.arguments.as_object().unwrap(),
                budget,
                false,
            )
            .unwrap()
            .content
        };
        assert!(search(".", &mut budget).contains("10,000-entry scan limit"));
        assert!(search("a.rs", &mut budget).contains("a.rs:1: needle"));
        assert!(search("b.rs", &mut budget).contains("8 MiB data scan limit"));
        budget.started = Some(Instant::now() - TIME);
        assert!(search("a.rs", &mut budget).contains("two-second scan deadline"));
    }
}
