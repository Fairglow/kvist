use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

use nix::{
    fcntl::{OFlag, openat},
    sys::stat::Mode,
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::{forma, project_state, status, task_commands, task_queue};

const DOC_BYTES: usize = 64 * 1024;
const FILE_PAGE_BYTES: usize = 1024;
const PAGE_DEFAULT: usize = 12;
const PAGE_MAX: usize = 24;

pub(super) struct QueryError {
    pub(super) code: &'static str,
    pub(super) message: String,
}

type Result<T> = std::result::Result<T, QueryError>;

impl QueryError {
    pub(super) fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

fn unavailable() -> QueryError {
    QueryError::new(
        "EvidenceUnavailable",
        "Cannot read complete Maerg evidence; inspect `kvist doctor`",
    )
}

fn invalid(message: &str) -> QueryError {
    QueryError::new("InvalidArguments", message)
}

fn missing(message: &str) -> QueryError {
    QueryError::new("NotFound", message)
}

const SELECTOR: ValueKind = ValueKind::Text;

#[derive(Clone, Copy)]
enum ValueKind {
    Text,
    Limit,
}

fn tool(name: &str, description: &str, fields: &[(&str, ValueKind)], required: &[&str]) -> Value {
    let properties: serde_json::Map<_, _> = fields
        .iter()
        .map(|(name, kind)| {
            (
                (*name).to_owned(),
                match kind {
                    ValueKind::Text => json!({"type":"string","minLength":1,"maxLength":512}),
                    ValueKind::Limit => json!({"type":"integer","minimum":1,"maximum":PAGE_MAX}),
                },
            )
        })
        .collect();
    json!({
        "name":name, "description":description,
        "annotations":{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false},
        "inputSchema":{"type":"object","properties":properties,"required":required,"additionalProperties":false},
        "outputSchema":{"type":"object","properties":{
            "schema_version":{"const":1},"data":{"type":"object"},"next_cursor":{"type":"string"}
        },"required":["schema_version","data"],"additionalProperties":false}
    })
}

pub(crate) fn definitions() -> Vec<Value> {
    let component = ("component", SELECTOR);
    let task = ("task_id", SELECTOR);
    let page = [component, ("limit", ValueKind::Limit), ("cursor", SELECTOR)];
    vec![
        tool(
            "kvist.status",
            "Find component paths, stale or unavailable queues, and task counts. In Krona, \
             prefer Bark for a requested status command. This supplemental lookup inspects the \
             checkout and retained evidence and can take about a minute on a large or busy \
             project. Pass component to narrow the result; limit bounds rows, not work. Follow \
             next_cursor only if more rows are needed.",
            &page,
            &[],
        ),
        tool(
            "kvist.task_get",
            "Inspect the current phase, state, requirements, and dependencies of a known \
             task. Use the exact component path and task ID. Resolving the component can \
             require checkout-wide discovery.",
            &[component, task],
            &["component", "task_id"],
        ),
        tool(
            "kvist.run_get",
            "Inspect retained task activity and checkpoint evidence for one component. \
             Use to reconcile observed progress after a run or interruption; retained \
             evidence does not establish worker liveness. Time depends on checkout size \
             and the retained evidence, even for one component.",
            &[component],
            &["component"],
        ),
        tool(
            "kvist.document_resolve",
            "Resolve a workflow document or section locator to its path and revision. \
             Reads a bounded document without returning its text or opening a view; resolving \
             a component locator can require discovery.",
            &[("locator", SELECTOR)],
            &["locator"],
        ),
        json!({
            "name": "kvist.file_read",
            "description": "Read evidence from a regular project file by relative path when its \
                contents are needed to answer. Returns one bounded byte page; pass next_offset \
                only if more bytes are relevant. One file read, not a checkout scan. Does not \
                open a view or change the file.",
            "annotations": {"readOnlyHint": true, "destructiveHint": false},
            "inputSchema": {"type": "object", "properties": {
                "path": {"type": "string", "minLength": 1, "maxLength": 512},
                "offset": {"type": "integer", "minimum": 0}
            }, "required": ["path"], "additionalProperties": false},
            "outputSchema": {"type":"object", "properties":{
                "schema_version":{"const":1}, "data":{"type":"object"}
            }, "required":["schema_version","data"], "additionalProperties":false}
        }),
        tool(
            "sovra.list",
            "Find tasks awaiting a human decision. Use for decision triage when the task \
             is not yet known; pass component to narrow the result and check whether \
             unavailable queues make the listing incomplete. Inspection time grows with \
             the checkout and its queues.",
            &page,
            &[],
        ),
        tool(
            "sovra.get",
            "Inspect a known paused task by exact component and task ID to explain why \
             it needs a decision. Resolving the component can require checkout-wide discovery. \
             Does not prepare, choose, or apply a resolution.",
            &[component, task],
            &["component", "task_id"],
        ),
        tool(
            "forma.list",
            "Find open architectural proposals and their RFC IDs. Use for proposal \
             triage or to locate an unknown RFC; pass component to narrow the list. \
             Inspection time depends on the proposal collection.",
            &page,
            &[],
        ),
        tool(
            "forma.get",
            "Inspect a known RFC's governance state, revision, and drift. Use to check \
             its current status without returning the proposal body or changing its state. \
             This checks one proposal rather than listing the collection.",
            &[("id", SELECTOR)],
            &["id"],
        ),
    ]
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PageArgs {
    component: Option<String>,
    limit: Option<usize>,
    cursor: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ComponentArgs {
    component: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TaskArgs {
    component: String,
    task_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LocatorArgs {
    locator: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FileArgs {
    path: String,
    #[serde(default)]
    offset: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProposalArgs {
    id: String,
}

fn args<T: DeserializeOwned>(value: Value) -> Result<T> {
    if value
        .as_object()
        .is_some_and(|args| args.values().any(Value::is_null))
    {
        return Err(invalid("Omit optional arguments instead of passing null"));
    }
    serde_json::from_value(value).map_err(|_| invalid("Arguments do not match this tool's schema"))
}

fn valid_selector(text: &str) -> Result<()> {
    if text.is_empty() || text.len() > 512 || text.chars().any(char::is_control) {
        return Err(invalid("Expected a nonempty, bounded selector"));
    }
    Ok(())
}

fn safe_relative(text: &str) -> Result<&Path> {
    valid_selector(text)?;
    if text != "."
        && text
            .split('/')
            .any(|part| part.is_empty() || part == ".." || part == ".")
    {
        return Err(invalid("Use a canonical project-relative selector"));
    }
    Ok(Path::new(text))
}

pub(super) fn call(root: &Path, directory: &File, name: &str, value: Value) -> Result<Value> {
    match name {
        "kvist.status" | "sovra.list" | "forma.list" => {
            let parsed: PageArgs = args(value)?;
            list(root, name, parsed)
        }
        "kvist.task_get" | "sovra.get" => {
            let TaskArgs { component, task_id } = args(value)?;
            valid_selector(&task_id)?;
            let (inspection, component) = inspect_component(root, &component, false)?;
            let queue = queue(&inspection, &component)?;
            let task = task_queue::current_phase(&queue.tasks, &task_id)
                .ok_or_else(|| missing("Task is not in the current queue"))?;
            if name == "sovra.get" && task.status != task_queue::TaskStatus::AwaitingDecision {
                return Err(missing("The task is not awaiting a decision"));
            }
            Ok(data(task_record(&component, task)))
        }
        "kvist.run_get" => {
            let ComponentArgs { component } = args(value)?;
            let (inspection, component) = inspect_component(root, &component, true)?;
            let entry = component_rows(&inspection)?
                .into_iter()
                .next()
                .ok_or_else(unavailable)?;
            if entry["queue_available"] != true {
                return Err(unavailable());
            }
            Ok(data(json!({
                "component": component, "in_progress": entry["in_progress"],
                "checkpoint": entry["checkpoint"], "execution_blocker": entry["execution_blocker"],
                "liveness": "not-confirmed",
            })))
        }
        "kvist.document_resolve" => {
            let LocatorArgs { locator } = args(value)?;
            let (reference, _) = document(root, &locator)?;
            Ok(data(json!(reference)))
        }
        "kvist.file_read" => file_page(directory, args(value)?),
        "forma.get" => {
            let ProposalArgs { id } = args(value)?;
            valid_selector(&id)?;
            let path = forma::proposal_dir(root, &id)
                .map_err(|_| invalid("Expected a canonical RFC ID"))?;
            let record = forma::get_proposal(root, &id).map_err(|_| {
                if path
                    .symlink_metadata()
                    .is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
                {
                    missing("Proposal does not exist")
                } else {
                    unavailable()
                }
            })?;
            Ok(data(json!({
                "proposal_id": record.metadata.proposal_id, "title": record.metadata.title,
                "status": record.metadata.status, "revision": record.metadata.revision,
                "digest": record.metadata.digest, "drift_detected": record.drift_detected,
                "target_components": record.metadata.target_components,
            })))
        }
        _ => Err(missing("Tool is not available in Krona")),
    }
}

fn file_page(root: &File, args: FileArgs) -> Result<Value> {
    let relative = safe_relative(&args.path)?;
    if relative == Path::new(".") {
        return Err(invalid("Specify a regular file within the project"));
    }
    let mut parts = relative.components().peekable();
    let mut directory = root.try_clone().map_err(document_error)?;
    let mut file = loop {
        let part = parts.next().ok_or_else(unavailable)?.as_os_str();
        if parts.peek().is_none() {
            break open_regular(&directory, part)?;
        }
        directory = File::from(
            openat(
                &directory,
                part,
                OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
                Mode::empty(),
            )
            .map_err(|error| document_error(error.into()))?,
        );
    };
    let size = file.metadata().map_err(document_error)?.len();
    if args.offset > size {
        return Err(invalid("Byte offset is beyond the end of the file"));
    }
    file.seek(SeekFrom::Start(args.offset))
        .map_err(document_error)?;
    let mut bytes = Vec::new();
    file.take(FILE_PAGE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(document_error)?;
    let more = bytes.len() > FILE_PAGE_BYTES;
    bytes.truncate(FILE_PAGE_BYTES);
    if more
        && let Err(error) = std::str::from_utf8(&bytes)
        && error.error_len().is_none()
    {
        bytes.truncate(error.valid_up_to());
    }
    let next_offset = more.then(|| args.offset + bytes.len() as u64);
    let (encoding, content) = match std::str::from_utf8(&bytes) {
        Ok(text)
            if !text
                .chars()
                .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\r' | '\t')) =>
        {
            ("utf-8", text.to_owned())
        }
        _ => ("hex", hex::encode(&bytes)),
    };
    Ok(data(json!({
        "path": args.path, "offset": args.offset, "encoding": encoding,
        "content": content, "next_offset": next_offset
    })))
}

fn data(data: Value) -> Value {
    json!({"schema_version":1, "data":data})
}

fn inspect(root: &Path, operational: bool) -> Result<project_state::ProjectInspection> {
    let mut inspection = if operational {
        project_state::inspect(root)
    } else {
        project_state::inspect_artifacts(root)
    }
    .map_err(|_| unavailable())?;
    if inspection.component_root.is_none() {
        let (root, components, reason) =
            project_state::inspect_components(root).map_err(|_| unavailable())?;
        inspection.component_root = root;
        inspection.components = components;
        inspection.discovery_error = reason;
    }
    if inspection.discovery_error.is_some() {
        return Err(unavailable());
    }
    Ok(inspection)
}

fn inspect_component(
    root: &Path,
    component: &str,
    operational: bool,
) -> Result<(project_state::ProjectInspection, PathBuf)> {
    let component = safe_relative(component)?.to_path_buf();
    let mut inspection = inspect(root, operational)?;
    inspection
        .components
        .retain(|entry| entry.path == component);
    if inspection.components.is_empty() {
        return Err(missing(
            "Component was not discovered; use its path from project status",
        ));
    }
    Ok((inspection, component))
}

fn queue(
    inspection: &project_state::ProjectInspection,
    component: &Path,
) -> Result<task_queue::TaskQueue> {
    let path = status::component_directory(inspection, component);
    task_commands::read_queue(&path).map_err(|_| unavailable())
}

fn component_rows(inspection: &project_state::ProjectInspection) -> Result<Vec<Value>> {
    let mut report = status::krona_status_value(inspection);
    match report["summary"]["components"].take() {
        Value::Array(rows) => Ok(rows),
        _ => Err(unavailable()),
    }
}

fn task_record(component: &Path, task: &task_queue::Task) -> Value {
    json!({
        "component":component, "task_id":task.public_id(), "title":task.title,
        "phase":task.phase_label(), "status":task.status, "requirements":task.requirements,
        "depends_on":task.depends_on, "reason":task.blocked_reason.as_ref().and_then(|reason| reason.lines().next()).map(|line| line.chars().take(240).collect::<String>()),
    })
}

fn list(root: &Path, name: &str, args: PageArgs) -> Result<Value> {
    let limit = args.limit.unwrap_or(PAGE_DEFAULT);
    if !(1..=PAGE_MAX).contains(&limit) {
        return Err(invalid("Limit must be between 1 and 24"));
    }
    let component = args.component.as_deref();
    if let Some(component) = component {
        safe_relative(component)?;
    }
    let (mut scope, items) = match name {
        "kvist.status" => {
            let inspection = if let Some(component) = component {
                inspect_component(root, component, true)?.0
            } else {
                inspect(root, true)?
            };
            let rows = component_rows(&inspection)?;
            (
                json!({"project_state":inspection.state.name(),"project_path":root,"complete":rows.iter().all(|row| row["queue_available"] == true)}),
                rows,
            )
        }
        "sovra.list" => {
            let inspection = if let Some(component) = component {
                inspect_component(root, component, false)?.0
            } else {
                inspect(root, false)?
            };
            let mut rows = Vec::new();
            let mut unavailable = Vec::new();
            for entry in &inspection.components {
                match queue(&inspection, &entry.path) {
                    Ok(queue) => rows.extend(
                        task_queue::current_phases(&queue.tasks)
                            .into_iter()
                            .filter(|task| task.status == task_queue::TaskStatus::AwaitingDecision)
                            .map(|task| task_record(&entry.path, task)),
                    ),
                    Err(error) if component.is_some() => return Err(error),
                    Err(_) => unavailable.push(&entry.path),
                }
            }
            (
                json!({"component":component,"complete":unavailable.is_empty(),"unavailable":unavailable}),
                rows,
            )
        }
        "forma.list" => {
            let rows = forma::list_proposals(
                root,
                &forma::ListFilter {
                    component: args.component.clone(),
                    ..forma::ListFilter::default()
                },
            )
            .map_err(|_| unavailable())?
            .into_iter()
            .map(|summary| json!(summary))
            .collect();
            (json!({"component":component}), rows)
        }
        _ => return Err(missing("Unknown list projection")),
    };
    let digest = hex::encode(Sha256::digest(
        serde_json::to_vec(&(name, component, &scope, &items)).map_err(|_| unavailable())?,
    ));
    let start = match args.cursor.as_deref() {
        None => 0,
        Some(cursor) => cursor
            .split_once(':')
            .and_then(|(previous, offset)| {
                (previous == digest)
                    .then(|| offset.parse::<usize>().ok())
                    .flatten()
            })
            .filter(|start| *start > 0 && *start < items.len())
            .ok_or_else(|| {
                QueryError::new(
                    "StaleCursor",
                    "List changed or cursor is invalid; restart with the first page",
                )
            })?,
    };
    let end = start.saturating_add(limit).min(items.len());
    scope["total_count"] = json!(items.len());
    scope["items"] = json!(&items[start..end]);
    let mut result = data(scope);
    if end < items.len() {
        result["next_cursor"] = json!(format!("{digest}:{end}"));
    }
    Ok(result)
}

#[derive(Serialize)]
struct DocumentReference {
    locator: String,
    canonical_path: PathBuf,
    revision: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    section_anchor: Option<String>,
}

pub(super) fn read_document(root: &Path, value: &Value) -> Result<Value> {
    let LocatorArgs { locator } = args(value.clone())?;
    let (reference, markdown) = document(root, &locator)?;
    Ok(json!({"reference":reference, "markdown":markdown}))
}

pub(crate) fn open_local(root: &Path, locator: &str) -> io::Result<skott::krona::LocalDocument> {
    let query = |error: QueryError| io::Error::other(error.message);
    valid_selector(locator).map_err(query)?;
    let (locator, frozen) = if let Some((locator, commit)) = locator.rsplit_once("@sha256:") {
        if commit.len() != 64 || !commit.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(io::Error::other(
                "Expected a 64-digit document SHA-256 revision",
            ));
        }
        (locator, Some(commit))
    } else {
        (locator, None)
    };
    let (identity, name, text, format) = if let Some(path) =
        locator.strip_prefix("session:protected:")
    {
        let path = safe_relative(path).map_err(query)?;
        let file = protected_session(root, path)?;
        let text = display_text(file)?;
        let (identity, _, text, _) = resolve_local_text(
            format!("session:protected:{}", path.display()).into(),
            text,
            None,
            frozen,
        )?;
        (
            identity,
            PathBuf::from(format!(
                "Recorded protected Skott session · {}",
                path.file_name().unwrap_or_default().to_string_lossy()
            )),
            text,
            Some(blad::InputFormat::parse("json").map_err(io::Error::other)?),
        )
    } else if let Some(id) = locator.strip_prefix("session:") {
        let id = id.strip_prefix("session-").unwrap_or(id);
        let text = display_text(skott::session_log::retained_transcript(root, id)?)?;
        let (identity, _, text, _) =
            resolve_local_text(format!("session:{id}").into(), text, None, frozen)?;
        (
            identity,
            PathBuf::from(format!("Recorded Skott history · session-{id}.log")),
            text,
            Some(blad::InputFormat::parse("log").map_err(io::Error::other)?),
        )
    } else if locator.starts_with("RFC-") && !locator.contains('/') {
        let (id, anchor) = locator
            .split_once('#')
            .map_or((locator, None), |(id, anchor)| (id, Some(anchor)));
        let directory = forma::proposal_dir(root, id).map_err(io::Error::other)?;
        let path = directory
            .strip_prefix(root)
            .map_err(io::Error::other)?
            .join("proposal.md");
        let directory = crate::file_io::open_directory_no_links(&directory)?;
        let text = display_text(open_regular(&directory, "proposal.md".as_ref()).map_err(query)?)?;
        resolve_local_text(path, text, anchor, frozen)?
    } else if locator.split('#').next().is_some_and(|path| {
        path.strip_prefix("docs/decisions/")
            .is_some_and(|id| id.len() == 4 && id.bytes().all(|ch| ch.is_ascii_digit()))
    }) {
        let (target, anchor) = locator
            .split_once('#')
            .map_or((locator, None), |(target, anchor)| (target, Some(anchor)));
        let (reference, text) = document(root, target).map_err(query)?;
        validate_display_text(&text)?;
        resolve_local_text(reference.canonical_path, text, anchor, frozen)?
    } else {
        let (target, anchor) = locator
            .split_once('#')
            .map_or((locator, None), |(target, anchor)| (target, Some(anchor)));
        let path = safe_relative(target).map_err(query)?;
        let full = root.join(path);
        let parent = full
            .parent()
            .ok_or_else(|| io::Error::other("Expected an in-scope file"))?;
        let name = path
            .file_name()
            .ok_or_else(|| io::Error::other("Expected an in-scope file"))?;
        let directory = crate::file_io::open_directory_no_links(parent)?;
        let text = display_text(open_regular(&directory, name).map_err(query)?)?;
        resolve_local_text(path.to_owned(), text, anchor, frozen)?
    };
    Ok(skott::krona::LocalDocument {
        identity,
        name,
        text,
        format,
    })
}

pub(crate) fn protected_session(root: &Path, path: &Path) -> io::Result<File> {
    let invalid = || {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "Not a scoped protected Skott session",
        )
    };
    let parent = path
        .parent()
        .filter(|parent| parent.ends_with(".kvist/runs"))
        .ok_or_else(invalid)?;
    if path
        .components()
        .any(|part| !matches!(part, std::path::Component::Normal(_)))
    {
        return Err(invalid());
    }
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(invalid)?;
    let id = name
        .strip_suffix(".events.jsonl")
        .filter(|id| !id.is_empty())
        .ok_or_else(invalid)?;
    let directory = crate::file_io::open_directory_no_links(&root.join(parent))?;
    let mut file = open_regular(&directory, name.as_ref()).map_err(|error| {
        let kind = if error.code == "NotFound" {
            io::ErrorKind::NotFound
        } else {
            io::ErrorKind::InvalidData
        };
        io::Error::new(kind, error.message)
    })?;
    let metadata = file.metadata()?;
    if metadata.mode() & 0o077 != 0
        || metadata.uid() != nix::unistd::geteuid().as_raw()
        || metadata.nlink() != 1
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Protected Skott session is not private",
        ));
    }
    let mut header = String::new();
    io::BufRead::read_line(
        &mut io::BufReader::new(file.by_ref().take(16 * 1024)),
        &mut header,
    )?;
    let header: Value = serde_json::from_str(&header).map_err(|_| invalid())?;
    if header["schema_version"] != 1
        || header["sequence"] != 1
        || header["run_id"] != format!("kvist-{}", super::journal::digest(id.as_bytes()))
        || header["event"]["type"] != "run_start"
        || header["event"]["data"]["host"] != "kvist"
        || header["event"]["data"]["canonical_evidence"] != false
        || header["event"]["data"]["execution_scope"] != "protected_task"
    {
        return Err(invalid());
    }
    file.rewind()?;
    Ok(file)
}

fn resolve_local_text(
    path: PathBuf,
    text: String,
    anchor: Option<&str>,
    frozen: Option<&str>,
) -> io::Result<(String, PathBuf, String, Option<blad::InputFormat>)> {
    let mut identity = path.display().to_string();
    if let Some(revision) = frozen {
        if !revision.eq_ignore_ascii_case(&super::journal::digest(text.as_bytes())) {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "Requested document revision is not available",
            ));
        }
        identity.push_str(&format!("@sha256:{}", revision.to_ascii_lowercase()));
    }
    let text = if let Some(anchor) = anchor {
        identity.push('#');
        identity.push_str(anchor);
        section(&text, anchor).map_err(|error| io::Error::other(error.message))?
    } else {
        text
    };
    Ok((identity, path, text, None))
}

fn display_text(file: File) -> io::Result<String> {
    let mut bytes = Vec::new();
    file.take(DOC_BYTES as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > DOC_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::FileTooLarge,
            "Document exceeds the 64 KiB workspace viewport source limit; use standalone Blad",
        ));
    }
    let text = String::from_utf8(bytes)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "Document is not UTF-8 text"))?;
    validate_display_text(&text)?;
    Ok(text)
}

