use std::collections::{BTreeMap, BTreeSet};

use nix::sys::stat::{Mode, mkdirat};

use super::super::{
    FileState, MAX_GIT_OUTPUT, MAX_SCOPE_DEPTH, TaskContext, bounded_state, git, io, name,
    open_child, open_dir, open_relative, valid_mode, valid_oid, valid_relative,
};
use super::{Result, fail, reject, require_reconciliation};
use crate::file_io::FileAccess;
use std::{
    fs::{self, File},
    io::Write,
    os::fd::AsRawFd,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::Path,
};

// Sanity bounds for a shelved worktree tree: far above any real
// component (Kvist's largest is ~7 MiB across ~280 files), only
// stopping pathological trees.
pub(super) const FILE_LIMIT: u64 = 24 * 1024 * 1024;
const TREE_LIMIT: u64 = 256 * 1024 * 1024;
const ENTRY_LIMIT: usize = 65_536;
const BATCH_IDS: usize = 512;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct TreeEntry {
    pub(super) mode: u32,
    pub(super) oid: String,
    pub(super) size: u64,
}

pub(super) type Tree = BTreeMap<String, TreeEntry>;
pub(super) type Inventory = BTreeMap<String, FileState>;

impl TreeEntry {
    fn image(&self, bytes: &[u8]) -> FileState {
        FileState {
            digest: super::super::digest(bytes)[7..].to_owned(),
            mode: self.mode,
            size: self.size,
        }
    }
}

pub(super) fn valid_path(path: &str) -> bool {
    valid_relative(path, false)
        && path.split('/').count() <= MAX_SCOPE_DEPTH
        && !path
            .split('/')
            .any(|part| part.eq_ignore_ascii_case(".git"))
}

pub(super) fn entries(context: &TaskContext, revision: &str) -> Result<Tree> {
    reject(!valid_oid(revision), "invalid tree revision")?;
    let output = git(
        context,
        None,
        &["ls-tree", "-r", "-z", "-l", "--full-tree", revision],
        &[],
        MAX_GIT_OUTPUT,
    )?;
    let mut tree = Tree::new();
    let mut total = 0u64;
    reject(
        !output.is_empty() && output.last() != Some(&0),
        "unterminated Git tree entry",
    )?;
    for record in output
        .split(|byte| *byte == 0)
        .filter(|record| !record.is_empty())
    {
        let record = std::str::from_utf8(record)
            .map_err(|_| fail("committed projection paths must be UTF-8"))?;
        let (fields, path) = record
            .split_once('\t')
            .ok_or_else(|| fail("malformed Git tree entry"))?;
        let fields = fields.split_ascii_whitespace().collect::<Vec<_>>();
        let [mode, "blob", oid, size] = fields.as_slice() else {
            return Err(fail(format!("unsupported committed entry at {path:?}")));
        };
        let mode = u32::from_str_radix(mode, 8).map_err(|_| fail("invalid Git tree mode"))?;
        let size = size
            .parse::<u64>()
            .map_err(|_| fail("invalid Git blob size"))?;
        total = total.saturating_add(size).saturating_add(path.len() as u64);
        reject(
            !valid_path(path)
                || !valid_mode(mode)
                || !valid_oid(oid)
                || oid.len() != revision.len(),
            &format!("unsupported committed path, mode or object at {path:?}"),
        )?;
        reject(
            size > FILE_LIMIT || total > TREE_LIMIT || tree.len() >= ENTRY_LIMIT,
            "committed tree exceeds private projection bounds",
        )?;
        reject(
            tree.insert(
                path.to_owned(),
                TreeEntry {
                    mode,
                    oid: (*oid).to_owned(),
                    size,
                },
            )
            .is_some(),
            "duplicate committed path",
        )?;
    }
    validate_inventory(&tree)?;
    Ok(tree)
}

