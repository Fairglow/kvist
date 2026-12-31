use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom},
    os::unix::fs::MetadataExt,
    path::{Component, Path, PathBuf},
    sync::Arc,
};

use nix::{
    fcntl::{OFlag, open},
    sys::stat::Mode,
};
use sav::ToolIntent;
use serde_json::{Map, Value};

use super::{
    EXCLUDED_READ_DIRS, ListScan, MAX_CONTENT_BYTES, MAX_LIST_ENTRIES, ReadOutcome, ReadRecord,
    render_file_page, search,
};

pub(crate) const ROOT: &str = "/workspace/dependencies";
pub(crate) const PUBLIC_API: &str = "public-api";
pub(crate) const PUBLIC_API_ROOT: &str = "/workspace/dependencies/public-api";
pub(crate) const BENCHMARKS: &str = "benchmarks";
const LOCAL: &str = "cargo-local";
pub(super) const MAX_SOURCE_PAGE_BYTES: u64 = 4096;

#[derive(Clone, Default)]
pub(crate) struct DependencySources(BTreeMap<&'static str, Arc<SourceRoot>>);

struct SourceRoot {
    directory: File,
    packages: Option<BTreeSet<PathBuf>>,
    _retained: Option<tempfile::TempDir>,
}

impl DependencySources {
    pub(crate) fn select(
        project: &Path,
        cancellation: &sav::CancellationToken,
        admission: Option<(
            &crate::config::SandboxConfig,
            crate::vendor_command::ProtectedCargoAdmission<'_>,
        )>,
    ) -> crate::Result<Self> {
        let mut roots = BTreeMap::new();
        for path in
            crate::language_vendoring::dependency_source_paths(project, cancellation, admission)?
        {
            match open_root(&path.directory) {
                Ok(directory) => {
                    roots.insert(
                        path.alias,
                        Arc::new(SourceRoot {
                            directory,
                            packages: path.packages,
                            _retained: None,
                        }),
                    );
                }
                Err(error) if path.optional && error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => {
                    return Err(crate::KvistError::VendoringUnavailable {
                        path: format!("{ROOT}/{}", path.alias),
                        reason: format!(
                            "cannot open local dependency sources read-only: {error}; inspect or provision the locked installation with `kvist vendor` on the host"
                        ),
                    });
                }
            }
        }
        Ok(Self(roots))
    }

    pub(crate) fn add_local(
        &mut self,
        config: &crate::config::SandboxConfig,
        source: crate::sandbox::TaskSource<'_>,
    ) -> crate::Result<()> {
        let paths = crate::sandbox::local_cargo_source_paths(config, source)?;
        if !paths.is_empty() {
            self.insert(LOCAL, source.project_dir, Some(paths), None)?;
        }
        Ok(())
    }

    /// Expose the top-level `benchmarks/<component>/` area read-only.
    ///
    /// Benchmarks live outside the component directory, at the project
    /// root, so they are not reachable through the component-rooted read
    /// paths. Developers, reviewers, and repair workers get the same
    /// read-only broker view as dependency sources; the area is
    /// optional, so a project without one is unaffected. Writes are not
    /// granted here: benchmark authoring remains a component task over
    /// the component's own `benches/` until a project-level writable
    /// grant exists.
    pub(crate) fn add_benchmarks(&mut self, source: crate::sandbox::TaskSource<'_>) {
        let Some(name) = source
            .component_dir
            .file_name()
            .and_then(|name| name.to_str())
        else {
            return;
        };
        let directory = source.project_dir.join("benchmarks").join(name);
        if !directory.is_dir() {
            return;
        }
        let _ = self.insert(BENCHMARKS, &directory, None, None);
    }

    pub(crate) fn add_public_api(&mut self, staging: tempfile::TempDir) -> crate::Result<()> {
        self.insert(
            PUBLIC_API,
            &staging.path().join("html"),
            None,
            Some(staging),
        )
    }

    /// Expose a retained, lock-bound public-API Rustdoc view (produced by
    /// `kvist vendor`) read-only, without copying it. The view contains
    /// generated HTML only; generated source pages were removed at
    /// generation time, so documentation stays available in scopes that
    /// must not see dependency source.
    pub(crate) fn add_retained_public_api(&mut self, view: &Path) -> crate::Result<()> {
        self.insert(PUBLIC_API, view, None, None)
    }

    fn insert(
        &mut self,
        alias: &'static str,
        root: &Path,
        packages: Option<BTreeSet<PathBuf>>,
        retained: Option<tempfile::TempDir>,
    ) -> crate::Result<()> {
        let directory =
            open_root(root).map_err(|error| crate::KvistError::VendoringUnavailable {
                path: format!("{ROOT}/{alias}"),
                reason: format!("cannot open the approved read-only view: {error}"),
            })?;
        self.0.insert(
            alias,
            Arc::new(SourceRoot {
                directory,
                packages,
                _retained: retained,
            }),
        );
        Ok(())
    }

    pub(super) fn for_scope(&self, flat_contract_suite: bool) -> Cow<'_, Self> {
        if flat_contract_suite {
            Cow::Owned(Self(
                self.0
                    .get(PUBLIC_API)
                    .map(|root| (PUBLIC_API, Arc::clone(root)))
                    .into_iter()
                    .collect(),
            ))
        } else {
            Cow::Borrowed(self)
        }
    }

    pub(crate) fn aliases(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.0.keys().copied()
    }

    pub(super) fn contains(&self, raw: &str) -> bool {
        !self.0.is_empty() && Path::new(raw).starts_with(ROOT)
    }

    pub(super) fn inspect(
        &self,
        intent: &ToolIntent,
        args: &Map<String, Value>,
        raw: &str,
        budget: &mut search::Budget,
    ) -> Result<ReadRecord, String> {
        self.inspect_with_redactions(intent, args, raw, budget, &[])
    }

    pub(crate) fn review_api_page(
        &self,
        tool: &str,
        path: &str,
        arguments: Map<String, Value>,
        redactions: &[String],
    ) -> Result<ReadRecord, String> {
        if !Path::new(path).starts_with(PUBLIC_API_ROOT) {
            return Err("only public Rustdoc HTML is available through this lookup".into());
        }
        self.inspect_with_redactions(
            &ToolIntent {
                id: "review-api".into(),
                provider_id: None,
                name: tool.into(),
                arguments: Value::Null,
            },
            &arguments,
            path,
            &mut search::Budget::default(),
            redactions,
        )
    }

    fn inspect_with_redactions(
        &self,
        intent: &ToolIntent,
        args: &Map<String, Value>,
        raw: &str,
        budget: &mut search::Budget,
        redactions: &[String],
    ) -> Result<ReadRecord, String> {
        if raw.len() > 4096 {
            return Err("dependency path exceeds the 4096-byte path bound".into());
        }
        let mut path = Path::new(raw)
            .strip_prefix(ROOT)
            .map_err(|_| "not a dependency source alias")?
            .components();
        let record = |path: String, outcome, content| ReadRecord {
            call_id: intent.id.clone(),
            tool: intent.name.clone(),
            path,
            content,
            outcome,
        };
        let prefix = args
            .get("prefix")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let Some(first) = path.next() else {
            if intent.name != "list_files" {
                return Err(
                    "list the dependency root first, then select a source directory".into(),
                );
            }
            let content = render_listing(
                self.aliases()
                    .filter(|alias| alias.starts_with(prefix))
                    .map(|alias| format!("{ROOT}/{alias}/")),
            );
            return Ok(record(ROOT.into(), ReadOutcome::Inspection, content));
        };
        let Component::Normal(alias) = first else {
            return Err("dependency paths must not contain `..`".into());
        };
        let alias = alias.to_str().ok_or("dependency alias must be UTF-8")?;
        let Some(root) = self.0.get(alias) else {
            return Ok(record(
                ROOT.into(),
                ReadOutcome::Failed,
                format!(
                    "Dependency source location is unavailable; list `{ROOT}` for available locations."
                ),
            ));
        };
        let mut relative = PathBuf::new();
        for part in path {
            let Component::Normal(name) = part else {
                return Err("dependency paths must not contain `..`".into());
            };
            let name = name.to_str().ok_or("dependency path must be UTF-8")?;
            if !source_entry(name) {
                return Err("this path is outside the dependency source view".into());
            }
            relative.push(name);
        }
        let mut label = format!("{ROOT}/{alias}");
        if !relative.as_os_str().is_empty() {
            label.push('/');
            label.push_str(relative.to_str().ok_or("dependency path must be UTF-8")?);
        }
        let allowed = |path: &str, meta: &fs::Metadata| permitted_entry(alias, path, meta);
        if let Some(packages) = &root.packages
            && !relative.ancestors().any(|path| packages.contains(path))
        {
            let children = packages
                .range(relative.clone()..)
                .take_while(|path| path.starts_with(&relative))
                .filter_map(|path| path.strip_prefix(&relative).ok()?.components().next())
                .map(|name| name.as_os_str().to_string_lossy())
                .collect::<BTreeSet<_>>();
            if children.is_empty() {
                return Err("dependency path does not belong to a locked package".into());
            }
            if intent.name != "list_files" {
                return Ok(record(
                    label,
                    ReadOutcome::Failed,
                    "List this directory and select a locked package before reading or searching."
                        .into(),
                ));
            }
            return Ok(record(
                label.clone(),
                ReadOutcome::Inspection,
                render_listing(
                    children
                        .into_iter()
                        .filter(|name| name.starts_with(prefix))
                        .map(|name| {
                            format!("{label}/{name}{}", if alias == LOCAL { "" } else { "/" })
                        }),
                ),
            ));
        }
        let mut node = root
            .directory
            .try_clone()
            .map_err(|error| error.to_string())?;
        let mut opened_path = format!("{ROOT}/{alias}");
        for name in relative.components() {
            opened_path.push('/');
            opened_path.push_str(name.as_os_str().to_str().ok_or("path must be UTF-8")?);
            match search::child(&node, name.as_os_str()) {
                Ok(child)
                    if allowed(&opened_path, &child.metadata().map_err(|e| e.to_string())?) =>
                {
                    node = child;
                }
                Ok(_) => {
                    return Err(
                        "entry is outside the approved read-only view (including symbolic links)"
                            .into(),
                    );
                }
                Err(error) => {
                    return Ok(record(
                        label,
                        ReadOutcome::Failed,
                        format!(
                            "Cannot open dependency source: {error}. Check the path with `list_files`."
                        ),
                    ));
                }
            }
        }
        match intent.name.as_str() {
            "read_file" => {
                if let Some(offset) = args.get("start_byte").and_then(Value::as_u64) {
                    let limit = args
                        .get("max_bytes")
                        .and_then(Value::as_u64)
                        .unwrap_or(MAX_SOURCE_PAGE_BYTES);
                    return Ok(match read_source_page(&node, offset, limit, redactions) {
                        Ok(text) => record(label, ReadOutcome::Inspection, text),
                        Err(error) => record(label, ReadOutcome::Failed, error),
                    });
                }
                Ok(match read_source(&node) {
                    Ok(text) => render_file_page(intent, args, label, &text),
                    Err(error) => record(label, ReadOutcome::Failed, error),
                })
            }
            "list_files" => {
                let (outcome, content) = list_sources(&node, &label, prefix, allowed);
                Ok(record(label, outcome, content))
            }
            "search_files" => {
                search::in_node(&node, label, intent, args, budget, redactions, allowed)
            }
            _ => Err("dependency sources support only read, list and search".into()),
        }
    }
}

