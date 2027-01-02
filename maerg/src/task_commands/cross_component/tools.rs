use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::os::fd::AsRawFd;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use nix::{
    fcntl::{OFlag, openat},
    sys::stat::Mode,
};
use sav::ToolDefinition;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::{MAX_REPAIR_FILE_BYTES, MAX_REPAIR_FILES, normalized_path, readable, validate_edit};
use crate::sandbox::{WorkspaceRepairScope, quality::FixEdit};

const PAGE_BYTES: usize = 8192;
const DIRECTORY_PAGE: usize = 100;
const DIRECTORY_LIMIT: usize = 8192;

pub(super) struct RepairWorkspace<'a> {
    project: &'a Path,
    manifests: BTreeSet<PathBuf>,
    edits: BTreeMap<PathBuf, (Option<String>, String)>,
}

impl<'a> RepairWorkspace<'a> {
    pub(super) fn new(project: &'a Path, scope: WorkspaceRepairScope) -> Self {
        Self {
            project,
            manifests: scope.manifests,
            edits: BTreeMap::new(),
        }
    }

    pub(super) fn scope(&self) -> Value {
        json!({"reads": "project inputs", "writes": "source files", "cargo_target_registration": self.manifests})
    }

    pub(super) fn edits(&self) -> Vec<FixEdit> {
        self.edits
            .iter()
            .map(|(path, (before, after))| FixEdit {
                relative_path: path.clone(),
                original_digest: before
                    .as_ref()
                    .map(|text| hex::encode(Sha256::digest(text))),
                contents: after.clone(),
            })
            .collect()
    }

