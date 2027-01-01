use std::{
    fs::{self, DirBuilder, File, OpenOptions},
    io::{self, Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::PathBuf,
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::mcp::Project;

const MAX_BYTES: usize = 2048;

#[derive(Deserialize, Serialize)]
#[serde(
    tag = "kind",
    content = "selector",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub(super) enum Target {
    Document(String),
    Observer(String),
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Bookmark {
    version: u8,
    target: Target,
}

impl Target {
    fn validate(&self) -> io::Result<()> {
        let selector = match self {
            Self::Document(selector) | Self::Observer(selector) => selector,
        };
        if selector.is_empty() || selector.len() > 1024 || selector.chars().any(char::is_control) {
            return Err(io::Error::other("Invalid bookmark selector"));
        }
        Ok(())
    }
}

pub(super) fn save(root: &Project, target: Target) -> io::Result<()> {
    target.validate()?;
    let bytes = serde_json::to_vec(&Bookmark { version: 1, target })?;
    if bytes.len() > MAX_BYTES {
        return Err(io::Error::other("Bookmark exceeds its storage limit"));
    }
    let path = location(root, true)?;
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("Missing bookmark directory"))?;
    let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
    temporary.write_all(&bytes)?;
    temporary.as_file().sync_all()?;
    temporary.persist(&path).map_err(|error| error.error)?;
    File::open(parent)?.sync_all()?;
    Ok(())
}

pub(super) fn load(root: &Project) -> io::Result<Target> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
        .open(location(root, false)?)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || !private(&metadata) {
        return Err(io::Error::other("Expected a private regular bookmark file"));
    }
    let mut bytes = Vec::new();
    file.take(MAX_BYTES as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > MAX_BYTES {
        return Err(io::Error::other("Bookmark exceeds its storage limit"));
    }
    let record: Bookmark = serde_json::from_slice(&bytes)
        .map_err(|_| io::Error::other("Malformed workspace bookmark"))?;
    if record.version != 1 {
        return Err(io::Error::other("Unsupported workspace bookmark version"));
    }
    record.target.validate()?;
    Ok(record.target)
}

fn location(root: &Project, create: bool) -> io::Result<PathBuf> {
    let metadata = root.current()?;
    let absolute = |name| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .filter(|dir| dir.is_absolute())
    };
    let base = absolute("XDG_STATE_HOME")
        .or_else(|| absolute("HOME").map(|home| home.join(".local/state")))
        .ok_or_else(|| io::Error::other("Set an absolute XDG_STATE_HOME or HOME for bookmarks"))?;
    let directory = base.join("kvist/krona");
    crate::headless::control_log_directory(Some(&directory), &root.path)
        .map_err(io::Error::other)?;
    if create && !directory.try_exists()? {
        fs::create_dir_all(base.join("kvist"))?;
        match DirBuilder::new().mode(0o700).create(&directory) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    let permissions = directory.symlink_metadata()?;
    if !permissions.is_dir() || !private(&permissions) {
        return Err(io::Error::other(
            "Krona bookmark directory must be private and owned by the operator",
        ));
    }
    let mut hash = Sha256::new();
    hash.update(metadata.dev().to_be_bytes());
    hash.update(metadata.ino().to_be_bytes());
    hash.update(root.path.as_os_str().as_encoded_bytes());
    Ok(directory.join(format!("{}.json", hex::encode(hash.finalize()))))
}

fn private(metadata: &fs::Metadata) -> bool {
    metadata.uid() == nix::unistd::geteuid().as_raw() && metadata.mode() & 0o077 == 0
}
