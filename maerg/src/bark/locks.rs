//! Task-lock inspection for the workspace shell.
//!
//! Kvist records one lock file per (project, component) pair under the
//! user-state directory while a task executes. This module scans those files,
//! treats their contents as untrusted bounded input, and classifies each lock
//! as live or stale by process liveness so the shell never presents a leftover
//! lock as active work.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Maximum bytes read from one lock file; larger files are treated as
/// malformed and reported as stale.
const MAX_LOCK_BYTES: u64 = 4096;

/// One parsed task-lock record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LockEntry {
    /// Absolute path of the lock file.
    pub path: PathBuf,
    /// Task ID recorded in the lock, when parseable.
    pub task_id: Option<String>,
    /// Owning process ID, when parseable.
    pub pid: Option<u32>,
    /// Whether the owning process currently exists.
    pub live: bool,
    /// Age of the lock file in seconds, when the mtime is readable.
    pub age_secs: Option<i64>,
}

/// The user-state base directory (`$XDG_STATE_HOME` or `~/.local/state`).
pub(crate) fn user_state_base() -> Option<PathBuf> {
    std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local").join("state")))
}

/// The task-lock directory under the user-state base, when it exists.
fn lock_directory() -> Option<PathBuf> {
    let dir = user_state_base()?.join("kvist").join("task-locks-v1");
    dir.is_dir().then_some(dir)
}

/// Scans the user-state task-lock directory.
///
/// Never fails: an absent or unreadable directory yields an empty list.
/// Non-lock entries (temporary files, directories) are ignored.
pub fn scan() -> Vec<LockEntry> {
    match lock_directory() {
        Some(dir) => scan_dir(&dir),
        None => Vec::new(),
    }
}

/// Scans one task-lock directory. Never fails: an absent or unreadable
/// directory yields an empty list; non-lock entries are ignored.
pub fn scan_dir(dir: &Path) -> Vec<LockEntry> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };

    let mut locks = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("lock") {
            continue;
        }
        locks.push(parse_lock(&path));
    }
    locks.sort_by(|a, b| a.path.cmp(&b.path));
    locks
}

/// Parses one lock file into a [`LockEntry`], bounding the read.
fn parse_lock(path: &Path) -> LockEntry {
    let metadata = fs::metadata(path);
    let age_secs = metadata
        .as_ref()
        .ok()
        .and_then(|meta| meta.modified().ok())
        .and_then(|modified| {
            SystemTime::now()
                .duration_since(modified)
                .ok()
                .map(|age| age.as_secs() as i64)
        });

    let mut task_id = None;
    let mut pid = None;
    let mut malformed = false;

    if let Ok(meta) = &metadata
        && meta.len() > MAX_LOCK_BYTES
    {
        malformed = true;
    }
    if !malformed {
        if let Ok(contents) = fs::read_to_string(path) {
            for line in contents.lines() {
                if let Some(value) = line.strip_prefix("task_id: ") {
                    task_id = Some(value.trim_matches('"').to_owned());
                } else if let Some(value) = line.strip_prefix("pid: ") {
                    pid = value.trim().parse::<u32>().ok();
                }
            }
            if pid.is_none() {
                malformed = true;
            }
        } else {
            malformed = true;
        }
    }

    let live = if malformed {
        false
    } else {
        crate::task_commands::lock_owner_appears_live(&fs::read_to_string(path).unwrap_or_default())
    };

    LockEntry {
        path: path.to_path_buf(),
        task_id,
        pid,
        live,
        age_secs,
    }
}

/// Removes stale (non-live) lock files from the user-state directory,
/// returning the removed paths.
///
/// Live locks are never touched. Removal failures are skipped, not fatal.
pub fn clean_stale() -> Vec<PathBuf> {
    match lock_directory() {
        Some(dir) => clean_stale_dir(&dir),
        None => Vec::new(),
    }
}