fn source_entry(name: &str) -> bool {
    !EXCLUDED_READ_DIRS.contains(&name) && !name.chars().any(char::is_control)
}

fn permitted_entry(alias: &str, path: &str, meta: &fs::Metadata) -> bool {
    let path = Path::new(path);
    if meta.is_symlink() || (!meta.is_file() && !meta.is_dir()) {
        return false;
    }
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    if !source_entry(name) {
        return false;
    }
    match alias {
        PUBLIC_API => {
            Path::new(PUBLIC_API_ROOT).join("src") != path
                && !name.starts_with('.')
                && (meta.is_dir()
                    || (meta.nlink() == 1
                        && name.ends_with(".html")
                        && !name.ends_with(".rs.html")))
        }
        LOCAL => {
            !name.starts_with('.')
                && !matches!(
                    name,
                    "REQUIREMENTS.md"
                        | "CONTRACT.md"
                        | "DESIGN.md"
                        | "TODOS.yaml"
                        | "IMPL.md"
                        | "kvist.toml"
                        | "skott.toml"
                )
                && (!meta.is_file() || meta.nlink() == 1)
        }
        _ => true,
    }
}

fn open_root(path: &Path) -> io::Result<File> {
    if !path.is_absolute() || path == Path::new("/") {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid dependency root",
        ));
    }
    let mut directory = File::from(open(
        Path::new("/"),
        search::FLAGS | OFlag::O_DIRECTORY,
        Mode::empty(),
    )?);
    for part in path.components() {
        match part {
            Component::Normal(name) => {
                directory = search::child_directory(&directory, name)?;
            }
            Component::RootDir => {}
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "invalid dependency root",
                ));
            }
        }
    }
    Ok(directory)
}

