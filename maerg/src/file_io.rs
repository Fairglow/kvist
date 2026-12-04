//! Filesystem helpers with no-clobber atomic write semantics.

use std::{
    fs::{self, Permissions},
    io::{self, Write},
    os::unix::fs::PermissionsExt,
    path::Path,
};

use tempfile::NamedTempFile;

use crate::{KvistError, Result};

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
    replace_file_with_permissions(destination, contents, None)
}

/// Replaces authoring content without changing its Git executable bit.
pub(crate) fn replace_authored_file(destination: &Path, contents: &str) -> Result<()> {
    let metadata = fs::symlink_metadata(destination).map_err(|source| KvistError::Io {
        operation: "inspect authoring file mode",
        path: destination.to_path_buf(),
        source,
    })?;
    if !metadata.is_file() {
        return Err(KvistError::Io {
            operation: "inspect authoring file mode",
            path: destination.to_path_buf(),
            source: io::Error::other("expected an existing regular non-link file"),
        });
    }
    let mode = 0o600 | (metadata.permissions().mode() & 0o100);
    replace_file_with_permissions(destination, contents, Some(Permissions::from_mode(mode)))
}

fn replace_file_with_permissions(
    destination: &Path,
    contents: &str,
    permissions: Option<Permissions>,
) -> Result<()> {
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
    if let Some(permissions) = permissions {
        temporary_file
            .as_file()
            .set_permissions(permissions)
            .map_err(|source| KvistError::Io {
                operation: "retain authoring file mode",
                path: destination.to_path_buf(),
                source,
            })?;
    }
    temporary_file
        .as_file()
        .sync_all()
        .map_err(|source| KvistError::Io {
            operation: "sync temporary file",
            path: destination.to_path_buf(),
            source,
        })?;
    temporary_file
        .persist(destination)
        .map_err(|error| KvistError::Io {
            operation: "replace file atomically",
            path: destination.to_path_buf(),
            source: error.error,
        })?;
    sync_directory(parent)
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
