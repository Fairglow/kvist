use rustix::fs::{
    Gid, Uid, XattrFlags, fchown, fgetxattr, fgetxattr_query, flistxattr, flistxattr_query,
    fremovexattr, fsetxattr,
};

use super::*;

const ACL: &str = "system.posix_acl_access";
const MAX_XATTR_BYTES: usize = 64 * 1024;
const OWNER_EXECUTE: u32 = 0o100;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct AccessState {
    uid: u32,
    gid: u32,
    mode: u32,
    acl_digest: Option<String>,
}

pub(super) struct FileAccess {
    uid: u32,
    gid: u32,
    mode: u32,
    acl: Option<Vec<u8>>,
}

impl FileAccess {
    pub(super) fn read(file: &File, metadata: &Metadata) -> Result<Self> {
        reject(
            metadata.mode() & 0o6000 != 0,
            "cannot land a file with setuid or setgid permissions",
        )?;
        Ok(Self {
            uid: metadata.uid(),
            gid: metadata.gid(),
            mode: metadata.mode() & 0o7777,
            acl: read_acl(file)?,
        })
    }

    pub(super) fn private(metadata: &Metadata, mode: u32) -> Self {
        Self {
            uid: metadata.uid(),
            gid: metadata.gid(),
            mode: (metadata.mode() & 0o600) | (mode & OWNER_EXECUTE),
            acl: None,
        }
    }

    pub(super) fn with_git_mode(&self, mode: u32) -> Result<Self> {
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

    pub(super) fn state(&self) -> AccessState {
        AccessState {
            uid: self.uid,
            gid: self.gid,
            mode: self.mode,
            acl_digest: self.acl.as_deref().map(digest),
        }
    }

    pub(super) fn install(&self, file: &File, initial: &Metadata) -> Result<()> {
        let uid = (self.uid != initial.uid()).then_some(self.uid);
        let gid = (self.gid != initial.gid()).then_some(self.gid);
        if uid.is_some() || gid.is_some() {
            reject(
                uid == Some(u32::MAX) || gid == Some(u32::MAX),
                "cannot restore an invalid owner or group ID",
            )?;
            xattr_io(fchown(file, uid.map(Uid::from_raw), gid.map(Gid::from_raw)))?;
        }
        io(file.set_permissions(fs::Permissions::from_mode(self.mode)))?;
        if let Some(acl) = &self.acl {
            xattr_io(fsetxattr(file, ACL, acl, XattrFlags::empty()))?;
        } else if read_acl(file)?.is_some() {
            xattr_io(fremovexattr(file, ACL))?;
        }
        reject(
            Self::read(file, &io(file.metadata())?)?.state() != self.state(),
            "could not reproduce the exact canonical access metadata",
        )
    }
}

fn xattr_io<T>(result: rustix::io::Result<T>) -> Result<T> {
    result.map_err(|error| {
        fail(format!(
            "cannot read or preserve landing access metadata: {error}"
        ))
    })
}

fn read_acl(file: &File) -> Result<Option<Vec<u8>>> {
    let length = xattr_io(flistxattr_query(file))?;
    if length == 0 {
        return Ok(None);
    }
    reject(
        length > MAX_XATTR_BYTES,
        "landing extended attribute list exceeds its bound",
    )?;
    let mut names = vec![0; length];
    let count = xattr_io(flistxattr(file, names.as_mut_slice()))?;
    reject(
        count != length || names != b"system.posix_acl_access\0",
        "cannot preserve changing or unsupported extended attributes during landing",
    )?;
    let length = xattr_io(fgetxattr_query(file, ACL))?;
    reject(
        length == 0 || length > MAX_XATTR_BYTES,
        "invalid landing POSIX ACL size",
    )?;
    let mut acl = vec![0; length];
    reject(
        xattr_io(fgetxattr(file, ACL, acl.as_mut_slice()))? != length,
        "POSIX ACL changed while reading landing access metadata",
    )?;
    Ok(Some(acl))
}
