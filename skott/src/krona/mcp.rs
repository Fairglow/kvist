use std::{
    io::{self, BufRead, BufReader, Write},
    os::fd::AsFd,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    time::{Duration, Instant},
};

use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
use sav::CancellationToken;
use serde_json::{Value, json};

const VERSION: &str = "2025-11-25";
const REQUEST_BYTES: usize = 4 * 1024;
const RESPONSE_BYTES: usize = 256 * 1024;
const CONTROL_TIMEOUT: Duration = Duration::from_secs(8);
const EVIDENCE_TIMEOUT: Duration = Duration::from_secs(75);

#[derive(Clone)]
pub(super) struct Project {
    pub(super) path: PathBuf,
    identity: String,
}

impl Project {
    pub(super) fn pin(path: PathBuf) -> io::Result<Self> {
        let metadata = path.symlink_metadata()?;
        if !path.is_absolute() || !metadata.is_dir() {
            return Err(io::Error::other(
                "Expected an absolute non-link project directory",
            ));
        }
        Ok(Self {
            path,
            identity: format!("{}:{}", metadata.dev(), metadata.ino()),
        })
    }

    pub(super) fn current(&self) -> io::Result<std::fs::Metadata> {
        let metadata = self.path.symlink_metadata()?;
        if metadata.is_dir() && self.identity == format!("{}:{}", metadata.dev(), metadata.ino()) {
            Ok(metadata)
        } else {
            Err(io::Error::other(
                "The pinned checkout changed; reopen Krona",
            ))
        }
    }
}

pub(super) struct Connection {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    id: u64,
}

impl Connection {
    pub(super) fn start(
        executable: &Path,
        root: &Project,
        cancel: &CancellationToken,
    ) -> io::Result<Self> {
        if cancel.is_cancelled() {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "Krona request cancelled",
            ));
        }
        let mut child = Command::new(executable)
            .arg("krona-mcp")
            .arg(&root.path)
            .args(["--identity", &root.identity])
            .current_dir(&root.path)
            .env_remove("KVIST_BARK_RESPONSE")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let (Some(input), Some(output)) = (child.stdin.take(), child.stdout.take()) else {
            terminate(&mut child);
            return Err(io::Error::other(
                "Cannot open the private Maerg stdio pipes",
            ));
        };
        let mut connection = Self {
            child,
            input,
            output: BufReader::new(output),
            id: 0,
        };
        let result = connection.request(
            "initialize",
            json!({
                "protocolVersion": VERSION, "capabilities": {},
                "clientInfo": {"name":"krona", "version":env!("CARGO_PKG_VERSION")},
            }),
            cancel,
        )?;
        if result["protocolVersion"] != VERSION || !result["capabilities"]["tools"].is_object() {
            return Err(io::Error::other(
                "Maerg did not negotiate the Krona MCP version",
            ));
        }
        connection.send(&json!({"jsonrpc":"2.0","method":"notifications/initialized"}))?;
        Ok(connection)
    }

    pub(super) fn request(
        &mut self,
        method: &str,
        params: Value,
        cancel: &CancellationToken,
    ) -> io::Result<Value> {
        if cancel.is_cancelled() {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "Krona request cancelled",
            ));
        }
        self.id = self
            .id
            .checked_add(1)
            .ok_or_else(|| io::Error::other("MCP ID exhausted"))?;
        self.send(&json!({"jsonrpc":"2.0","id":self.id,"method":method,"params":params}))?;
        let timeout = match method {
            "tools/call" | "krona/document" => EVIDENCE_TIMEOUT,
            _ => CONTROL_TIMEOUT,
        };
        let frame = self.frame(cancel, timeout)?;
        let response: Value = serde_json::from_slice(&frame)?;
        if response["jsonrpc"] != "2.0" || response["id"] != self.id {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Mismatched MCP response ID",
            ));
        }
        if let Some(error) = response.get("error") {
            return Err(io::Error::other(format!(
                "Maerg rejected the MCP request: {}",
                error["message"]
                    .as_str()
                    .unwrap_or("unknown protocol error")
            )));
        }
        response
            .get("result")
            .filter(|value| value.is_object())
            .cloned()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "Missing MCP result"))
    }

    fn send(&mut self, value: &Value) -> io::Result<()> {
        let mut bytes = serde_json::to_vec(value)?;
        bytes.push(b'\n');
        if bytes.len() > REQUEST_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Krona request exceeds 4 KiB",
            ));
        }
        self.input.write_all(&bytes)
    }

    fn frame(&mut self, cancel: &CancellationToken, timeout: Duration) -> io::Result<Vec<u8>> {
        let deadline = Instant::now() + timeout;
        let mut frame = Vec::new();
        loop {
            if cancel.is_cancelled() {
                return Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "Krona request cancelled",
                ));
            }
            if Instant::now() >= deadline {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    format!(
                        "Maerg MCP did not answer within {} seconds",
                        timeout.as_secs()
                    ),
                ));
            }
            if self.output.buffer().is_empty() {
                let mut pipe = [PollFd::new(
                    self.output.get_ref().as_fd(),
                    PollFlags::POLLIN,
                )];
                match poll(&mut pipe, PollTimeout::from(50u8)) {
                    Ok(0) | Err(nix::errno::Errno::EINTR) => continue,
                    Ok(_) => {}
                    Err(error) => return Err(error.into()),
                }
            }
            let bytes = self.output.fill_buf()?;
            if bytes.is_empty() {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "Maerg closed the private MCP connection",
                ));
            }
            let end = bytes.iter().position(|byte| *byte == b'\n');
            let len = end.map_or(bytes.len(), |offset| offset + 1);
            if frame.len() + len > RESPONSE_BYTES {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Oversized MCP response",
                ));
            }
            frame.extend_from_slice(&bytes[..len]);
            self.output.consume(len);
            if end.is_some() {
                return Ok(frame);
            }
        }
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        terminate(&mut self.child);
    }
}

fn terminate(child: &mut Child) {
    if child.try_wait().is_ok_and(|status| status.is_some()) {
        return;
    }
    if let Err(error) = child.kill().and_then(|()| child.wait().map(|_| ())) {
        tracing::warn!(%error, "could not stop and reap the Krona MCP child");
    }
}

pub(super) fn data(result: Value) -> io::Result<Value> {
    let payload = &result["structuredContent"];
    if result["isError"] == true {
        return Err(io::Error::other(format!(
            "{}: {}",
            payload["code"].as_str().unwrap_or("ToolError"),
            payload["message"]
                .as_str()
                .unwrap_or("Maerg could not complete this read"),
        )));
    }
    if payload["schema_version"] != 1
        || !payload["data"].is_object()
        || payload
            .get("next_cursor")
            .is_some_and(|cursor| !cursor.is_string())
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Unsupported Maerg tool payload",
        ));
    }
    Ok(payload.clone())
}