    fn read_live(&self, path: &Path) -> io::Result<String> {
        let mut bytes = Vec::new();
        open_project_file(self.project, path)?
            .take(MAX_REPAIR_FILE_BYTES as u64 + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() > MAX_REPAIR_FILE_BYTES {
            return Err(io::Error::other("file exceeds the repair byte bound"));
        }
        String::from_utf8(bytes).map_err(io::Error::other)
    }

    fn list(&self, path: &Path, offset: usize) -> io::Result<Value> {
        let directory = crate::file_io::open_directory_no_links(&self.project.join(path))?;
        let mut entries = BTreeSet::new();
        for (index, entry) in
            fs::read_dir(format!("/proc/self/fd/{}", directory.as_raw_fd()))?.enumerate()
        {
            if index >= DIRECTORY_LIMIT {
                return Err(io::Error::other(
                    "directory exceeds the repair discovery bound",
                ));
            }
            let entry = entry?;
            let kind = entry.file_type()?;
            let child = path.join(entry.file_name());
            if child.to_str().is_none_or(|s| relative_path(s).is_err()) {
                continue;
            }
            if kind.is_file() || kind.is_dir() {
                entries.insert(if kind.is_dir() {
                    format!("{}/", child.display())
                } else {
                    child.display().to_string()
                });
            }
        }
        entries.extend(
            self.edits
                .keys()
                .filter(|child| child.parent() == Some(path))
                .map(|child| child.display().to_string()),
        );
        let next = offset.saturating_add(DIRECTORY_PAGE);
        Ok(json!({
            "entries": entries.iter().skip(offset).take(DIRECTORY_PAGE).collect::<Vec<_>>(),
            "next_offset": (next < entries.len()).then_some(next),
        }))
    }

    fn read(&self, path: &Path, offset: usize) -> io::Result<Value> {
        if let Some((_, staged)) = self.edits.get(path) {
            if !staged.is_char_boundary(offset) {
                return Err(io::Error::other(
                    "offset is not within the file on a UTF-8 boundary",
                ));
            }
            let end =
                staged.floor_char_boundary(offset.saturating_add(PAGE_BYTES).min(staged.len()));
            return Ok(json!({"path": path, "text": &staged[offset..end],
                "next_offset": (end < staged.len()).then_some(end)}));
        }
        let mut file = open_project_file(self.project, path)?;
        if offset as u64 > file.metadata()?.len() {
            return Err(io::Error::other("offset is outside the file"));
        }
        file.seek(SeekFrom::Start(offset as u64))?;
        let mut bytes = Vec::with_capacity(PAGE_BYTES + 4);
        file.take((PAGE_BYTES + 4) as u64).read_to_end(&mut bytes)?;
        let text = match std::str::from_utf8(&bytes) {
            Ok(text) => Some(text),
            Err(error) if error.valid_up_to() >= PAGE_BYTES => {
                std::str::from_utf8(&bytes[..error.valid_up_to()]).ok()
            }
            Err(_) => None,
        };
        Ok(if let Some(text) = text {
            let end = text.floor_char_boundary(PAGE_BYTES.min(text.len()));
            json!({"path": path, "text": &text[..end],
                "next_offset": (end < bytes.len()).then_some(offset + end)})
        } else {
            let end = PAGE_BYTES.min(bytes.len());
            json!({"path": path, "hex": hex::encode(&bytes[..end]),
                "next_offset": (end < bytes.len()).then_some(offset + end)})
        })
    }

    fn replace(&mut self, path: &Path, old: &str, new: &str) -> io::Result<Value> {
        let (before, current) = match self.edits.get(path) {
            Some((before, current)) => (before.clone(), current.clone()),
            None => {
                let original = self.read_live(path)?;
                (Some(original.clone()), original)
            }
        };
        if old.is_empty() || current.match_indices(old).take(2).count() != 1 {
            return Err(io::Error::other(
                "old text must occur exactly once in the current candidate",
            ));
        }
        let after = current.replacen(old, new, 1);
        if before.as_deref() == Some(after.as_str()) {
            self.edits.remove(path);
        } else {
            self.stage(path, before, after)?;
        }
        Ok(json!({"staged": path, "changed_files": self.edits.len()}))
    }

    fn create(&mut self, path: &Path, contents: String) -> io::Result<Value> {
        if self.edits.contains_key(path) {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "candidate already has this path",
            ));
        }
        let (directory, name) = project_parent(self.project, path)?;
        match nix::sys::stat::fstatat(&directory, name, nix::fcntl::AtFlags::AT_SYMLINK_NOFOLLOW) {
            Err(nix::errno::Errno::ENOENT) => (),
            Err(error) => return Err(error.into()),
            Ok(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "live path already exists",
                ));
            }
        }
        self.stage(path, None, contents)?;
        Ok(json!({"staged": path, "changed_files": self.edits.len()}))
    }

    fn stage(&mut self, path: &Path, before: Option<String>, after: String) -> io::Result<()> {
        validate_edit(
            self.project,
            &self.manifests,
            path,
            before.as_deref(),
            &after,
        )
        .map_err(io::Error::other)?;
        if self.edits.len() >= MAX_REPAIR_FILES && !self.edits.contains_key(path) {
            return Err(io::Error::other(
                "repair candidate exceeds its file count bound",
            ));
        }
        self.edits.insert(path.to_owned(), (before, after));
        Ok(())
    }

    pub(super) fn call(&mut self, name: &str, arguments: &Value) -> io::Result<Value> {
        let path = value_text(arguments, "path")?;
        let offset = || match arguments.get("offset") {
            None => Ok(0),
            Some(value) => value
                .as_u64()
                .and_then(|value| usize::try_from(value).ok())
                .ok_or_else(|| io::Error::other("offset must be a nonnegative integer")),
        };
        if name == "list_files" && path == "." {
            return self.list(Path::new(""), offset()?);
        }
        let path = relative_path(path)?;
        match name {
            "list_files" => self.list(path, offset()?),
            "read_file" => self.read(path, offset()?),
            "replace_text" => self.replace(
                path,
                value_text(arguments, "old")?,
                value_text(arguments, "new")?,
            ),
            "create_source_file" => {
                self.create(path, value_text(arguments, "contents")?.to_owned())
            }
            "discard_edit" => {
                if self.edits.remove(path).is_none() {
                    return Err(io::Error::other("no staged edit at this path"));
                }
                Ok(json!({"discarded": path, "changed_files": self.edits.len()}))
            }
            _ => Err(io::Error::other("unknown repair tool")),
        }
    }
}

fn project_parent<'a>(project: &Path, path: &'a Path) -> io::Result<(File, &'a std::ffi::OsStr)> {
    let path_error = || io::Error::other("expected a project file with a parent and name");
    Ok((
        crate::file_io::open_directory_no_links(
            &project.join(path.parent().ok_or_else(path_error)?),
        )?,
        path.file_name().ok_or_else(path_error)?,
    ))
}

pub(in crate::task_commands) fn open_project_file(project: &Path, path: &Path) -> io::Result<File> {
    let (directory, name) = project_parent(project, path)?;
    let file = File::from(openat(
        &directory,
        name,
        OFlag::O_RDONLY | OFlag::O_CLOEXEC | OFlag::O_NOFOLLOW | OFlag::O_NONBLOCK,
        Mode::empty(),
    )?);
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.nlink() != 1 {
        return Err(io::Error::other(
            "repair only reads regular, non-linked files",
        ));
    }
    Ok(file)
}

pub(super) fn value_text<'a>(arguments: &'a Value, key: &str) -> io::Result<&'a str> {
    arguments
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| io::Error::other(format!("missing or invalid `{key}`")))
}