fn validate_display_text(text: &str) -> io::Result<()> {
    if text
        .chars()
        .any(|ch| ch.is_control() && !matches!(ch, '\t' | '\r' | '\n'))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Binary or terminal-control content cannot be displayed",
        ));
    }
    Ok(())
}

fn document(root: &Path, locator: &str) -> Result<(DocumentReference, String)> {
    let (target, anchor) = match locator.split_once('#') {
        Some((target, anchor))
            if !anchor.is_empty()
                && anchor.len() <= 128
                && anchor
                    .chars()
                    .all(|ch| ch.is_alphanumeric() || matches!(ch, '-' | '_')) =>
        {
            (target, Some(anchor))
        }
        Some(_) => return Err(invalid("Expected a Markdown heading anchor")),
        None => (locator, None),
    };
    let path = safe_relative(target)?;
    let relative = if target.starts_with("RFC-") {
        forma::validate_proposal_id(target).map_err(|_| invalid("Expected a canonical RFC ID"))?;
        Path::new(".kvist/proposals").join(path).join("proposal.md")
    } else if let Some(id) = target
        .strip_prefix("docs/decisions/")
        .filter(|id| id.len() == 4 && id.bytes().all(|b| b.is_ascii_digit()))
    {
        let directory = root.join("docs/decisions");
        crate::file_io::open_directory_no_links(&directory).map_err(document_error)?;
        let prefix = format!("{id}-");
        let mut found = None;
        for entry in directory.read_dir().map_err(document_error)? {
            let name = entry.map_err(document_error)?.file_name();
            if name
                .to_str()
                .is_some_and(|name| name.starts_with(&prefix) && name.ends_with(".md"))
                && found.replace(name).is_some()
            {
                return Err(invalid("More than one ADR has that ID"));
            }
        }
        Path::new("docs/decisions").join(found.ok_or_else(|| missing("ADR does not exist"))?)
    } else if matches!(target, "VISION.md" | "ARCHITECTURE.md" | "ROOT_CONTRACT.md") {
        path.to_path_buf()
    } else {
        let (component, file) = target.rsplit_once('/').unwrap_or((".", target));
        if !matches!(
            file,
            "REQUIREMENTS.md" | "CONTRACT.md" | "DESIGN.md" | "IMPL.md"
        ) {
            return Err(invalid(
                "Use a root or component workflow document, ADR number, or RFC ID",
            ));
        }
        let (inspection, component) = inspect_component(root, component, false)?;
        status::component_directory(&inspection, &component)
            .strip_prefix(root)
            .map_err(|_| unavailable())?
            .join(file)
    };
    let full = root.join(&relative);
    let parent = full.parent().ok_or_else(unavailable)?;
    let filename = full.file_name().ok_or_else(unavailable)?;
    let directory = crate::file_io::open_directory_no_links(parent).map_err(document_error)?;
    let file = open_regular(&directory, filename)?;
    let mut text = String::new();
    file.take(DOC_BYTES as u64 + 1)
        .read_to_string(&mut text)
        .map_err(document_error)?;
    if text.len() > DOC_BYTES {
        return Err(QueryError::new(
            "EvidenceUnavailable",
            "Document exceeds the 64 KiB workspace viewport source limit; use `kvist view`",
        ));
    }
    let revision = hex::encode(Sha256::digest(text.as_bytes()));
    if let Some(anchor) = anchor {
        text = section(&text, anchor)?;
    }
    Ok((
        DocumentReference {
            locator: locator.to_owned(),
            canonical_path: relative,
            revision,
            section_anchor: anchor.map(str::to_owned),
        },
        text,
    ))
}

