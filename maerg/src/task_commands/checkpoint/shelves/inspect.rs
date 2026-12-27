//! Human inspection, exposure, and discard of parked task shelves.
//!
//! A shelf is a private, authenticated snapshot of verified but
//! unpublished work. Inspecting it must never require the decision
//! machinery or a live capture: `list`, `show`, and `diff` are
//! read-only and authenticate only the receipt they read.
//! `expose` writes the saved tree's changes into the host working
//! tree as ordinary uncommitted edits, so the user can review them
//! with `git diff` and decide what to keep; it never commits and
//! never touches the queue. `discard` removes the shelf's private
//! checkout and receipt through the existing discard path, under
//! the component operation lock, and leaves the queue alone.

use std::fs;
use std::io::Read;
use std::path::Path;

use super::*;

/// Per-file host state for a shelf: whether the host file already
/// matches the saved content, and whether it is dirty relative to
/// HEAD.
#[derive(Debug, Clone, Serialize)]
pub(in crate::task_commands) struct ShelfFileState {
    pub path: String,
    pub host_matches_saved: bool,
    pub host_dirty: bool,
}

impl Store<'_> {
    /// Writes every changed path of the shelf's saved tree into the
    /// host working tree as uncommitted edits, leaving the shelf
    /// itself intact. Refuses to overwrite a host path that is
    /// already dirty and does not match the saved content, so a
    /// concurrent human edit is never clobbered. Returns the paths
    /// written, sorted.
    pub(in crate::task_commands) fn expose(&mut self) -> Result<Vec<String>> {
        self.lock()?;
        let record = self
            .read_for_human()?
            .ok_or_else(|| fail("no shelf to expose"))?;
        // A human exposure surfaces a *parked* snapshot, so the
        // binding's identity (project, git dir, component, item)
        // must match, but the definition/policy may have moved on
        // since the shelf was parked: the receipt is authenticated
        // and the saved tree is immutable. Requiring the current
        // definition would make every stale-but-valid shelf
        // unexposable, which is exactly when a human needs it.
        reject(
            record.binding.project != self.binding.project
                || record.binding.git_dir != self.binding.git_dir
                || record.binding.component != self.binding.component
                || record.binding.item != self.binding.item,
            "shelf belongs to a different project, component, or item",
        )?;
        let Some(saved) = &record.saved else {
            return Err(fail("shelf has no saved tree to expose"));
        };
        let base = tree::entries(self.context, &record.binding.base)?;
        let pinned = tree::entries(self.context, &saved.tree)?;
        let mut written = Vec::new();
        for path in base
            .keys()
            .chain(pinned.keys().filter(|p| !base.contains_key(*p)))
        {
            if base.get(path) == pinned.get(path) {
                continue;
            }
            let host_path = self.context.project_dir.join(path);
            match pinned.get(path) {
                Some(entry) => {
                    let bytes = git(
                        self.context,
                        None,
                        &["cat-file", "blob", &entry.oid],
                        &[],
                        MAX_SCOPE_FILE_BYTES,
                    )?;
                    if let Some(metadata) = path_metadata(&host_path)?
                        && metadata.is_file()
                    {
                        let current = read_host_bytes(&host_path)?;
                        if current != bytes
                            && is_dirty(self.context, path)?
                            && digest(&current) != digest(&bytes)
                        {
                            return Err(fail(format!(
                                "host file `{path}` is dirty and does not match the saved shelf content; resolve it before exposing"
                            )));
                        }
                    }
                    let parent = host_path
                        .parent()
                        .ok_or_else(|| fail(format!("invalid host path `{path}`")))?;
                    if path_metadata(parent)?.is_none() {
                        fs::create_dir_all(parent).map_err(|error| {
                            fail(format!(
                                "cannot create host directory for `{path}`: {error}"
                            ))
                        })?;
                    }
                    write_host_bytes(&host_path, &bytes)?;
                    written.push(path.clone());
                }
                None => {
                    if path_metadata(&host_path)?.is_some() {
                        reject(
                            is_dirty(self.context, path)?,
                            &format!(
                                "host file `{path}` is dirty; resolve it before exposing a deletion"
                            ),
                        )?;
                        fs::remove_file(&host_path).map_err(|error| {
                            fail(format!("cannot expose deletion of `{path}`: {error}"))
                        })?;
                        written.push(path.clone());
                    }
                }
            }
        }
        written.sort();
        Ok(written)
    }
}

fn read_host_bytes(path: &Path) -> Result<Vec<u8>> {
    let file = fs::File::open(path).map_err(|error| {
        fail(format!(
            "cannot read host file `{}`: {error}",
            path.display()
        ))
    })?;
    let mut bytes = Vec::new();
    (&file)
        .take(MAX_SCOPE_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| {
            fail(format!(
                "cannot read host file `{}`: {error}",
                path.display()
            ))
        })?;
    reject(
        bytes.len() as u64 > MAX_SCOPE_FILE_BYTES,
        &format!("host file `{}` exceeds the exposure bound", path.display()),
    )?;
    Ok(bytes)
}