pub(super) fn validate_inventory(tree: &Tree) -> Result<()> {
    reject(
        tree.len() > ENTRY_LIMIT
            || tree
                .iter()
                .map(|(path, entry)| path.len() as u64 + entry.size)
                .sum::<u64>()
                > TREE_LIMIT,
        "candidate exceeds private projection bounds",
    )?;
    for path in tree.keys() {
        reject(
            path.match_indices('/')
                .any(|(i, _)| tree.contains_key(&path[..i])),
            "committed projection contains conflicting file and directory paths",
        )?;
    }
    Ok(())
}

pub(super) fn visit(
    context: &TaskContext,
    tree: &Tree,
    mut visitor: impl FnMut(&str, &TreeEntry, &[u8]) -> Result<()>,
) -> Result<()> {
    let mut entries = tree.iter().peekable();
    while entries.peek().is_some() {
        let mut batch = Vec::new();
        let mut size = 0;
        while let Some((_, entry)) = entries.peek() {
            if size + entry.size > FILE_LIMIT || batch.len() >= BATCH_IDS {
                break;
            }
            size += entry.size;
            batch.extend(entries.next());
        }
        let ids = batch
            .iter()
            .map(|(_, entry)| entry.oid.as_str())
            .collect::<BTreeSet<_>>();
        let blobs = super::super::inspection::read_blob_batch(context, ids, FILE_LIMIT, size)?;
        for (path, entry) in batch {
            let blob = blobs
                .get(entry.oid.as_str())
                .ok_or_else(|| fail("missing Git blob"))?;
            reject(blob.len() as u64 != entry.size, "Git blob size changed")?;
            visitor(path, entry, blob)?;
        }
    }
    Ok(())
}

pub(super) fn materialize(
    context: &TaskContext,
    checkout: &Path,
    tree: &Tree,
) -> Result<Inventory> {
    let root = open_dir(checkout)?;
    io(root.set_permissions(fs::Permissions::from_mode(0o700)))?;
    let mut images = Inventory::new();
    visit(context, tree, |path, entry, bytes| {
        let mut parts = path.split('/').peekable();
        let mut parent = io(root.try_clone())?;
        while let Some(part) = parts.next() {
            if parts.peek().is_none() {
                let mode = if entry.mode == 0o100755 { 0o700 } else { 0o600 };
                let mut file = File::from(
                    nix::fcntl::openat(
                        &parent,
                        part,
                        nix::fcntl::OFlag::O_WRONLY
                            | nix::fcntl::OFlag::O_CREAT
                            | nix::fcntl::OFlag::O_EXCL
                            | nix::fcntl::OFlag::O_NOFOLLOW
                            | nix::fcntl::OFlag::O_CLOEXEC,
                        Mode::from_bits_truncate(mode),
                    )
                    .map_err(|error| {
                        fail(format!(
                            "cannot materialize committed path {path:?}: {error}"
                        ))
                    })?,
                );
                io(file.write_all(bytes))?;
                io(file.set_permissions(fs::Permissions::from_mode(mode)))?;
                io(file.sync_all())?;
                io(parent.sync_all())?;
            } else {
                match mkdirat(&parent, part, Mode::S_IRWXU) {
                    Ok(()) => io(parent.sync_all())?,
                    Err(nix::errno::Errno::EEXIST) => {}
                    Err(error) => {
                        return Err(fail(format!("cannot create private directory: {error}")));
                    }
                }
                parent = open_child(&parent, part)?
                    .ok_or_else(|| fail("private projection directory disappeared"))?;
                reject(
                    !io(parent.metadata())?.is_dir(),
                    "private projection ancestor is not a directory",
                )?;
            }
        }
        images.insert(path.to_owned(), entry.image(bytes));
        Ok(())
    })?;
    Ok(images)
}

pub(super) fn from_objects(context: &TaskContext, tree: &Tree) -> Result<Inventory> {
    let mut images = Inventory::new();
    visit(context, tree, |path, entry, bytes| {
        images.insert(path.to_owned(), entry.image(bytes));
        Ok(())
    })?;
    Ok(images)
}

