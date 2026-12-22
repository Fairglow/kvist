//! Private loopback transport for the explicitly granted session IPC channel.

use std::{
    ffi::CString,
    io::{self, BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, SocketAddrV4, TcpListener, TcpStream},
    os::unix::ffi::OsStrExt,
    time::Duration,
};

use nix::{
    spawn::{PosixSpawnAttr, PosixSpawnFileActions, posix_spawn},
    sys::{
        prctl::set_dumpable,
        socket::{MsgFlags, UnixAddr, getpeername, recv, send},
        wait::{WaitStatus, waitpid},
    },
};

/// The runner-internal argument that spawns the sandbox-local relay helper.
pub const HELPER_ARGUMENT: &str = "--internal-session-relay";
/// The fixed sandbox-loopback port the relay serves inside the session's
/// private network namespace.
pub const PORT: u16 = 27453;
/// Maximum accepted inference request body size.
pub const REQUEST_LIMIT: usize = 8 * 1024 * 1024;
/// Maximum accepted inference reply size across one exchange.
pub const RESPONSE_LIMIT: usize = 32 * 1024 * 1024;
/// Maximum relayed inference exchanges before the relay stops.
pub const MAX_EXCHANGES: usize = 128;
const HEADER_LIMIT: usize = 16384;
const CHUNK: usize = 8192;

/// Check the descriptor is connected to a Unix peer, not a network socket.
///
/// The descriptor must name a connected, unnamed Unix socket pair; a
/// filesystem-bound or abstract Unix socket, or any network peer, is refused.
pub fn validate_descriptor(fd: i32) -> io::Result<()> {
    let peer = getpeername::<UnixAddr>(fd)?;
    let fd_path = std::fs::read_link(format!("/proc/self/fd/{fd}"))?;
    if !fd_path.as_os_str().as_bytes().starts_with(b"socket:[")
        || peer.path().is_some()
        || peer.as_abstract().is_some()
    {
        return Err(io::Error::other("expected an unnamed Unix socket pair"));
    }
    Ok(())
}

/// Run the payload while a sandbox-local listener translates HTTP to the
/// private, length-prefixed Unix channel. The host still validates each body.
///
/// The listener accepts only the exact inference route, bounded request and
/// reply sizes, and at most [`MAX_EXCHANGES`] exchanges; the broker descriptor
/// is closed in the payload. Returns the payload's exit code.
pub fn run(
    fd: i32,
    argv: &[String],
    environment: &[(&std::ffi::OsString, &std::ffi::OsString)],
) -> io::Result<u8> {
    validate_descriptor(fd)?;
    // The payload shares our UID but must not inspect or duplicate the broker FD.
    set_dumpable(false)?;
    let listener = TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, PORT))?;
    let argv: Vec<CString> = argv
        .iter()
        .map(|arg| CString::new(arg.as_bytes()))
        .collect::<Result<_, _>>()?;
    let program = argv.first().ok_or_else(|| io::Error::other("no payload"))?;
    let env: Vec<CString> = environment
        .iter()
        .map(|(key, value)| {
            let mut field = key.as_bytes().to_vec();
            field.push(b'=');
            field.extend_from_slice(value.as_bytes());
            CString::new(field)
        })
        .collect::<Result<_, _>>()?;
    let mut actions = PosixSpawnFileActions::init()?;
    actions.add_close(fd)?;
    let pid = posix_spawn(
        program.as_c_str(),
        &actions,
        &PosixSpawnAttr::init()?,
        &argv,
        &env,
    )?;
    let _worker = std::thread::Builder::new()
        .name("galla-session-relay".into())
        .spawn(move || {
            if let Err(error) = serve(listener, Channel(fd)) {
                eprintln!("galla: inference relay stopped: {}", error.kind());
            }
        })?;
    loop {
        match waitpid(pid, None) {
            Ok(WaitStatus::Exited(_, code)) => return Ok(code as u8),
            Ok(WaitStatus::Signaled(_, signal, _)) => return Ok(128 + signal as u8),
            Ok(_) | Err(nix::errno::Errno::EINTR) => {}
            Err(error) => return Err(error.into()),
        }
    }
}

fn serve(listener: TcpListener, mut ipc: Channel) -> io::Result<()> {
    for peer in listener.incoming().take(MAX_EXCHANGES) {
        let mut peer = peer?;
        peer.set_read_timeout(Some(Duration::from_secs(5)))?;
        peer.set_write_timeout(Some(Duration::from_secs(5)))?;
        let request = match read_request(&mut peer) {
            Ok(request) => request,
            Err(_) => {
                let _ = peer.write_all(
                    b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                );
                continue;
            }
        };
        ipc.write_all(&(request.len() as u32).to_be_bytes())?;
        ipc.write_all(&request)?;
        let mut total = 0;
        let mut connected = true;
        let mut chunk = [0; CHUNK];
        loop {
            let mut size = [0; 4];
            ipc.read_exact(&mut size)?;
            let size = u32::from_be_bytes(size) as usize;
            if size == 0 {
                break;
            }
            total += size;
            if size > chunk.len() || total > RESPONSE_LIMIT {
                return Err(io::Error::other("inference reply exceeds relay bound"));
            }
            ipc.read_exact(&mut chunk[..size])?;
            if connected {
                connected = peer.write_all(&chunk[..size]).is_ok();
            }
        }
    }
    Ok(())
}

fn read_request(peer: &mut TcpStream) -> io::Result<Vec<u8>> {
    let mut reader = BufReader::new(peer);
    let mut headers = Vec::new();
    loop {
        let available = HEADER_LIMIT.saturating_sub(headers.len());
        if available == 0
            || reader
                .by_ref()
                .take(available as u64)
                .read_until(b'\n', &mut headers)?
                == 0
        {
            return Err(io::Error::other("inference header incomplete"));
        }
        if headers.ends_with(b"\r\n\r\n") {
            break;
        }
    }
    let headers = std::str::from_utf8(&headers).map_err(io::Error::other)?;
    let mut lines = headers.split("\r\n");
    if lines.next() != Some("POST /v1/chat/completions HTTP/1.1") {
        return Err(io::Error::other("inference route denied"));
    }
    let mut size = None;
    let mut host = false;
    for line in lines.take_while(|line| !line.is_empty()) {
        let (key, value) = line
            .split_once(':')
            .ok_or_else(|| io::Error::other("invalid inference header"))?;
        if !key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
            return Err(io::Error::other("invalid inference header name"));
        }
        match key.to_ascii_lowercase().as_str() {
            "authorization" | "proxy-authorization" | "transfer-encoding" | "expect" => {
                return Err(io::Error::other("inference header denied"));
            }
            "content-length" if size.is_none() => {
                size = Some(value.trim().parse::<usize>().map_err(io::Error::other)?)
            }
            "host" if !host && value.trim() == "127.0.0.1:27453" => host = true,
            "content-length" | "host" => return Err(io::Error::other("invalid inference framing")),
            _ => {}
        }
    }
    let size = size
        .filter(|size| host && (1..=REQUEST_LIMIT).contains(size))
        .ok_or_else(|| io::Error::other("missing or oversized inference body"))?;
    let mut body = vec![0; size];
    reader.read_exact(&mut body)?;
    Ok(body)
}

struct Channel(i32);

impl Read for Channel {
    fn read(&mut self, data: &mut [u8]) -> io::Result<usize> {
        Ok(recv(self.0, data, MsgFlags::empty())?)
    }
}

impl Write for Channel {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        Ok(send(self.0, data, MsgFlags::MSG_NOSIGNAL)?)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