/// Removes stale (non-live) lock files from one directory, returning the
/// removed paths. Live locks are never touched; removal failures are
/// skipped, not fatal.
///
/// Each stale lock is removed through the quarantine-and-revalidate path in
/// [`crate::task_commands::TaskLock::remove_stale_lock_for_clean`], which
/// re-checks the lock's liveness after it has been quarantined. This closes
/// the TOCTOU window between the scan that classified the lock as stale and
/// the removal: if a new task replaced the lock with a live one in the
/// meantime, the quarantine is restored and the removal is refused.
pub fn clean_stale_dir(dir: &Path) -> Vec<PathBuf> {
    let mut removed = Vec::new();
    for entry in scan_dir(dir) {
        if entry.live {
            continue;
        }
        if let Ok(true) = crate::task_commands::TaskLock::remove_stale_lock_for_clean(&entry.path) {
            removed.push(entry.path);
        }
    }
    // A task that crashes between creating its atomic temporary file and
    // persisting it leaves a `.tmpXXXX`/quarantine residue behind that
    // `scan_dir` (which only classifies `.lock` files) never sweeps. Clean that
    // residue too, so the lock directory stays tidy and a leftover temp file is
    // never mistaken for live lock state. Each residue is removed through the
    // quarantine-and-revalidate path in
    // [`crate::task_commands::TaskLock::remove_stale_residue_for_clean`], which
    // refuses removal if the residue became a live lock while quarantined.
    removed.extend(clean_residue_dir(dir));
    removed.sort();
    removed
}

/// Removes stale non-lock residue (atomic temporary files and quarantine
/// leftovers) from one lock directory, returning the removed paths.
///
/// A live task's own temporary file is never touched: each candidate is
/// quarantined and revalidated before removal, and a candidate that is a real
/// `.lock` file (the lock path's concern), a directory, or a symlink is
/// skipped. Removal failures are skipped, not fatal.
pub fn clean_residue_dir(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut removed = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if let Ok(true) = crate::task_commands::TaskLock::remove_stale_residue_for_clean(&path) {
            removed.push(path);
        }
    }
    removed.sort();
    removed
}