fn open_regular(directory: &File, filename: &std::ffi::OsStr) -> Result<File> {
    let file = File::from(
        openat(
            directory,
            filename,
            OFlag::O_RDONLY | OFlag::O_NOFOLLOW | OFlag::O_NONBLOCK | OFlag::O_CLOEXEC,
            Mode::empty(),
        )
        .map_err(|error| document_error(error.into()))?,
    );
    if !file.metadata().map_err(document_error)?.is_file() {
        return Err(unavailable());
    }
    Ok(file)
}

fn section(text: &str, anchor: &str) -> Result<String> {
    let lines = crate::markdown_structure::scan(text);
    let mut found = None;
    for (index, line) in lines.iter().enumerate() {
        let Some(level) = line.heading else {
            continue;
        };
        let heading = line.text.trim_start()[level..]
            .trim()
            .trim_end_matches('#')
            .trim();
        let slug: String = heading
            .chars()
            .flat_map(char::to_lowercase)
            .filter_map(|ch| {
                if ch.is_whitespace() {
                    Some('-')
                } else if ch.is_alphanumeric() || matches!(ch, '-' | '_') {
                    Some(ch)
                } else {
                    None
                }
            })
            .collect();
        if slug == anchor && found.replace((index, level)).is_some() {
            return Err(invalid(
                "More than one heading has that anchor; open the whole document",
            ));
        }
    }
    let (index, level) = found.ok_or_else(|| missing("Document heading does not exist"))?;
    let end = lines
        .iter()
        .enumerate()
        .skip(index + 1)
        .find(|(_, line)| line.heading.is_some_and(|next| next <= level))
        .map_or(lines.len(), |(index, _)| index);
    Ok(lines[index..end]
        .iter()
        .map(|line| line.text)
        .collect::<Vec<_>>()
        .join("\n"))
}

fn document_error(error: io::Error) -> QueryError {
    if error.kind() == io::ErrorKind::NotFound {
        missing("Document does not exist")
    } else {
        unavailable()
    }
}
