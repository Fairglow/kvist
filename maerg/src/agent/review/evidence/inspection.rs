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

pub(super) fn inspect(
    evidence: &ReviewEvidence,
    sources: &DependencySources,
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
    let dependencies = Path::new(path).starts_with(crate::authoring::dependencies::ROOT);
    if dependencies {
        let (name, args) = match operation {
            Inspection::ListFiles => ("list_files", json!({"path":path, "prefix":prefix})),
            Inspection::ReadFile => ("read_file", json!({"path":path, "start_byte":offset})),
            Inspection::SearchFiles => {
                let Some(query) = valid_query else {
                    return error("provide a literal query of at most 256 bytes");
                };
                ("search_files", json!({"path":path,"query":query}))
            }
        };
        let Some(args) = args.as_object() else {
            return error("invalid inspection arguments");
        };
        return match sources.review_inspection(name, path, args.clone(), redactions) {
            Ok(text) => json!({"path":display,"content":redact(&text)}),
            Err(message) => error(&message),
        };
    }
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
                return error("not available in this review phase; list the source index");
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
    fn source_inspection_finds_unindexed_files_and_reads_to_end_without_granting_intent() {
        let inspect = |evidence: &ReviewEvidence, value| {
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
        let source =
            ReviewEvidence::new(files).with_source_inspection(DependencySources::default());
        let list = inspect(&source, json!({"operation":"list_files", "path":"."}));
        let next = inspect(
            &source,
            json!({"operation":"list_files", "path":".", "cursor":list["next_cursor"]}),
        );
        assert!(
            next["files"]
                .as_array()
                .unwrap()
                .contains(&json!("src/z.rs"))
        );
        let found = inspect(
            &source,
            json!({"operation":"search_files","path":"src","query":"fn tail"}),
        );
        assert_eq!(found["matches"][0]["path"], "src/z.rs");
        let mut offset = json!(0);
        let mut complete = String::new();
        while !offset.is_null() {
            let page = inspect(
                &source,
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
                &source,
                json!({"operation":"read_file","path":"REQUIREMENTS.md"})
            )["error"]
                .is_string()
        );
        let comparison = ReviewEvidence::new(BTreeMap::new());
        assert!(
            inspect(&comparison, json!({"operation":"list_files","path":"."}))["error"].is_string()
        );
    }
}
