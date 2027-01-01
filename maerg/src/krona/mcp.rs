use std::{
    fs::File,
    io::{self, BufRead, Read, Write},
    os::unix::fs::MetadataExt,
    path::Path,
};

use serde_json::{Value, json};

use super::queries::{self, QueryError};

const VERSION: &str = "2025-11-25";
const REQUEST_BYTES: usize = 4 * 1024;
const RESPONSE_BYTES: usize = 256 * 1024;

pub(super) fn serve(
    root: &Path,
    expected: Option<&str>,
    input: impl BufRead,
    mut output: impl Write,
) -> io::Result<()> {
    let directory = crate::file_io::open_directory_no_links(root)?;
    let metadata = directory.metadata()?;
    if expected.is_some_and(|identity| identity != format!("{}:{}", metadata.dev(), metadata.ino()))
    {
        return Err(io::Error::other(
            "the pinned Krona project directory changed",
        ));
    }
    let mut state = State::Connect;
    let mut bytes = Vec::new();
    let mut input = input;
    loop {
        bytes.clear();
        if (&mut input)
            .take(REQUEST_BYTES as u64 + 1)
            .read_until(b'\n', &mut bytes)?
            == 0
        {
            return Ok(());
        }
        if bytes.len() > REQUEST_BYTES || !bytes.ends_with(b"\n") {
            write(&mut output, fault(Value::Null, -32600, "Invalid frame"))?;
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid MCP frame",
            ));
        }
        let response = match serde_json::from_slice(&bytes) {
            Ok(request) => dispatch(root, &directory, &metadata, &mut state, request),
            Err(_) => Some(fault(Value::Null, -32700, "Invalid JSON")),
        };
        if let Some(response) = response {
            write(&mut output, response)?;
        }
    }
}

enum State {
    Connect,
    Initialized,
    Ready,
}

fn dispatch(
    root: &Path,
    directory: &File,
    metadata: &std::fs::Metadata,
    state: &mut State,
    request: Value,
) -> Option<Value> {
    let id = request.get("id").cloned();
    let on_error = |code, message| fault(id.clone().unwrap_or(Value::Null), code, message);
    if request["jsonrpc"] != "2.0"
        || id
            .as_ref()
            .is_some_and(|id| !(id.is_string() || id.is_i64() || id.is_u64()))
    {
        return Some(fault(Value::Null, -32600, "Invalid request"));
    }
    let Some(method) = request["method"].as_str() else {
        return Some(on_error(-32600, "Invalid request"));
    };
    if id.is_none() {
        if method == "notifications/initialized" && matches!(state, State::Initialized) {
            *state = State::Ready;
        }
        return None;
    }
    let result = match method {
        "initialize" if matches!(state, State::Connect) => {
            let params = &request["params"];
            if !params["protocolVersion"].is_string()
                || !params["capabilities"].is_object()
                || !params["clientInfo"]["name"].is_string()
                || !params["clientInfo"]["version"].is_string()
            {
                return Some(on_error(-32602, "Invalid initialize parameters"));
            }
            *state = State::Initialized;
            json!({
                "protocolVersion": VERSION,
                "capabilities": {"tools": {}},
                "serverInfo": {"name":"kvist-krona", "version":env!("CARGO_PKG_VERSION")},
            })
        }
        "ping" => json!({}),
        _ if !matches!(state, State::Ready) => {
            return Some(on_error(-32000, "Server is not initialized"));
        }
        "tools/list" => {
            if !empty_params(&request["params"]) {
                return Some(on_error(-32602, "Invalid tools/list parameters"));
            }
            json!({"tools": queries::definitions()})
        }
        "tools/call" | "krona/document" => {
            let params = &request["params"];
            let found = if !pinned(root, metadata) {
                Err(QueryError::new(
                    "InvalidRevision",
                    "The pinned project directory changed",
                ))
            } else if method == "krona/document" {
                queries::read_document(root, params).map(|data| {
                    json!({
                        "schema_version": 1, "data": data,
                    })
                })
            } else if let Some(name) = params["name"].as_str() {
                if params
                    .as_object()
                    .is_some_and(|p| p.keys().any(|key| key != "name" && key != "arguments"))
                {
                    return Some(on_error(-32602, "Unexpected tools/call parameter"));
                }
                let args = params
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                if !args.is_object() {
                    return Some(on_error(-32602, "Tool arguments must be an object"));
                }
                queries::call(root, directory, name, args)
            } else {
                return Some(on_error(-32602, "Expected a tool name"));
            };
            match found {
                Ok(payload) => json!({"structuredContent": payload, "content": []}),
                Err(error) => json!({
                    "isError": true,
                    "content":[{"type":"text", "text": error.message}],
                    "structuredContent":{"code":error.code,"message":error.message},
                }),
            }
        }
        _ => return Some(on_error(-32601, "Unknown method")),
    };
    id.map(|id| json!({"jsonrpc":"2.0", "id":id, "result":result}))
}

fn empty_params(params: &Value) -> bool {
    params.is_null() || params.as_object().is_some_and(|object| object.is_empty())
}

fn pinned(root: &Path, expected: &std::fs::Metadata) -> bool {
    crate::file_io::open_directory_no_links(root)
        .and_then(|directory: File| directory.metadata())
        .is_ok_and(|actual| actual.dev() == expected.dev() && actual.ino() == expected.ino())
}

fn fault(id: Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc":"2.0", "id":id, "error":{"code":code,"message":message}})
}

fn write(output: &mut impl Write, response: Value) -> io::Result<()> {
    let mut bytes = serde_json::to_vec(&response)?;
    if bytes.len() >= RESPONSE_BYTES {
        bytes = serde_json::to_vec(&fault(
            response["id"].clone(),
            -32001,
            "Response exceeds the frame limit; narrow the query",
        ))?;
    }
    bytes.push(b'\n');
    output.write_all(&bytes)?;
    output.flush()
}