/// Formats a human-readable age from whole seconds.
pub fn format_age(age_secs: Option<i64>) -> String {
    let Some(secs) = age_secs else {
        return "unknown".to_owned();
    };
    if secs < 60 {
        format!("{secs}s")
    } else if secs < 3600 {
        format!("{}m", secs / 60)
    } else if secs < 86_400 {
        format!("{}h", secs / 3600)
    } else {
        format!("{}d", secs / 86_400)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_lock(dir: &Path, name: &str, contents: &str) -> PathBuf {
        let path = dir.join(name);
        fs::write(&path, contents).unwrap();
        path
    }

    fn lock_dir_in(dir: &Path) -> PathBuf {
        let lock_dir = dir.join("kvist").join("task-locks-v1");
        fs::create_dir_all(&lock_dir).unwrap();
        lock_dir
    }

    #[test]
    fn scan_dir_ignores_missing_directory() {
        let dir = tempfile::tempdir().unwrap();
        assert!(scan_dir(&dir.path().join("absent")).is_empty());
    }

    #[test]
    fn scan_dir_classifies_live_and_stale_locks() {
        let dir = tempfile::tempdir().unwrap();
        let lock_dir = lock_dir_in(dir.path());

        let live = write_lock(
            &lock_dir,
            "live.lock",
            &format!(
                "schema_version: 1\nstarted_at: 2026-09-13T12:00:00Z\ntask_id: \"t1\"\npid: {}\nnonce: aa\n",
                std::process::id()
            ),
        );
        let stale = write_lock(
            &lock_dir,
            "stale.lock",
            "schema_version: 1\nstarted_at: 2026-09-01T12:00:00Z\ntask_id: \"t2\"\npid: 999999\nnonce: bb\n",
        );
        // Non-lock entries must be ignored.
        fs::write(lock_dir.join("scratch.tmp"), "x").unwrap();

        let locks = scan_dir(&lock_dir);

        assert_eq!(locks.len(), 2);
        assert!(
            locks
                .iter()
                .any(|l| l.path == live && l.live && l.task_id.as_deref() == Some("t1"))
        );
        assert!(
            locks
                .iter()
                .any(|l| l.path == stale && !l.live && l.pid == Some(999999))
        );
    }

    #[test]
    fn clean_stale_dir_removes_only_stale_locks() {
        let dir = tempfile::tempdir().unwrap();
        let lock_dir = lock_dir_in(dir.path());

        let live = write_lock(
            &lock_dir,
            "live.lock",
            &format!(
                "schema_version: 1\ntask_id: \"t1\"\npid: {}\nnonce: aa\n",
                std::process::id()
            ),
        );
        let stale = write_lock(
            &lock_dir,
            "stale.lock",
            "schema_version: 1\ntask_id: \"t2\"\npid: 999999\nnonce: bb\n",
        );
        // A crashed task's atomic temp residue must also be swept.
        let residue = write_lock(&lock_dir, ".tmpResidue", "partial lock write\n");

        let removed = clean_stale_dir(&lock_dir);

        assert!(removed.contains(&stale), "stale lock removed: {removed:?}");
        assert!(
            removed.contains(&residue),
            "crashed-task temp residue swept: {removed:?}"
        );
        assert!(live.exists(), "live lock never touched");
        assert!(!residue.exists(), "residue removed");
    }

    #[test]
    fn clean_residue_dir_sweeps_temp_and_quarantine_leftovers() {
        let dir = tempfile::tempdir().unwrap();
        let lock_dir = lock_dir_in(dir.path());

        // Atomic temp residue and a quarantine leftover from a crashed task.
        let tmp = write_lock(&lock_dir, ".tmpAbandoned", "partial\n");
        let quarantine = write_lock(
            &lock_dir,
            ".x.lock.clean-quarantine-abc123",
            "schema_version: 1\nstarted_at: 2026-09-01T00:00:00Z\ntask_id: \"t\"\npid: 999999\nnonce: zz\n",
        );
        // A live lock is the lock path's concern and must be skipped by residue clean.
        let live = write_lock(
            &lock_dir,
            "live.lock",
            &format!(
                "schema_version: 1\ntask_id: \"t1\"\npid: {}\nnonce: aa\n",
                std::process::id()
            ),
        );

        let removed = clean_residue_dir(&lock_dir);

        assert!(removed.contains(&tmp), "temp residue swept: {removed:?}");
        assert!(
            removed.contains(&quarantine),
            "quarantine leftover swept: {removed:?}"
        );
        assert!(live.exists(), "live lock skipped by residue clean");
        assert!(
            !removed.contains(&live),
            "live lock never in residue removal: {removed:?}"
        );
    }

    #[test]
    fn clean_residue_dir_skips_directories_and_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let lock_dir = lock_dir_in(dir.path());

        let sub = lock_dir.join("subdir");
        fs::create_dir_all(&sub).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&sub, lock_dir.join("link.tmp")).unwrap();

        let removed = clean_residue_dir(&lock_dir);

        assert!(
            removed.is_empty(),
            "directories and symlinks never removed: {removed:?}"
        );
        assert!(sub.exists());
    }

    #[test]
    fn malformed_lock_is_stale() {
        let dir = tempfile::tempdir().unwrap();
        let lock_dir = lock_dir_in(dir.path());

        let bad = write_lock(&lock_dir, "bad.lock", "not a lock file\n");
        let locks = scan_dir(&lock_dir);

        assert_eq!(locks.len(), 1);
        assert!(!locks[0].live);
        assert!(locks[0].path == bad);
    }

    #[test]
    fn format_age_renders_units() {
        assert_eq!(format_age(Some(5)), "5s");
        assert_eq!(format_age(Some(125)), "2m");
        assert_eq!(format_age(Some(7300)), "2h");
        assert_eq!(format_age(Some(200_000)), "2d");
        assert_eq!(format_age(None), "unknown".to_owned());
    }
}
