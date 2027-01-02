use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use super::{
    Entries, MAX_SCOPE_FILE_BYTES, MAX_SCOPE_TOTAL_BYTES, Snapshot, TaskContext, capture,
    digest_entries, entries, fail, git, head_branch, matches_blob,
};
use crate::Result;

#[derive(Debug, PartialEq, Eq, Serialize)]
pub(crate) struct DirtyPath {
    pub(crate) path: String,
    pub(crate) staged: bool,
    pub(crate) worktree: bool,
}

pub(in crate::task_commands) fn inspect_changes(context: &TaskContext) -> Result<Vec<DirtyPath>> {
    Ok(inspect_scope(context)?.changes)
}

pub(in crate::task_commands) struct ScopeInspection {
    pub(in crate::task_commands) scope: Snapshot,
    pub(in crate::task_commands) index_digest: String,
    pub(in crate::task_commands) anchor: (String, String),
    pub(in crate::task_commands) changes: Vec<DirtyPath>,
}

pub(in crate::task_commands) fn inspect_scope(context: &TaskContext) -> Result<ScopeInspection> {
    let (head, branch) = head_branch(context)?;
    let worktree = capture(context)?;
    let tree = entries(context, &worktree, Some(&head), None)?;
    let index = entries(context, &worktree, None, None)?;
    let blobs = read_blobs(context, &worktree, &index)?;
    let paths = tree
        .keys()
        .chain(index.keys())
        .chain(worktree.entries.keys())
        .collect::<BTreeSet<_>>();
    let mut changes = Vec::new();
    for path in paths {
        let staged = tree.get(path) != index.get(path);
        let modified = match (index.get(path), worktree.entries.get(path)) {
            (Some(entry), Some(state)) if entry.mode == state.mode => !matches_blob(
                state,
                blobs
                    .get(entry.oid.as_str())
                    .ok_or_else(|| fail("missing checkpoint blob data"))?,
            ),
            (None, None) => false,
            _ => true,
        };
        if staged || modified {
            changes.push(DirtyPath {
                path: worktree.repo_path(path),
                staged,
                worktree: modified,
            });
        }
    }
    let anchor = (head, branch);
    if head_branch(context)? != anchor
        || entries(context, &worktree, None, None)? != index
        || capture(context)? != worktree
    {
        return Err(fail(
            "checkpoint inputs changed during inspection; refresh status",
        ));
    }
    Ok(ScopeInspection {
        scope: worktree,
        index_digest: digest_entries(&index)?,
        anchor,
        changes,
    })
}

pub(super) fn read_blobs<'a>(
    context: &TaskContext,
    worktree: &super::Snapshot,
    index: &'a Entries,
) -> Result<BTreeMap<&'a str, Vec<u8>>> {
    let ids = worktree
        .entries
        .iter()
        .filter_map(|(path, state)| {
            let entry = index.get(path)?;
            (entry.mode == state.mode).then_some(entry.oid.as_str())
        })
        .collect::<BTreeSet<_>>();
    read_blob_batch(context, ids, MAX_SCOPE_FILE_BYTES, MAX_SCOPE_TOTAL_BYTES)
}

pub(in crate::task_commands) fn read_blob_batch<'a>(
    context: &TaskContext,
    ids: BTreeSet<&'a str>,
    file_limit: u64,
    total_limit: u64,
) -> Result<BTreeMap<&'a str, Vec<u8>>> {
    if ids.is_empty() {
        return Ok(BTreeMap::new());
    }
    let mut input = String::new();
    for id in &ids {
        input.push_str(id);
        input.push('\n');
    }
    let output = git(
        context,
        None,
        &["cat-file", "--batch"],
        input.as_bytes(),
        total_limit + (ids.len() as u64) * 128,
    )?;
    let invalid = || fail("malformed or missing checkpoint blob data");
    let mut position = 0;
    let mut total = 0;
    let mut blobs = BTreeMap::new();
    for id in ids {
        let header_len = output[position..]
            .iter()
            .position(|byte| *byte == b'\n')
            .ok_or_else(invalid)?;
        let header =
            std::str::from_utf8(&output[position..position + header_len]).map_err(|_| invalid())?;
        let size = header
            .strip_prefix(id)
            .and_then(|header| header.strip_prefix(" blob "))
            .and_then(|size| size.parse::<usize>().ok())
            .ok_or_else(invalid)?;
        total += size.min(file_limit as usize + 1);
        if size as u64 > file_limit || total as u64 > total_limit {
            return Err(fail("tracked checkpoint content exceeds its byte limit"));
        }
        let start = position + header_len + 1;
        let end = start + size;
        if output.get(end) != Some(&b'\n') {
            return Err(invalid());
        }
        blobs.insert(id, output[start..end].to_vec());
        position = end + 1;
    }
    if position != output.len() {
        return Err(invalid());
    }
    Ok(blobs)
}