pub(super) fn capture(
    checkout: &Path,
    known: &Inventory,
    allowed: &BTreeSet<&str>,
) -> Result<Inventory> {
    struct Walk<'a> {
        known: &'a Inventory,
        allowed: &'a BTreeSet<&'a str>,
        count: usize,
        bytes: u64,
        owner: (u32, u32),
        images: Inventory,
    }
    impl Walk<'_> {
        fn require_mode(&self, file: &File, metadata: &fs::Metadata, mode: u32) -> Result<()> {
            let access = io(FileAccess::read(file, metadata))?;
            require_reconciliation(
                !access.is_owner_only(self.owner, mode),
                "private projection permissions differ from the supported owner-only mode",
            )
        }

        fn directory(&mut self, directory: &File, prefix: &str) -> Result<()> {
            self.require_mode(directory, &io(directory.metadata())?, 0o700)?;
            for entry in io(fs::read_dir(format!(
                "/proc/self/fd/{}",
                directory.as_raw_fd()
            )))? {
                let name = io(entry)?.file_name();
                let name = name
                    .to_str()
                    .ok_or_else(|| fail("non-UTF-8 projection path"))?;
                if prefix.is_empty() && name == ".git" {
                    continue;
                }
                let path = if prefix.is_empty() {
                    name.to_owned()
                } else {
                    format!("{prefix}/{name}")
                };
                self.count += 1;
                self.bytes += path.len() as u64;
                reject(
                    !valid_path(&path) || self.count > ENTRY_LIMIT || self.bytes > TREE_LIMIT,
                    "private projection inventory exceeds path or size bounds",
                )?;
                let mut file = open_child(directory, name)?
                    .ok_or_else(|| fail("private projection changed during inspection"))?;
                let metadata = io(file.metadata())?;
                if metadata.is_dir() {
                    self.directory(&file, &path)?;
                } else {
                    reject(
                        !self.known.contains_key(&path) && !self.allowed.contains(path.as_str()),
                        &format!("unowned file in private projection: {path:?}"),
                    )?;
                    let (state, _) = bounded_state(&mut file, FILE_LIMIT)?;
                    let mode = 0o600 | (state.mode & 0o100);
                    let after = io(file.metadata())?;
                    self.require_mode(&file, &after, mode)?;
                    reject(
                        super::super::stamp(&metadata) != super::super::stamp(&after),
                        "private projection permissions or content changed while being read",
                    )?;
                    self.bytes += state.size;
                    reject(
                        self.bytes > TREE_LIMIT,
                        "private projection exceeds byte bound",
                    )?;
                    self.images.insert(path, state);
                }
            }
            Ok(())
        }
    }
    let root = open_dir(checkout)?;
    let metadata = io(root.metadata())?;
    let mut walk = Walk {
        known,
        allowed,
        count: 0,
        bytes: 0,
        owner: (metadata.uid(), metadata.gid()),
        images: Inventory::new(),
    };
    walk.directory(&root, "")?;
    Ok(walk.images)
}

pub(super) fn image(checkout: &Path, path: &str, limit: u64) -> Result<(FileState, Vec<u8>)> {
    reject(!valid_path(path), "invalid private projection path")?;
    let path = Path::new(path);
    let mut file = open_child(
        &open_dir(&checkout.join(path.parent().unwrap_or(Path::new(""))))?,
        name(path)?,
    )?
    .ok_or_else(|| fail("expected private projection file is missing"))?;
    bounded_state(&mut file, limit)
}

pub(super) fn read_exact_marker(path: &Path, limit: u64) -> Result<String> {
    let parent = path
        .parent()
        .ok_or_else(|| fail("missing Git marker parent"))?;
    let mut file = open_relative(&open_dir(parent)?, name(path)?)?
        .ok_or_else(|| fail("Git worktree marker is missing"))?;
    let (_, bytes) = bounded_state(&mut file, limit)?;
    String::from_utf8(bytes).map_err(|_| fail("Git worktree marker must be UTF-8"))
}
