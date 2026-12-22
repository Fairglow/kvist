use std::{
    fs::{self, File, Metadata},
    io,
    os::unix::fs::MetadataExt,
};

use rustix::fs::{
    Gid, Uid, XattrFlags, fchown, fgetxattr, fgetxattr_query, flistxattr, flistxattr_query,
    fremovexattr, fsetxattr,
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const ACL: &str = "system.posix_acl_access";
const MAX_XATTR_BYTES: usize = 128 * 1024;
const OWNER_EXECUTE: u32 = 0o100;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct AccessState {
    uid: u32,
    gid: u32,
    mode: u32,
    acl_digest: Option<String>,
}

pub(crate) struct FileAccess {
    uid: u32,
    gid: u32,
    mode: u32,
    acl: Option<Vec<u8>>,
}

impl FileAccess {
    pub(crate) fn read(file: &File, metadata: &Metadata) -> io::Result<Self> {
        reject(
            metadata.mode() & 0o6000 != 0,
            "cannot replace a file with setuid or setgid permissions",
        )?;
        Ok(Self {
            uid: metadata.uid(),
            gid: metadata.gid(),
            mode: metadata.mode() & 0o7777,
            acl: read_acl(file)?,
        })
    }

    pub(crate) fn is_owner_only(&self, owner: (u32, u32), mode: u32) -> bool {
        (self.uid, self.gid) == owner && self.mode == mode && self.acl.is_none()
    }

    pub(crate) fn private(metadata: &Metadata, mode: u32) -> Self {
        Self {
            uid: metadata.uid(),
            gid: metadata.gid(),
            mode: (metadata.mode() & 0o600) | (mode & OWNER_EXECUTE),
            acl: None,
        }
    }

    pub(crate) fn with_git_mode(&self, mode: u32) -> io::Result<Self> {
        let execute = mode & OWNER_EXECUTE;
        let mut acl = self.acl.clone();
        if self.mode & OWNER_EXECUTE != execute
            && let Some(bytes) = &mut acl
        {
            // Linux's version-2 POSIX ACL xattr stores the owning-user entry first.
            reject(
                bytes.len() < 12 || bytes[..6] != [2, 0, 0, 0, 1, 0],
                "cannot safely adjust the owner execute bit in this POSIX ACL",
            )?;
            bytes[6] = (bytes[6] & !1) | u8::from(execute != 0);
        }
        Ok(Self {
            uid: self.uid,
            gid: self.gid,
            mode: (self.mode & !OWNER_EXECUTE) | execute,
            acl,
        })
    }

    pub(crate) fn state(&self) -> AccessState {
        AccessState {
            uid: self.uid,
            gid: self.gid,
            mode: self.mode,
            acl_digest: self
                .acl
                .as_deref()
                .map(|bytes| format!("sha256:{}", hex::encode(Sha256::digest(bytes)))),
        }
    }

    pub(crate) fn install(&self, file: &File, initial: &Metadata) -> io::Result<()> {
        let uid = (self.uid != initial.uid()).then_some(self.uid);
        let gid = (self.gid != initial.gid()).then_some(self.gid);
        if uid.is_some() || gid.is_some() {
            reject(
                uid == Some(u32::MAX) || gid == Some(u32::MAX),
                "cannot restore an invalid owner or group ID",
            )?;
            xattr_io(fchown(file, uid.map(Uid::from_raw), gid.map(Gid::from_raw)))?;
        }
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(fs::Permissions::from_mode(self.mode))?;
        if let Some(acl) = &self.acl {
            xattr_io(fsetxattr(file, ACL, acl, XattrFlags::empty()))?;
        } else if read_acl(file)?.is_some() {
            xattr_io(fremovexattr(file, ACL))?;
        }
        reject(
            Self::read(file, &file.metadata()?)?.state() != self.state(),
            "could not reproduce the exact access metadata",
        )
    }
}

fn reject(invalid: bool, reason: &str) -> io::Result<()> {
    if invalid {
        Err(io::Error::other(reason))
    } else {
        Ok(())
    }
}

fn xattr_io<T>(result: rustix::io::Result<T>) -> io::Result<T> {
    result.map_err(io::Error::from)
}

fn read_acl(file: &File) -> io::Result<Option<Vec<u8>>> {
    let length = xattr_io(flistxattr_query(file))?;
    if length == 0 {
        return Ok(None);
    }
    reject(
        length > MAX_XATTR_BYTES,
        "extended attribute list exceeds its bound",
    )?;
    let mut names = vec![0; length];
    let count = xattr_io(flistxattr(file, names.as_mut_slice()))?;
    reject(
        count != length || names != b"system.posix_acl_access\0",
        "cannot preserve changing or unsupported extended attributes",
    )?;
    let length = xattr_io(fgetxattr_query(file, ACL))?;
    reject(
        length == 0 || length > MAX_XATTR_BYTES,
        "invalid POSIX ACL size",
    )?;
    let mut acl = vec![0; length];
    reject(
        xattr_io(fgetxattr(file, ACL, acl.as_mut_slice()))? != length,
        "POSIX ACL changed while reading landing access metadata",
    )?;
    Ok(Some(acl))
}
