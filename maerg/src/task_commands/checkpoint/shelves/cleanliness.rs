use std::{fmt::Write, path::Path};

use super::{MAX_GIT_OUTPUT, Result, TaskContext, fail, git, head_branch, tree};
use crate::KvistError;

pub(in crate::task_commands) fn require_clean_checkout(context: &TaskContext) -> Result<()> {
    inspect(context).map_err(|error| match error {
        KvistError::TaskCheckoutDirty { .. } => error,
        other => KvistError::TaskCheckoutDirty {
            reason: format!("could not verify cleanliness: {other}"),
        },
    })
}

fn inspect(context: &TaskContext) -> Result<()> {
    let anchor = head_branch(context)?;
    let staged = git(
        context,
        None,
        &[
            "diff-index",
            "--cached",
            "--name-only",
            "--no-renames",
            "--ignore-submodules=none",
            "-z",
            &anchor.0,
            "--",
        ],
        &[],
        MAX_GIT_OUTPUT,
    )?;
    let untracked = git(
        context,
        None,
        &["ls-files", "--others", "--exclude-standard", "-z"],
        &[],
        MAX_GIT_OUTPUT,
    )?;
    let mut changes = Changes::default();
    changes.add_git_paths_filtered(&staged, "staged")?;
    changes.add_git_paths_filtered(&untracked, "untracked")?;
    changes.require_empty()?;

    let entries = tree::entries(context, &anchor.0)?;
    let committed = tree::from_objects(context, &entries)?;
    let directory = super::open_dir(&context.project_dir)?;
    let mut changes = Changes::default();
    for (path, expected) in &committed {
        let Some(mut file) = super::open_relative(&directory, path)
            .map_err(|error| fail(format!("cannot inspect tracked path {path:?}: {error}")))?
        else {
            changes.add(path, "deleted");
            continue;
        };
        let (actual, _) = super::bounded_state(&mut file, tree::FILE_LIMIT)
            .map_err(|error| fail(format!("cannot inspect tracked path {path:?}: {error}")))?;
        if actual != *expected && !(actual.mode == expected.mode && component_queue(path, &entries))
        {
            changes.add(path, "modified");
        }
    }
    changes.require_empty()?;
    if head_branch(context)? != anchor {
        return Err(fail("the publishing target changed during inspection"));
    }
    Ok(())
}

fn component_queue(path: &str, entries: &tree::Tree) -> bool {
    let path = Path::new(path);
    path.file_name().is_some_and(|name| name == "TODOS.yaml")
        && ["REQUIREMENTS.md", "CONTRACT.md", "DESIGN.md"]
            .into_iter()
            .all(|name| {
                path.with_file_name(name)
                    .to_str()
                    .is_some_and(|sibling| entries.contains_key(sibling))
            })
}

/// Whether a repository-relative path is Kvist's own runtime
/// state rather than publishing content: anything under a
/// `.kvist/` directory at any depth (the project-level
/// `.kvist/` and each component's own `.kvist/`).
fn is_kvist_runtime_state(path: &str) -> bool {
    Path::new(path)
        .components()
        .any(|part| part.as_os_str() == ".kvist")
}

#[derive(Default)]
struct Changes {
    listing: String,
    count: usize,
}

impl Changes {
    const DISPLAY_LIMIT: usize = 12;

    fn add(&mut self, path: &str, state: &str) {
        if self.count < Self::DISPLAY_LIMIT {
            if self.count != 0 {
                self.listing.push_str(", ");
            }
            let _ = write!(self.listing, "{path:?} ({state})");
        }
        self.count += 1;
    }

    fn add_git_paths_filtered(&mut self, bytes: &[u8], state: &str) -> Result<()> {
        if bytes.is_empty() {
            return Ok(());
        }
        let paths = std::str::from_utf8(bytes)
            .ok()
            .and_then(|paths| paths.strip_suffix('\0'))
            .ok_or_else(|| fail("Git returned a non-UTF-8 or incomplete path list"))?;
        for path in paths.split('\0') {
            // Kvist's own runtime state under `.kvist/` (attempt
            // journals, the durable verification cache, logs,
            // ledgers) is written by every task run and is never
            // part of the publishing checkout. Counting it as dirt
            // makes detached dispatch fail after the first
            // verification of any task.
            if is_kvist_runtime_state(path) {
                continue;
            }
            self.add(path, state);
        }
        Ok(())
    }

    fn require_empty(self) -> Result<()> {
        if self.count == 0 {
            return Ok(());
        }
        let mut reason = self.listing;
        if self.count > Self::DISPLAY_LIMIT {
            let _ = write!(reason, ", and {} more", self.count - Self::DISPLAY_LIMIT);
        }
        Err(KvistError::TaskCheckoutDirty { reason })
    }
}
