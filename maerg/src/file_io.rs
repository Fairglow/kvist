//! Filesystem helpers with no-clobber atomic write semantics.

use std::{
    fs::{self, File, Metadata, OpenOptions},
    io::{self, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
};

use tempfile::NamedTempFile;

use crate::{KvistError, Result};

mod access;
pub(crate) use access::{AccessState, FileAccess};

/// Reads the same nonfollowing regular descriptor with an inclusive byte bound.
pub(crate) fn read_text_bounded(path: &Path, limit: usize) -> io::Result<String> {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("expected a regular non-link file"));
    }
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(io::Error::new(
            io::ErrorKind::FileTooLarge,
            format!("{} exceeds the {limit}-byte limit", path.display()),
        ));
    }
    String::from_utf8(bytes).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

/// Writes UTF-8 content through a same-directory temporary file without ever
/// replacing an existing destination.
pub(crate) fn write_new_file_atomically(destination: &Path, contents: &str) -> Result<()> {
    write_new_bytes_atomically(destination, contents.as_bytes())
}

pub(crate) fn write_new_bytes_atomically(destination: &Path, contents: &[u8]) -> Result<()> {
    let Some(parent) = destination.parent() else {
        return Err(KvistError::Io {
            operation: "determine file parent",
            path: destination.to_path_buf(),
            source: io::Error::other("destination has no parent"),
        });
    };
    let mut temporary_file = NamedTempFile::new_in(parent).map_err(|source| KvistError::Io {
        operation: "create temporary file",
        path: parent.to_path_buf(),
        source,
    })?;

    temporary_file
        .write_all(contents)
        .map_err(|source| KvistError::Io {
            operation: "write temporary file",
            path: destination.to_path_buf(),
            source,
        })?;
    temporary_file
        .as_file()
        .sync_all()
        .map_err(|source| KvistError::Io {
            operation: "sync temporary file",
            path: destination.to_path_buf(),
            source,
        })?;

    temporary_file
        .persist_noclobber(destination)
        .map(|_| ())
        .map_err(|error| KvistError::Io {
            operation: "persist generated file without overwriting",
            path: destination.to_path_buf(),
            source: error.error,
        })
}

/// Replaces a file through a synchronized same-directory temporary file.
pub(crate) fn replace_file_atomically(destination: &Path, contents: &str) -> Result<()> {
    replace_file(destination, contents, false)
}

/// Replaces an existing file without changing its supported access metadata.
pub(crate) fn replace_file_preserving_access(destination: &Path, contents: &str) -> Result<()> {
    replace_file(destination, contents, true)
}

fn replace_file(destination: &Path, contents: &str, preserve_access: bool) -> Result<()> {
    let Some(parent) = destination.parent() else {
        return Err(KvistError::Io {
            operation: "determine file parent",
            path: destination.to_path_buf(),
            source: io::Error::other("destination has no parent"),
        });
    };
    let mut temporary_file = NamedTempFile::new_in(parent).map_err(|source| KvistError::Io {
        operation: "create temporary file",
        path: parent.to_path_buf(),
        source,
    })?;
    temporary_file
        .write_all(contents.as_bytes())
        .map_err(|source| KvistError::Io {
            operation: "write temporary file",
            path: destination.to_path_buf(),
            source,
        })?;
    let preimage = preserve_access
        .then(|| stage_replacement_access(destination, temporary_file.as_file()))
        .transpose()?;
    temporary_file
        .as_file()
        .sync_all()
        .map_err(|source| KvistError::Io {
            operation: "sync temporary file",
            path: destination.to_path_buf(),
            source,
        })?;
    if let Some(preimage) = preimage {
        publish_preserving_access(destination, destination, temporary_file, &preimage)?;
    } else {
        temporary_file
            .persist(destination)
            .map_err(|error| KvistError::Io {
                operation: "replace file atomically",
                path: destination.to_path_buf(),
                source: error.error,
            })?;
    }
    sync_directory(parent)
}

pub(crate) struct ReplacementAccess {
    metadata: Metadata,
    access: AccessState,
}

fn inspect_replaceable(path: &Path) -> io::Result<(Metadata, FileAccess)> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
        .open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.nlink() != 1 {
        return Err(io::Error::other(
            "expected an existing regular file without links",
        ));
    }
    let access = FileAccess::read(&file, &metadata)?;
    Ok((metadata, access))
}