fn read_error(error: io::Error) -> String {
    format!("Cannot read dependency source: {error}")
}

fn regular_source(node: &File) -> Result<(File, u64), String> {
    let metadata = node.metadata().map_err(read_error)?;
    if !metadata.is_file() {
        return Err(
            "Select a regular dependency source file; use `list_files` for directories.".into(),
        );
    }
    let file = File::open(search::descriptor_path(node)).map_err(read_error)?;
    Ok((file, metadata.len()))
}

fn read_source(node: &File) -> Result<String, String> {
    const LARGE: &str = "Dependency file exceeds the line-read limit. Read it in pages starting with `start_byte: 0`.";
    let (file, len) = regular_source(node)?;
    if len > MAX_CONTENT_BYTES as u64 {
        return Err(LARGE.into());
    }
    let mut bytes = Vec::new();
    file.take(MAX_CONTENT_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(read_error)?;
    if bytes.len() > MAX_CONTENT_BYTES {
        return Err(LARGE.into());
    }
    String::from_utf8(bytes).map_err(|_| "Dependency file is not UTF-8 text.".into())
}

fn read_source_page(
    node: &File,
    start: u64,
    limit: u64,
    redactions: &[String],
) -> Result<String, String> {
    let (mut file, len) = regular_source(node)?;
    if start > len {
        return Err(format!(
            "Dependency byte offset exceeds the file size ({len})."
        ));
    }
    let overlap = redactions
        .iter()
        .map(|secret| secret.len().saturating_sub(1))
        .max()
        .unwrap_or(0) as u64;
    let window_start = start.saturating_sub(overlap);
    let window_end = len.min(start.saturating_add(limit).saturating_add(overlap));
    file.seek(SeekFrom::Start(window_start))
        .map_err(read_error)?;
    let mut window = Vec::new();
    file.take(window_end - window_start)
        .read_to_end(&mut window)
        .map_err(read_error)?;
    let page_start = (start - window_start) as usize;
    let bytes = window
        .get(page_start..)
        .ok_or("Dependency file changed while it was read; retry the inspection.")?;
    let bytes = &bytes[..bytes.len().min(limit as usize)];
    let mut text = match std::str::from_utf8(bytes) {
        Ok(text) => text,
        Err(error)
            if error.error_len().is_none()
                && error.valid_up_to() > 0
                && start + (bytes.len() as u64) < len =>
        {
            std::str::from_utf8(&bytes[..error.valid_up_to()]).map_err(|error| error.to_string())?
        }
        Err(_) => {
            return Err(
                "Not UTF-8 text at this offset; start at 0 or use the returned next offset.".into(),
            );
        }
    };
    let next = start + text.len() as u64;
    let masked;
    if !redactions.is_empty() {
        // Mask before slicing, including values that straddle a page boundary.
        // Keep byte offsets relative to the underlying UTF-8 file.
        let mut page = text.as_bytes().to_vec();
        let page_end = page_start + page.len();
        for secret in redactions.iter().filter(|secret| !secret.is_empty()) {
            for (index, bytes) in window.windows(secret.len()).enumerate() {
                if bytes == secret.as_bytes() {
                    let begin = index.max(page_start);
                    let end = (index + secret.len()).min(page_end);
                    if begin < end {
                        page[begin - page_start..end - page_start].fill(b'*');
                    }
                }
            }
        }
        masked = String::from_utf8(page).map_err(|error| error.utf8_error().to_string())?;
        text = &masked;
    }
    let continuation = if next < len {
        format!(" — continue with `start_byte: {next}`")
    } else {
        String::new()
    };
    Ok(format!(
        "Source bytes {start}..{next} of {len}{continuation}\n{text}"
    ))
}

fn render_listing(entries: impl IntoIterator<Item = String>) -> String {
    let mut entries = entries.into_iter();
    let mut output = entries
        .by_ref()
        .take(MAX_LIST_ENTRIES)
        .collect::<Vec<_>>()
        .join("\n");
    if entries.next().is_some() {
        output.push_str("\nListing truncated; use a narrower path or a filename prefix.");
    }
    if output.is_empty() {
        output.push_str("No source entries here.");
    }
    output
}

fn list_sources(
    node: &File,
    label: &str,
    prefix: &str,
    allowed: impl Fn(&str, &fs::Metadata) -> bool,
) -> (ReadOutcome, String) {
    let mut scan = ListScan::new();
    let entries = (|| -> Result<_, super::ListError> {
        let mut entries = Vec::new();
        let dir = fs::read_dir(search::descriptor_path(node)).map_err(super::ListError::Io)?;
        for entry in dir {
            scan.check_time()?;
            if scan.visit().is_err() {
                scan.truncated = true;
                break;
            }

            let entry = entry.map_err(super::ListError::Io)?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            if !source_entry(name) || !name.starts_with(prefix) {
                continue;
            }
            let path = format!("{label}/{name}");
            let opened = search::child(node, name.as_ref()).map_err(super::ListError::Io)?;
            let meta = opened.metadata().map_err(super::ListError::Io)?;
            if allowed(&path, &meta) {
                entries.push(format!("{path}{}", if meta.is_dir() { "/" } else { "" }));
            }
        }
        entries.sort_unstable();
        Ok(entries)
    })();
    match entries {
        Ok(entries) => {
            let mut listing = render_listing(entries);
            if scan.truncated {
                listing.push_str("\nListing reached its scan limit; use a narrower path.");
            }
            (ReadOutcome::Inspection, listing)
        }
        Err(super::ListError::TimedOut) => (
            ReadOutcome::TimedOut,
            "Dependency directory listing exceeded its time limit.".into(),
        ),
        Err(error) => (
            ReadOutcome::Failed,
            match error {
                super::ListError::Io(error) => format!("Cannot list dependency sources: {error}"),
                _ => "Dependency directory listing exceeded its scan limit.".into(),
            },
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::authoring::{BrokerPolicy, authorize_turn_with_context};
    use serde_json::json;
    use std::os::unix::fs::symlink;

    fn tool(name: &str, arguments: Value) -> ToolIntent {
        ToolIntent {
            id: name.into(),
            provider_id: None,
            name: name.into(),
            arguments,
        }
    }

    #[test]
    fn public_api_broker_exposes_html_but_not_sources_by_any_read_tool() {
        let stage = tempfile::tempdir().unwrap();
        let html = stage.path().join("html");
        fs::create_dir_all(html.join("crate_name")).unwrap();
        fs::create_dir_all(html.join("src/crate_name")).unwrap();
        fs::write(
            html.join("crate_name/index.html"),
            "<a href='../src/crate_name/lib.rs.html'>Source</a>\n<pre>pub fn example()</pre>",
        )
        .unwrap();
        fs::write(
            html.join("src/crate_name/lib.rs.html"),
            "private_body_marker",
        )
        .unwrap();
        fs::hard_link(
            html.join("src/crate_name/lib.rs.html"),
            html.join("crate_name/hardlink.html"),
        )
        .unwrap();
        symlink(
            "../src/crate_name/lib.rs.html",
            html.join("crate_name/link.html"),
        )
        .unwrap();
        fs::write(html.join("crate_name/lib.rs"), "private_body_marker").unwrap();
        let registry = tempfile::tempdir().unwrap();
        fs::write(registry.path().join("lib.rs"), "private_body_marker").unwrap();
        let mut sources = DependencySources::default();
        sources
            .insert("cargo-registry", registry.path(), None, None)
            .unwrap();
        sources.add_public_api(stage).unwrap();
        let base = format!("{ROOT}/{PUBLIC_API}");
        let inspect = |name, args: Value, path: &str| {
            sources.inspect(
                &tool(name, args.clone()),
                args.as_object().unwrap(),
                path,
                &mut search::Budget::default(),
            )
        };
        assert_eq!(
            sources.for_scope(false).aliases().collect::<Vec<_>>(),
            ["cargo-registry", PUBLIC_API]
        );
        let flat = sources.for_scope(true);
        assert_eq!(flat.aliases().collect::<Vec<_>>(), [PUBLIC_API]);
        assert_ne!(
            flat.inspect(
                &tool("read_file", json!({})),
                &Map::new(),
                &format!("{ROOT}/cargo-registry/lib.rs"),
                &mut search::Budget::default(),
            )
            .unwrap()
            .outcome,
            ReadOutcome::Inspection,
        );
        let page = format!("{base}/crate_name/index.html");
        assert!(
            inspect("read_file", json!({"start_byte":0}), &page)
                .unwrap()
                .content
                .contains("pub fn example()")
        );
        for path in [
            "src/crate_name/lib.rs.html",
            "crate_name/lib.rs",
            "crate_name/link.html",
            "crate_name/hardlink.html",
            "crate_name/../src/crate_name/lib.rs.html",
        ] {
            assert!(inspect("read_file", json!({}), &format!("{base}/{path}")).is_err());
        }
        let listing = inspect("list_files", json!({}), &base).unwrap();
        assert!(!listing.content.contains("/src"));
        let listing = inspect("list_files", json!({}), &format!("{base}/crate_name")).unwrap();
        assert_eq!(listing.content, page);
        let search = inspect(
            "search_files",
            json!({"query":"private_body_marker"}),
            &base,
        )
        .unwrap();
        assert!(
            search.content.contains("0 matching line(s)"),
            "{}",
            search.content
        );
    }

    /// A retained vendor-generated view is readable without copying, and
    /// black-box (flat) scopes see documentation only — never source.
    #[test]
    fn retained_public_api_is_readable_without_copying_and_docs_only_in_flat_scope() {
        let view = tempfile::tempdir().unwrap();
        fs::create_dir_all(view.path().join("dep_name")).unwrap();
        fs::write(
            view.path().join("dep_name/index.html"),
            "<pre>pub fn retained_example()</pre>\n",
        )
        .unwrap();
        fs::create_dir_all(view.path().join("src/dep_name")).unwrap();
        fs::write(
            view.path().join("src/dep_name/lib.rs.html"),
            "retained_source_marker",
        )
        .unwrap();
        let registry = tempfile::tempdir().unwrap();
        fs::write(registry.path().join("lib.rs"), "retained_source_marker").unwrap();
        let mut sources = DependencySources::default();
        sources
            .insert("cargo-registry", registry.path(), None, None)
            .unwrap();
        sources.add_retained_public_api(view.path()).unwrap();
        let base = format!("{ROOT}/{PUBLIC_API}");
        let inspect = |name, args: Value, path: &str| {
            sources.inspect(
                &tool(name, args.clone()),
                args.as_object().unwrap(),
                path,
                &mut search::Budget::default(),
            )
        };
        let page = format!("{base}/dep_name/index.html");
        assert!(
            inspect("read_file", json!({"start_byte":0}), &page)
                .unwrap()
                .content
                .contains("pub fn retained_example()")
        );
        assert!(
            inspect(
                "read_file",
                json!({}),
                &format!("{base}/src/dep_name/lib.rs.html")
            )
            .is_err()
        );
        let flat = sources.for_scope(true);
        assert_eq!(flat.aliases().collect::<Vec<_>>(), [PUBLIC_API]);
        assert!(
            flat.inspect(
                &tool("read_file", json!({"start_byte":0})),
                &Map::new(),
                &page,
                &mut search::Budget::default(),
            )
            .unwrap()
            .content
            .contains("pub fn retained_example()"),
            "black-box scopes must still read generated documentation"
        );
        assert_ne!(
            flat.inspect(
                &tool("read_file", json!({})),
                &Map::new(),
                &format!("{ROOT}/cargo-registry/lib.rs"),
                &mut search::Budget::default(),
            )
            .unwrap()
            .outcome,
            ReadOutcome::Inspection,
            "black-box scopes must not read dependency source"
        );
    }

    /// Top-level `benchmarks/<component>/` is readable read-only through
    /// the broker for the owning component, and absent areas grant nothing.
    #[test]
    fn benchmarks_alias_exposes_owning_component_area_read_only() {
        let project = tempfile::tempdir().unwrap();
        let component = project.path().join("maerg");
        fs::create_dir_all(&component).unwrap();
        let mut sources = DependencySources::default();
        sources.add_benchmarks(crate::sandbox::TaskSource {
            project_dir: project.path(),
            component_dir: &component,
        });
        assert!(
            !sources.aliases().any(|alias| alias == BENCHMARKS),
            "no benchmarks area yet: no alias"
        );
        let bench = project.path().join("benchmarks/maerg");
        fs::create_dir_all(&bench).unwrap();
        fs::write(bench.join("bench.rs"), "pub fn bench() {}\n").unwrap();
        fs::create_dir_all(project.path().join("benchmarks/other")).unwrap();
        fs::write(
            project.path().join("benchmarks/other/secret.rs"),
            "pub fn secret() {}\n",
        )
        .unwrap();
        sources.add_benchmarks(crate::sandbox::TaskSource {
            project_dir: project.path(),
            component_dir: &component,
        });
        assert!(sources.aliases().any(|alias| alias == BENCHMARKS));
        let page = format!("{ROOT}/{BENCHMARKS}/bench.rs");
        let read = sources
            .inspect(
                &tool("read_file", json!({"start_byte": 0})),
                &Map::new(),
                &page,
                &mut search::Budget::default(),
            )
            .unwrap();
        assert_eq!(read.outcome, ReadOutcome::Inspection);
        assert!(read.content.contains("pub fn bench()"));
        let sibling = sources
            .inspect(
                &tool("read_file", json!({})),
                &Map::new(),
                &format!("{ROOT}/{BENCHMARKS}/secret.rs"),
                &mut search::Budget::default(),
            )
            .unwrap();
        assert_ne!(
            sibling.outcome,
            ReadOutcome::Inspection,
            "a sibling component's benchmarks must not be readable: {sibling:?}"
        );
        assert!(!sibling.content.contains("pub fn secret()"));
    }

    #[test]
    fn dependency_sources_use_prepared_package_trees() {
        for (lock, files, alias, source) in [
            (
                "requirements.lock.txt",
                [
                    ".kvist/vendored-python/demo.whl",
                    ".kvist/venv/bin/python",
                    ".kvist/venv/lib/python3.13/site-packages/demo/__init__.py",
                ]
                .as_slice(),
                "python",
                "python3.13/site-packages/demo/__init__.py",
            ),
            (
                "uv.lock",
                [
                    ".kvist/vendored-python/demo.whl",
                    ".kvist/venv/bin/python",
                    ".kvist/venv/lib/python3.13/site-packages/demo/__init__.py",
                ]
                .as_slice(),
                "python",
                "python3.13/site-packages/demo/__init__.py",
            ),
            (
                "package-lock.json",
                [".kvist/vendored-js/index", "node_modules/demo/index.js"].as_slice(),
                "node_modules",
                "demo/index.js",
            ),
            (
                "yarn.lock",
                [".kvist/vendored-js/index", "node_modules/demo/index.js"].as_slice(),
                "node_modules",
                "demo/index.js",
            ),
            (
                "conanfile.lock",
                [".kvist/vendored-conan/p/demo/p/include/demo.h"].as_slice(),
                "conan",
                "demo/p/include/demo.h",
            ),
            (
                "vcpkg-lock.json",
                [".kvist/vendored-vcpkg/installed/x64-linux/include/demo.h"].as_slice(),
                "vcpkg-installed",
                "x64-linux/include/demo.h",
            ),
            (
                "vcpkg-lock.json",
                [
                    ".kvist/vendored-vcpkg/installed/x64-linux/include/demo.h",
                    ".kvist/vendored-vcpkg/buildtrees/demo/src/demo.cpp",
                ]
                .as_slice(),
                "vcpkg-sources",
                "demo/src/demo.cpp",
            ),
        ] {
            let project = tempfile::tempdir().unwrap();
            fs::write(project.path().join(lock), "{}").unwrap();
            for file in files {
                let destination = project.path().join(file);
                fs::create_dir_all(destination.parent().unwrap()).unwrap();
                fs::write(destination, "locked fixture API").unwrap();
            }
            let view =
                DependencySources::select(project.path(), &sav::CancellationToken::new(), None)
                    .unwrap();
            let path = format!("{ROOT}/{alias}/{source}");
            let read = tool("read_file", json!({"path":path, "end_line":1}));
            let result = view
                .inspect(
                    &read,
                    read.arguments.as_object().unwrap(),
                    &path,
                    &mut search::Budget::default(),
                )
                .unwrap();
            assert_eq!(result.outcome, ReadOutcome::Inspection);
            assert!(result.content.contains("locked fixture API"), "{result:?}");
        }
    }

    #[test]
    fn dependency_broker_projects_locked_packages_and_denies_writes_and_links() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("expanded");
        let locked = cache.join("index/demo-1.0.0");
        let other = cache.join("index/demo-2.0.0");
        for (path, contents) in [
            (&locked, "pub fn exact_api() {}"),
            (&other, "unrelated source"),
        ] {
            fs::create_dir_all(path).unwrap();
            fs::write(path.join("lib.rs"), contents).unwrap();
        }
        symlink(other.join("lib.rs"), locked.join("link.rs")).unwrap();
        let deps = DependencySources(BTreeMap::from([(
            "cargo-registry",
            Arc::new(SourceRoot {
                directory: open_root(&cache).unwrap(),
                packages: Some([PathBuf::from("index/demo-1.0.0")].into()),
                _retained: None,
            }),
        )]));
        let base = format!("{ROOT}/cargo-registry/index");
        let path = format!("{base}/demo-1.0.0/lib.rs");
        let turn = |calls| sav::ModelTurn {
            text: String::new(),
            reasoning: None,
            tool_intents: calls,
            finish_reason: sav::FinishReason::ToolCalls,
            provider: sav::LocalModelProvider::Ollama,
            model: "fixture".into(),
            response_id: None,
            provider_request_id: None,
            timings: None,
            usage: None,
        };
        let checkout = dir.path().join("component");
        fs::create_dir(&checkout).unwrap();
        let policy = BrokerPolicy::default();
        let documents = BTreeMap::new();
        let authorizes = |calls| {
            authorize_turn_with_context(&checkout, &turn(calls), &policy, &documents, &deps)
        };
        let allowed = authorizes(vec![
            tool("list_files", json!({"path":ROOT})),
            tool("list_files", json!({"path":base,"prefix":"demo"})),
            tool(
                "read_file",
                json!({"path":path,"start_line":1,"end_line":1}),
            ),
            tool(
                "search_files",
                json!({"path":format!("{base}/demo-1.0.0"),"query":"exact_api"}),
            ),
        ]);
        assert!(allowed.dropped.is_empty(), "{allowed:?}");
        assert!(allowed.reads[0].content.contains("cargo-registry"));
        assert!(allowed.reads[1].content.contains("demo-1.0.0"));
        assert!(!allowed.reads[1].content.contains("demo-2.0.0"));
        assert!(allowed.reads[2].content.contains("pub fn exact_api() {}"));
        assert!(allowed.reads[3].content.contains("lib.rs:1:"));
        fs::write(
            locked.join("page.rs"),
            format!(
                "{}left-right tail",
                "a".repeat(MAX_SOURCE_PAGE_BYTES as usize - 4)
            ),
        )
        .unwrap();
        let page_path = format!("{base}/demo-1.0.0/page.rs");
        let redactions = ["left-right".into()];
        let inspect = |operation, args: Value| {
            let intent = tool(operation, args.clone());
            let record = deps
                .inspect_with_redactions(
                    &intent,
                    args.as_object().unwrap(),
                    &page_path,
                    &mut search::Budget::default(),
                    &redactions,
                )
                .unwrap();
            assert_eq!(record.outcome, ReadOutcome::Inspection);
            record.content
        };
        let page = inspect("read_file", json!({"start_byte":0}));
        assert!(page.ends_with("****"));
        let next = inspect("read_file", json!({"start_byte":MAX_SOURCE_PAGE_BYTES}));
        assert!(next.ends_with("\n****** tail"), "{next}");
        let search = inspect("search_files", json!({"query":"tail"}));
        assert!(!search.contains("left-right"), "{search}");
        assert!(search.contains("******") || search.contains("[REDACTED]"));
        let invalid = authorizes(vec![tool("list_files", json!({"path":base,"prefix":123}))]);
        assert!(
            invalid
                .reads
                .iter()
                .all(|read| read.outcome != ReadOutcome::Inspection)
        );
        fs::write(
            locked.join("large.js"),
            "a".repeat(MAX_CONTENT_BYTES) + "x\u{00e9};",
        )
        .unwrap();
        let page = authorizes(vec![tool(
            "read_file",
            json!({
                "path":format!("{base}/demo-1.0.0/large.js"),
                "start_byte":MAX_CONTENT_BYTES - 2,
                "max_bytes":4,
            }),
        )]);
        assert_eq!(page.reads[0].outcome, ReadOutcome::Inspection);
        assert!(page.reads[0].content.ends_with("\naax"));
        assert!(
            page.reads[0]
                .content
                .contains(&format!("start_byte: {}", MAX_CONTENT_BYTES + 1))
        );
        let next = authorizes(vec![tool(
            "read_file",
            json!({
                "path":format!("{base}/demo-1.0.0/large.js"),
                "start_byte":MAX_CONTENT_BYTES + 1,
            }),
        )]);
        assert!(next.reads[0].content.ends_with("\n\u{00e9};"));
        for denied in [
            format!("{base}/demo-2.0.0/lib.rs"),
            format!("{base}/demo-1.0.0/link.rs"),
            format!("{base}/demo-1.0.0/../demo-2.0.0/lib.rs"),
            locked.join("lib.rs").display().to_string(),
        ] {
            let plan = authorizes(vec![tool("read_file", json!({"path":denied}))]);
            assert!(
                plan.reads
                    .iter()
                    .all(|read| read.outcome != ReadOutcome::Inspection)
            );
        }
        let write = authorizes(vec![tool(
            "write_file",
            json!({"destination":path,"content":"changed"}),
        )]);
        assert!(write.effects.is_empty());
        assert_eq!(
            fs::read_to_string(locked.join("lib.rs")).unwrap(),
            "pub fn exact_api() {}"
        );
        let blind = authorize_turn_with_context(
            &checkout,
            &turn(vec![tool("read_file", json!({"path":path}))]),
            &BrokerPolicy::contract_suite(),
            &documents,
            &deps,
        );
        assert!(
            blind
                .reads
                .iter()
                .all(|read| read.outcome != ReadOutcome::Inspection)
        );
    }
}