fn relative_path(path: &str) -> io::Result<&Path> {
    if !normalized_path(path) || !readable(Path::new(path)) {
        return Err(io::Error::other(
            "expected a normalized, non-private project-relative path",
        ));
    }
    Ok(Path::new(path))
}

pub(super) fn definitions() -> Vec<ToolDefinition> {
    let path = json!({"type":"string","minLength":1,"maxLength":1024});
    let offset = json!({"type":"integer","minimum":0});
    let tool =
        |name: &str, description: &str, properties: Value, required: &[&str]| ToolDefinition {
            name: name.into(),
            description: description.into(),
            parameters: json!({"type":"object","properties":properties,
            "required":required,"additionalProperties":false}),
        };
    vec![
        tool(
            "list_files",
            "List project files and directories, including staged additions. Path '.' lists the project root. Follow next_offset for more entries.",
            json!({"path":path, "offset":offset}),
            &["path"],
        ),
        tool(
            "read_file",
            "Read a page from a project file, including staged edits. Binary pages use hex. Follow next_offset.",
            json!({"path":path,"offset":offset}),
            &["path"],
        ),
        tool(
            "replace_text",
            "Stage an exact edit to an existing file. Old text must match exactly once. Swap old/new to undo.",
            json!({"path":path,"old":{"type":"string"},"new":{"type":"string"}}),
            &["path", "old", "new"],
        ),
        tool(
            "create_source_file",
            "Stage a new source file in an existing project directory. The live path must not exist.",
            json!({"path":path, "contents":{"type":"string"}}),
            &["path", "contents"],
        ),
        tool(
            "discard_edit",
            "Discard a staged edit without changing the live workspace.",
            json!({"path":path}),
            &["path"],
        ),
        tool(
            "check",
            "Run the named available approved offline check against the staged candidate. Test uses the invocation's test selection.",
            json!({"stage":{"type":"string","enum":["format","lint","build","test"]}}),
            &["stage"],
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repair_cannot_escape_its_scope_through_paths_or_links() {
        let project = tempfile::tempdir().unwrap();
        let root = project.path();
        fs::create_dir(root.join("src")).unwrap();
        fs::create_dir(root.join(".github")).unwrap();
        fs::write(root.join(".github/example.yml"), "read this").unwrap();
        fs::create_dir(root.join("benchmarks")).unwrap();
        fs::write(root.join("benchmarks/fixture.json"), "data").unwrap();
        fs::write(root.join(".env"), "private").unwrap();
        fs::write(root.join("src/lib.rs"), "pub fn demo() {}").unwrap();
        fs::write(root.join("REQUIREMENTS.md"), "Keep this intent.").unwrap();
        std::os::unix::fs::symlink("../REQUIREMENTS.md", root.join("src/link.rs")).unwrap();
        let mut workspace = RepairWorkspace::new(root, WorkspaceRepairScope::default());
        for path in [
            "../REQUIREMENTS.md",
            "src/link.rs",
            ".kvist/approval.json",
            ".env",
        ] {
            assert!(workspace.call("read_file", &json!({"path":path})).is_err());
        }
        for (path, contents) in [
            (".github/example.yml", "read this"),
            ("REQUIREMENTS.md", "Keep this intent."),
            ("benchmarks/fixture.json", "data"),
        ] {
            assert_eq!(
                workspace.call("read_file", &json!({"path":path})).unwrap()["text"],
                contents
            );
            assert!(
                workspace
                    .call(
                        "replace_text",
                        &json!({"path":path, "old":contents, "new":"changed"})
                    )
                    .is_err()
            );
        }
        assert!(
            workspace
                .call(
                    "replace_text",
                    &json!({
                        "path":"REQUIREMENTS.md","old":"Keep this intent.","new":"Changed"
                    })
                )
                .is_err()
        );
        assert!(workspace.edits().is_empty());
        for path in ["src/link.rs", "benchmarks/new.json", ".kvist/state.py"] {
            assert!(
                workspace
                    .call(
                        "create_source_file",
                        &json!({"path":path,"contents":"data"})
                    )
                    .is_err()
            );
        }
        let path = "benchmarks/measure.py";
        workspace
            .call(
                "create_source_file",
                &json!({"path":path,"contents":"def measure(): pass"}),
            )
            .unwrap();
        assert_eq!(
            workspace
                .call("list_files", &json!({"path":"benchmarks"}))
                .unwrap()["entries"][1],
            path
        );
        assert!(!root.join(path).exists());
        assert!(workspace.edits()[0].original_digest.is_none());
        workspace
            .call("discard_edit", &json!({"path":path}))
            .unwrap();
        assert!(workspace.edits().is_empty());
    }
}
