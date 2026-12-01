use std::{
    env, fs,
    io::{self, Read, Write},
    net::{SocketAddr, TcpStream},
    os::{
        fd::AsRawFd,
        unix::{
            fs::{FileTypeExt, MetadataExt},
            net::UnixStream,
        },
    },
    path::{Path, PathBuf},
    time::Duration,
};

use nix::sys::socket::{self, AddressFamily, SockFlag, SockType, UnixAddr, sockopt};
use sav::registry::ExternalProvider;

pub(super) trait Duplex: Read + Write {}
impl<T: Read + Write> Duplex for T {}

#[derive(Clone, Copy)]
pub(crate) enum Upstream {
    Local(SocketAddr),
    Provider(ExternalProvider),
}

impl Upstream {
    pub(super) fn connect(self) -> io::Result<Box<dyn Duplex>> {
        let tick = Some(Duration::from_millis(100));
        match self {
            Self::Local(address) => {
                let stream = TcpStream::connect_timeout(&address, Duration::from_secs(2))?;
                stream.set_read_timeout(tick)?;
                stream.set_write_timeout(tick)?;
                Ok(Box::new(stream))
            }
            Self::Provider(provider) => {
                let path = checked_provider_socket(provider)?;
                // A full Unix listen backlog must not stall cancellation or teardown.
                let fd = socket::socket(
                    AddressFamily::Unix,
                    SockType::Stream,
                    SockFlag::SOCK_NONBLOCK | SockFlag::SOCK_CLOEXEC,
                    None,
                )?;
                socket::connect(fd.as_raw_fd(), &UnixAddr::new(&path)?)?;
                if socket::getsockopt(&fd, sockopt::PeerCredentials)?.uid()
                    != nix::unistd::geteuid().as_raw()
                {
                    return Err(io::Error::other("wrong provider socket peer owner"));
                }
                let stream = UnixStream::from(fd);
                stream.set_nonblocking(false)?;
                stream.set_read_timeout(tick)?;
                stream.set_write_timeout(tick)?;
                Ok(Box::new(stream))
            }
        }
    }
}

pub(crate) fn checked_provider_socket(provider: ExternalProvider) -> io::Result<PathBuf> {
    let root = env::var_os("XDG_RUNTIME_DIR").ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            "XDG_RUNTIME_DIR is not set; the provider's private socket is unavailable",
        )
    })?;
    provider_socket(Path::new(&root), provider, nix::unistd::geteuid().as_raw())
}

fn provider_socket(root: &Path, provider: ExternalProvider, uid: u32) -> io::Result<PathBuf> {
    let dir = fs::symlink_metadata(root)?;
    if !dir.is_dir()
        || dir.uid() != uid
        || dir.mode() & 0o077 != 0
        || !root.is_absolute()
        || root.canonicalize()? != root
    {
        return Err(io::Error::other(
            "XDG_RUNTIME_DIR must be a canonical owner-private directory",
        ));
    }
    let path = root.join(format!("skott-{}.sock", provider.as_str()));
    let socket = fs::symlink_metadata(&path)?;
    if !socket.file_type().is_socket() || socket.uid() != uid || socket.mode() & 0o077 != 0 {
        return Err(io::Error::other(
            "expected an owner-private provider socket",
        ));
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::{
        fs::{PermissionsExt, symlink},
        net::UnixListener,
    };

    #[test]
    fn only_a_private_provider_socket_in_the_canonical_runtime_directory_is_accepted() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap().join("runtime");
        fs::create_dir(&root).unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
        let path = root.join("skott-copilot.sock");
        let _listener = UnixListener::bind(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        let check = |dir: &Path| {
            provider_socket(
                dir,
                ExternalProvider::Copilot,
                nix::unistd::geteuid().as_raw(),
            )
        };
        assert_eq!(check(&root).unwrap(), path);
        let alias = temp.path().join("alias");
        symlink(&root, &alias).unwrap();
        assert!(check(&alias).is_err());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o660)).unwrap();
        assert!(check(&root).is_err());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o750)).unwrap();
        assert!(check(&root).is_err());
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
        fs::rename(&path, root.join("different.sock")).unwrap();
        symlink("different.sock", &path).unwrap();
        assert!(check(&root).is_err());
    }
}
