use std::path::Path;

use super::*;

const PAGE: usize = 4096;

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Inspection {
    ListFiles,
    ReadFile,
    SearchFiles,
}

pub(super) fn public_api(
    sources: &DependencySources,
    operation: Inspection,
    request: &EvidenceRequest,
    redactions: &[String],
) -> Value {
    let (tool, key, value) = match operation {
        Inspection::ListFiles => ("list_files", "prefix", json!(request.prefix)),
        Inspection::ReadFile => (
            "read_file",
            "start_byte",
            json!(request.start_byte.unwrap_or(0)),
        ),
        Inspection::SearchFiles => ("search_files", "query", json!(request.query)),
    };
    let arguments = [(key.to_owned(), value)].into_iter().collect();
    let path = super::super::redact(&request.path, redactions);
    match sources.review_api_page(tool, &request.path, arguments, redactions) {
        Ok(page) if page.outcome == crate::authoring::ReadOutcome::Inspection => {
            json!({"path":path,"content":super::super::redact(&page.content, redactions)})
        }
        Ok(page) => json!({"path":path,"error":super::super::redact(&page.content, redactions)}),
        Err(error) => json!({"path":path,"error":super::super::redact(&error, redactions)}),
    }
}

pub(super) fn inspect(
    evidence: &mut ReviewEvidence,
    operation: Inspection,
    request: &EvidenceRequest,
    redactions: &[String],
) -> Value {
    let path = request.path.as_str();
    if path.len() > PAGE || path.chars().any(char::is_control) {
        return json!({"error":"invalid inspection path"});
    }
    let display = super::super::redact(path, redactions);
    let redact = |text: &str| super::super::redact(text, redactions);
    let error = |message: &str| json!({"path":display,"error":redact(message)});
    let prefix = request.prefix.as_deref().unwrap_or_default();
    let offset = request.start_byte.unwrap_or(0);
    let cursor = request.cursor.unwrap_or(0);
    let valid_query = request.query.as_deref().filter(|query| {
        !query.trim().is_empty() && query.len() <= 256 && !query.chars().any(char::is_control)
    });
    let in_scope = |file: &str| path == "." || Path::new(file).starts_with(path);
    match operation {
        Inspection::ListFiles => {
            let files = evidence
                .files
                .keys()
                .filter(|file| {
                    in_scope(file)
                        && file
                            .rsplit('/')
                            .next()
                            .is_some_and(|name| name.starts_with(prefix))
                })
                .map(|file| json!(redact(file)));
            page(&display, "files", files, cursor)
        }
        Inspection::ReadFile => {
            let Some(text) = evidence.files.get(path) else {
                return error(
                    "not available in this review phase; list `.` and use a returned path",
                );
            };
            if request.start_line.is_some() || request.end_line.is_some() {
                return evidence.excerpt(
                    &EvidenceRequest {
                        path: request.path.clone(),
                        start_line: request.start_line,
                        end_line: request.end_line,
                        query: None,
                        operation: None,
                        start_byte: None,
                        cursor: None,
                        prefix: None,
                    },
                    redactions,
                );
            }
            let text = redact(text);
            if offset > text.len() || !text.is_char_boundary(offset) {
                return error("start_byte must be a valid UTF-8 boundary");
            }
            let mut end = text.len().min(offset.saturating_add(PAGE));
            while !text.is_char_boundary(end) {
                end -= 1;
            }
            json!({
                "path":display, "start_byte":offset,
                "next_byte": (end < text.len()).then_some(end),
                "content":&text[offset..end],
            })
        }

        Inspection::SearchFiles => {
            let Some(query) = valid_query else {
                return error("provide a literal query of at most 256 bytes");
            };
            let matches = evidence
                .files
                .iter()
                .filter(|(file, _)| in_scope(file))
                .flat_map(|(file, text)| {
                    text.lines()
                        .enumerate()
                        .filter(move |(_, line)| line.contains(query))
                        .map(move |(index, _)| json!({"path":redact(file),"line":index + 1}))
                });
            page(&display, "matches", matches, cursor)
        }
    }
}