fn write_host_bytes(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o644)
        .open(path)
        .map_err(|error| {
            fail(format!(
                "cannot write host file `{}`: {error}",
                path.display()
            ))
        })?;
    file.write_all(bytes).map_err(|error| {
        fail(format!(
            "cannot write host file `{}`: {error}",
            path.display()
        ))
    })?;
    file.sync_all().map_err(|error| {
        fail(format!(
            "cannot sync host file `{}`: {error}",
            path.display()
        ))
    })?;
    Ok(())
}

/// Whether the host path differs from its committed (HEAD) state.
fn is_dirty(context: &TaskContext, path: &str) -> Result<bool> {
    Ok(!git_text(context, None, &["diff", "--quiet", "HEAD", "--", path]).is_ok())
}

/// Builds the store for one item from the authenticated execution
/// approval: the policy digest and secret a shelf was bound to, and
/// the current queue definition. The component operation lock is
/// acquired by the caller and held for the whole operation.
pub(in crate::task_commands) fn store_for_item<'a>(
    context: &'a TaskContext,
    approval: &crate::task_commands::ExecutionApproval,
    secret: &'a [u8],
    lock: &'a crate::task_commands::TaskLock,
    item: &str,
) -> Result<Store<'a>> {
    reject(!valid_task_id(item), "invalid shelf item identity")?;
    let target = Target::attached(context)?;
    let definition = crate::task_commands::continuous::definition_digest(
        &crate::task_commands::read_queue(&context.component_dir)?,
    )?;
    Store::at_target(
        context,
        Some(lock),
        secret,
        (item, &definition, &approval.approval_digest),
        &target,
        0,
    )
}

/// Exposes one shelf's saved changes into the host working tree.
/// See `Store::expose`; kept here so callers never name the
/// private store type.
pub(in crate::task_commands) fn expose_shelf(
    context: &TaskContext,
    approval: &crate::task_commands::ExecutionApproval,
    secret: &[u8],
    lock: &crate::task_commands::TaskLock,
    item: &str,
) -> Result<Vec<String>> {
    let mut store = store_for_item(context, approval, secret, lock, item)?;
    store.expose()
}

/// Discards one shelf by item: removes its private checkout and
/// receipt under the component operation lock, leaving the queue
/// and host files untouched. Returns the item discarded.
pub(in crate::task_commands) fn discard_shelf(
    context: &TaskContext,
    approval: &crate::task_commands::ExecutionApproval,
    secret: &[u8],
    lock: &crate::task_commands::TaskLock,
    item: &str,
) -> Result<String> {
    let store = store_for_item(context, approval, secret, lock, item)?;
    let record = store.discover()?;
    store.discard(record.as_ref(), &[])?;
    Ok(item.to_owned())
}

/// The full `show` view for one shelf: its summary plus per-file
/// host state. Kept here so callers never name the private
/// receipt record type.
pub(in crate::task_commands) fn show_shelf(
    context: &TaskContext,
    secret: &[u8],
    item: &str,
) -> Result<(ShelfSummary, Vec<ShelfFileState>)> {
    let record = super::find_record(context, secret, item)?;
    let changed = super::changed_paths_for(context, &record).unwrap_or_default();
    let summary = ShelfSummary::from_record(&record, changed);
    let states = file_states(context, &record)?;
    Ok((summary, states))
}

/// Per-file host state for a shelf, for `show`.
pub(in crate::task_commands) fn file_states(
    context: &TaskContext,
    record: &Record,
) -> Result<Vec<ShelfFileState>> {
    let Some(saved) = &record.saved else {
        return Ok(Vec::new());
    };
    let base = tree::entries(context, &record.binding.base)?;
    let pinned = tree::entries(context, &saved.tree)?;
    let mut states = Vec::new();
    for path in base
        .keys()
        .chain(pinned.keys().filter(|p| !base.contains_key(*p)))
    {
        if base.get(path) == pinned.get(path) {
            continue;
        }
        let host_path = context.project_dir.join(path);
        let host_matches_saved = match (pinned.get(path), path_metadata(&host_path)?) {
            (Some(entry), Some(metadata)) if metadata.is_file() => {
                let Ok(bytes) = git(
                    context,
                    None,
                    &["cat-file", "blob", &entry.oid],
                    &[],
                    MAX_SCOPE_FILE_BYTES,
                ) else {
                    return Ok(states);
                };
                read_host_bytes(&host_path)
                    .map(|current| current == bytes)
                    .unwrap_or(false)
            }
            (None, None) => true,
            _ => false,
        };
        states.push(ShelfFileState {
            path: path.clone(),
            host_matches_saved,
            host_dirty: is_dirty(context, path).unwrap_or(false),
        });
    }
    states.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(states)
}