pub(crate) fn stage_replacement_access(
    destination: &Path,
    staged: &File,
) -> Result<ReplacementAccess> {
    let prepare = || -> io::Result<ReplacementAccess> {
        let (metadata, access) = inspect_replaceable(destination)?;
        access.install(staged, &staged.metadata()?)?;
        Ok(ReplacementAccess {
            metadata,
            access: access.state(),
        })
    };
    prepare().map_err(|source| KvistError::Io {
        operation: "stage replacement with the original file access metadata",
        path: destination.to_path_buf(),
        source,
    })
}

fn require_unchanged_access(destination: &Path, before: &Metadata) -> Result<()> {
    let check = || -> io::Result<()> {
        let after = fs::symlink_metadata(destination)?;
        if !after.is_file()
            || after.nlink() != 1
            || (after.dev(), after.ino(), after.ctime(), after.ctime_nsec())
                != (
                    before.dev(),
                    before.ino(),
                    before.ctime(),
                    before.ctime_nsec(),
                )
        {
            return Err(io::Error::other(
                "original file or its metadata changed while staging the replacement",
            ));
        }
        Ok(())
    };
    check().map_err(|source| KvistError::Io {
        operation: "recheck replacement preimage",
        path: destination.to_path_buf(),
        source,
    })
}

pub(crate) fn publish_preserving_access(
    destination: &Path,
    display_destination: &Path,
    staged: NamedTempFile,
    before: &ReplacementAccess,
) -> Result<()> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};

    require_unchanged_access(destination, &before.metadata)?;
    let expected = staged
        .as_file()
        .metadata()
        .map_err(|source| KvistError::Io {
            operation: "inspect staged replacement",
            path: display_destination.to_path_buf(),
            source,
        })?;
    let (_replacement, displaced) = staged.keep().map_err(|error| KvistError::Io {
        operation: "reserve a backup path for replacement",
        path: display_destination.to_path_buf(),
        source: error.error,
    })?;
    let backup = displaced.file_name().map_or_else(
        || displaced.clone(),
        |name| display_destination.with_file_name(name),
    );
    if let Err(error) = renameat_with(CWD, &displaced, CWD, destination, RenameFlags::EXCHANGE) {
        let source = match fs::remove_file(&displaced) {
            Ok(()) => io::Error::from(error),
            Err(cleanup) => io::Error::other(format!(
                "{error}; could not remove staged file {}: {cleanup}",
                backup.display()
            )),
        };
        return Err(KvistError::Io {
            operation: "exchange replacement without dropping the original file",
            path: display_destination.to_path_buf(),
            source,
        });
    }
    let validate = || -> io::Result<()> {
        let identity = |metadata: &Metadata| {
            (
                metadata.dev(),
                metadata.ino(),
                metadata.len(),
                metadata.mtime(),
                metadata.mtime_nsec(),
            )
        };
        let (actual, access) = inspect_replaceable(&displaced)?;
        if identity(&actual) != identity(&before.metadata) || access.state() != before.access {
            return Err(io::Error::other(
                "original file or its access metadata changed",
            ));
        }
        let (installed, access) = inspect_replaceable(destination)?;
        if identity(&installed) != identity(&expected) || access.state() != before.access {
            return Err(io::Error::other(
                "installed file or its access metadata changed",
            ));
        }
        fs::remove_file(&displaced)
    };
    validate().map_err(|source| KvistError::Io {
        operation: "verify displaced file; preserve both copies and reconcile before retrying",
        path: backup,
        source,
    })
}

/// Synchronizes a directory after a durable entry change where supported.
pub(crate) fn sync_directory(path: &Path) -> Result<()> {
    use std::fs::File;
    File::open(path)
        .and_then(|directory| directory.sync_all())
        .map_err(|source| KvistError::Io {
            operation: "sync parent directory",
            path: path.to_path_buf(),
            source,
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn replacement_refuses_permission_drift_and_preserves_known_access() {
        let directory = tempfile::tempdir().unwrap();
        let destination = directory.path().join("queue");
        fs::write(&destination, "original").unwrap();
        fs::set_permissions(&destination, fs::Permissions::from_mode(0o640)).unwrap();
        let mut staged = NamedTempFile::new_in(directory.path()).unwrap();
        staged.write_all(b"replacement").unwrap();
        let original = stage_replacement_access(&destination, staged.as_file()).unwrap();
        fs::set_permissions(&destination, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(publish_preserving_access(&destination, &destination, staged, &original).is_err());
        assert_eq!(fs::read_to_string(&destination).unwrap(), "original");
        assert_eq!(fs::metadata(&destination).unwrap().mode() & 0o7777, 0o600);
        replace_file_preserving_access(&destination, "replacement").unwrap();
        assert_eq!(fs::read_to_string(&destination).unwrap(), "replacement");
        assert_eq!(fs::metadata(&destination).unwrap().mode() & 0o7777, 0o600);
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
    }
}