fn page(
    path: &str,
    key: &'static str,
    entries: impl Iterator<Item = Value>,
    cursor: usize,
) -> Value {
    let mut values = Vec::new();
    let mut bytes = 0;
    let mut more = false;
    for entry in entries.skip(cursor) {
        let cost = entry.to_string().len() + 1;
        if !values.is_empty() && (values.len() == 32 || bytes + cost > PAGE) {
            more = true;
            break;
        }
        bytes += cost;
        values.push(entry);
    }
    json!({"path":path,key:values,"next_cursor":more.then_some(cursor.saturating_add(values.len()))})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comparator_reads_public_api_without_source_or_observer_access() {
        let stage = tempfile::tempdir().unwrap();
        let html = stage.path().join("html");
        std::fs::create_dir_all(html.join("peer")).unwrap();
        std::fs::create_dir_all(html.join("src/peer")).unwrap();
        std::fs::write(html.join("peer/index.html"), "public contract API").unwrap();
        std::fs::write(html.join("src/peer/lib.rs.html"), "private implementation").unwrap();
        let mut sources = DependencySources::default();
        sources.add_public_api(stage).unwrap();
        let mut comparator = ReviewEvidence::new(BTreeMap::new()).with_public_api(&sources);
        let mut observer = ReviewEvidence::new(BTreeMap::new()).with_source_inspection();
        let mut read = |evidence: &mut ReviewEvidence, path: String| {
            evidence.excerpt(
                &serde_json::from_value(json!({"operation":"read_file","path":path})).unwrap(),
                &[],
            )
        };
        let api = format!("{PUBLIC_API_ROOT}/peer/index.html");
        assert!(
            read(&mut comparator, api.clone())["content"]
                .as_str()
                .is_some_and(|text| text.contains("public contract API"))
        );
        assert!(read(&mut observer, api)["error"].is_string());
        assert!(
            read(
                &mut comparator,
                format!("{PUBLIC_API_ROOT}/src/peer/lib.rs.html")
            )["error"]
                .is_string()
        );
        assert!(read(&mut comparator, "src/lib.rs".into())["error"].is_string());
    }

    #[test]
    fn source_inspection_finds_unindexed_files_and_reads_to_end_without_granting_intent() {
        let mut inspect = |evidence: &mut ReviewEvidence, value| {
            evidence.excerpt(
                &serde_json::from_value(value).unwrap(),
                &["do-not-disclose".into()],
            )
        };
        let mut files = (0..40)
            .map(|index| (format!("src/a{index:02}.rs"), "fn item() {}\n".into()))
            .collect::<BTreeMap<_, _>>();
        let contents = format!(
            "{}\nfn tail() {{}}\ndo-not-disclose",
            "\u{03bb}".repeat(4095)
        );
        files.insert("src/z.rs".into(), contents.clone());
        let mut source = ReviewEvidence::new(files).with_source_inspection();
        let list = inspect(&mut source, json!({"operation":"list_files", "path":"."}));
        let next = inspect(
            &mut source,
            json!({"operation":"list_files", "path":".", "cursor":list["next_cursor"]}),
        );
        assert!(
            next["files"]
                .as_array()
                .unwrap()
                .contains(&json!("src/z.rs"))
        );
        let found = inspect(
            &mut source,
            json!({"operation":"search_files","path":"src","query":"fn tail"}),
        );
        assert_eq!(found["matches"][0]["path"], "src/z.rs");
        let mut offset = json!(0);
        let mut complete = String::new();
        while !offset.is_null() {
            let page = inspect(
                &mut source,
                json!({"operation":"read_file","path":"src/z.rs","start_byte":offset}),
            );
            complete.push_str(page["content"].as_str().unwrap());
            offset = page["next_byte"].clone();
        }
        assert_eq!(
            complete,
            crate::presentation::redact(&contents, &["do-not-disclose".into()])
        );
        assert!(
            inspect(
                &mut source,
                json!({"operation":"read_file","path":"REQUIREMENTS.md"})
            )["error"]
                .is_string()
        );
        let mut comparison = ReviewEvidence::new(BTreeMap::new());
        assert!(
            inspect(
                &mut comparison,
                json!({"operation":"list_files","path":"."})
            )["error"]
                .is_string()
        );
    }
}
