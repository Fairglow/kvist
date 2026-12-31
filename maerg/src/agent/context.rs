use std::{
    collections::BTreeMap,
    fs::File,
    io::{self, Read},
    path::{Component, Path, PathBuf},
};

use nix::{
    fcntl::{OFlag, open, openat},
    sys::stat::Mode,
};

use super::AgentExecutionRequest;
use crate::{
    KvistError, Result,
    authoring::dependencies::{
        DependencySources, PUBLIC_API, PUBLIC_API_ROOT, ROOT as DEPENDENCY_ROOT,
    },
    component_documents::MAX_COMPONENT_DOCUMENT_BYTES,
    task_commands::MAX_ATTEMPT_JOURNAL_BYTES,
};

const MAX_CONTEXT_BYTES: usize = 8 * 1024 * 1024;
pub(super) const MAX_INITIAL_MESSAGE_KIB: usize = 256;
pub(super) const MAX_INITIAL_MESSAGE_BYTES: usize = MAX_INITIAL_MESSAGE_KIB * 1024;
const TASK_BRIEF: &str = "TASK_BRIEF.json";
const MODEL_GUIDANCE: &str = "MODEL_GUIDANCE.txt";
const AUTHORING_GUIDANCE: &str = "AUTHORING_GUIDANCE.txt";
const VERIFICATION_DIAGNOSTICS: &str = "VERIFICATION_DIAGNOSTICS.txt";
const LOCAL_ARTIFACTS: [&str; 5] = [
    "REQUIREMENTS.md",
    "CONTRACT.md",
    "DESIGN.md",
    "TODOS.yaml",
    "IMPL.md",
];
const CONTRACT_MOUNTS: [&str; 2] = [
    "/workspace/context/ROOT_CONTRACT.md",
    "/workspace/context/PARENT_CONTRACT.md",
];

pub(super) struct TaskContext {
    pub(super) system: String,
    pub(super) documents: BTreeMap<&'static str, String>,
    pub(super) message_bytes: usize,
    pub(super) requires_net_edit: bool,
    pub(super) required_read_paths: Vec<String>,
    pub(super) refocus_brief: String,
}

impl TaskContext {
    pub(super) fn add_dependency_sources(
        &mut self,
        dependencies: &DependencySources,
        prompt: &str,
    ) -> Result<()> {
        let aliases = dependencies
            .aliases()
            .filter(|alias| *alias != PUBLIC_API)
            .collect::<Vec<_>>();
        if aliases.is_empty() {
            return Ok(());
        }
        self.system.push_str(&format!(
            "\nInspect dependency APIs and documentation in the local offline installation before using them. \
             Use `list_files` with {{\"path\":\"{DEPENDENCY_ROOT}\"}} for the read-only source locations, \
             then `list_files`, `read_file`, or `search_files` on paths returned there. \
             Use `prefix` on large dependency listings to find a named package. \
             For large source files, use `read_file` with `start_byte: 0` and the returned continuations. \
             Choose the version from the project's lockfile; the local offline installation is the source of truth for the exact pinned versions, so inspect it as the authoritative reference."
        ));
        for alias in aliases {
            let layout = match alias {
                "cargo-registry" => "Cargo registry: <registry>/<crate>-<version>/",
                "cargo-git" => "Cargo Git: <repository>/<revision>/",
                "cargo-local" => {
                    "declared Cargo path dependencies, relative to the selected workspace"
                }
                "benchmarks" => {
                    "top-level benchmarks for this component (`benchmarks/<component>/`), read-only"
                }
                "go-modules" => "Go: <module>@<version>/",
                "python" => "Python: python<version>/site-packages/",
                "node_modules" => {
                    "JavaScript packages: for pnpm use .pnpm/<package>@<version>/node_modules/"
                }
                "conan" => "Conan package cache: look for package headers and retained sources",
                "vcpkg-installed" => "vcpkg: <triplet>/include/ and <triplet>/share/",
                "vcpkg-sources" => "vcpkg retained port sources",
                _ => "local dependency sources",
            };
            self.system
                .push_str(&format!("\n- `{DEPENDENCY_ROOT}/{alias}`: {layout}."));
        }
        self.message_bytes = check_message_size(&self.system, prompt)?;
        Ok(())
    }

    pub(super) fn add_public_api(
        &mut self,
        dependencies: &DependencySources,
        prompt: &str,
    ) -> Result<()> {
        if dependencies.aliases().any(|alias| alias == PUBLIC_API) {
            self.system.push_str(&format!(
                "\nUse `list_files` and `read_file` under `{PUBLIC_API_ROOT}` for generated \
                 public Rustdoc HTML for the workspace and its dependencies. Start at \
                 `<crate>/index.html`; use byte paging for large pages. Rustdoc provides \
                 signatures and item-level usage; CONTRACT.md describes workflows and guarantees. \
                 Your responsibility is to document new and \
                 changed public items, including applicable errors, panics, and safety requirements."
            ));
            self.message_bytes = check_message_size(&self.system, prompt)?;
        }
        Ok(())
    }

    pub(super) fn add_refinement(&mut self, guidance: &str, prompt: &str) -> Result<()> {
        const REFINEMENT: &str = "ARCHITECT_HANDOFF.json";
        self.documents.insert(REFINEMENT, guidance.to_owned());
        self.system.push_str(&format!(
            "\nRead `{REFINEMENT}` before investigating again, paging as needed. Use its ordered steps, examples, \
             and checks as advisory starting guidance. Confirm details against current evidence \
             and approved intent; the task, tool authority, and required verification are unchanged."
        ));
        self.message_bytes = check_message_size(&self.system, prompt)?;
        Ok(())
    }

    pub(super) fn missing_required_read(
        &self,
        root: &Path,
        policy: &crate::authoring::BrokerPolicy,
        dependencies: &DependencySources,
    ) -> Option<String> {
        self.required_read_paths.iter().find_map(|path| {
            crate::authoring::check_required_read(root, path, policy, &self.documents, dependencies)
                .err()
                .map(|reason| format!(
                    "Required authoring input `{}` in `required_read_paths` is unavailable through `read_file`: {}. Provide it or schedule its producer before retrying. No model was invoked.",
                    crate::presentation::literal(path),
                    crate::presentation::literal(&reason),
                ))
        })
    }

    pub(super) fn add_contract_harness(
        &mut self,
        source: crate::sandbox::TaskSource<'_>,
        prompt: &str,
    ) -> Result<()> {
        const HARNESS: &str = "CONTRACT_TEST_HARNESS.json";
        self.documents.insert(
            HARNESS,
            crate::contract_tests::harness_brief(source.project_dir, source.component_dir)?,
        );
        self.system.push_str(&format!(
            "\nRead `{HARNESS}` for the test target, broker entry, dependency aliases, executable names, and the host suite layout (`host_entry`, `manifest_target`). \
             Your `tests/` view is a flat projection of the host suite at `host_entry`, registered in the component Cargo.toml as `manifest_target`. Never edit Cargo.toml to match the projection: a `[[test]]` path rewrite that contradicts `manifest_target` is refused, and dependency changes need a human decision. \
             For CLI contracts use `std::process::Command::new(env!(\"CARGO_BIN_EXE_<name>\"))` with an \
             isolated temporary working directory and controlled inputs; assert exit status, output \
             and observable files. Use CONTRACT.md for behavioral guarantees and the brief for \
             commands and fixture inputs. This view is the clean-slate reference: it carries the behavioral guarantees and the brief's commands and fixture inputs, so your responsibility is to satisfy them from the described guarantees. If a fixture is not described, request that input \
             so the described fixture matches the intended behavior. \
             Before `report_result`, re-read the test target you edited and check it \
             against the compiler's rules by hand: every name resolves, every \
             import is used, every format string is well-formed, and no value is \
             used after a move. You have no shell tool, so Kvist runs \
             `cargo check --offline --locked --all-targets` as the first gate \
             after authoring and reports compile errors back for repair; a \
             compile error in your own new test (a borrow, a missing import, a \
             stale reference) is this attempt's fault. A green check is not \
             proof the assertions are right — it only proves the suite builds; \
             the host gate still runs the tests."
        ));
        self.message_bytes = check_message_size(&self.system, prompt)?;
        Ok(())
    }

    pub(super) fn add_verification_diagnostics(
        &mut self,
        repair: &super::VerificationRepair<'_>,
    ) -> Result<()> {
        self.system.push_str(&format!(
            "\nThis is a verification repair. Your first action must be `read_file` on \
             `{VERIFICATION_DIAGNOSTICS}` (a virtual broker artifact, not a file on disk) \
             with {{\"path\":\"{VERIFICATION_DIAGNOSTICS}\",\"start_line\":1,\"end_line\":30}} \
             for the available failure details, or with `search` for an exact test name. \
             Do not re-read intent documents first: the diagnostics name the failing \
             file and line. After reading it, read the failing file with a focused \
             `read_file` range, edit only the indicated lines, and submit \
             `report_result`. If the diagnostics do not name a file you may edit, \
             call `request_information` alone instead of guessing."
        ));
        self.documents
            .insert(VERIFICATION_DIAGNOSTICS, repair.diagnostics.to_owned());
        self.message_bytes = check_message_size(&self.system, repair.prompt)?;
        Ok(())
    }

    pub(super) fn allow_existing_verification(&mut self, prompt: &str) -> Result<()> {
        self.system.push_str(
            "\nIf focused inspection shows the named regressions and expected work already exist, \
             call `report_result` alone with `evidence: []` and a summary of what you found, \
             without making an edit. Kvist, not the developer, runs the approved checks. \
             Do not request a decision or make a cosmetic edit just to trigger verification.",
        );
        self.message_bytes = check_message_size(&self.system, prompt)?;
        Ok(())
    }
}

#[derive(serde::Serialize)]
struct ClauseLink {
    reference: String,
    path: String,
    line: usize,
}

struct TaskBrief {
    definition: serde_json::Value,
    requires_net_edit: bool,
    required_read_paths: Vec<String>,
    refocus_brief: String,
}

fn invalid(reason: impl Into<String>) -> KvistError {
    sav::runtime::Error::Config {
        path: None,
        reason: format!("approved task context: {}", reason.into()),
    }
    .into()
}

fn source(request: &AgentExecutionRequest<'_>, selected: &Path) -> Result<(&'static str, PathBuf)> {
    for artifact in LOCAL_ARTIFACTS {
        let host = request.target_dir.join(artifact);
        if selected == Path::new("/workspace/component").join(artifact) || selected == host {
            return Ok((artifact, host));
        }
    }
    for language in ["rust", "python", "generic"] {
        let relative = format!(".kvist/templates/developer_{language}.txt");
        let local = request.target_dir.join(&relative);
        let user = user_guidance_path(&relative);
        if selected == local || user.as_deref() == Some(selected) {
            return Ok((AUTHORING_GUIDANCE, selected.to_owned()));
        }
    }
    for destination in CONTRACT_MOUNTS {
        let mut matches = request.read_only_mounts.iter().filter(|mount| {
            mount.destination == destination
                && (selected == Path::new(destination) || selected == mount.source)
                && mount.identity.is_none()
        });
        if let Some(mount) = matches.next() {
            if matches.next().is_some() {
                return Err(invalid("ambiguous root or parent contract mount"));
            }
            return Ok((destination, mount.source.clone()));
        }
    }
    Err(invalid(format!(
        "selected path `{}` is not a local artifact or an exact root/parent contract mount",
        selected.display()
    )))
}

fn user_guidance_path(relative: &str) -> Option<PathBuf> {
    let filename = Path::new(relative).file_name()?;
    Some(
        PathBuf::from(std::env::var_os("HOME")?)
            .join(".config/kvist/templates")
            .join(filename),
    )
}

pub(crate) fn guidance_path(component: &Path, language: &str) -> Result<Option<PathBuf>> {
    let relative = format!(".kvist/templates/developer_{language}.txt");
    for path in [
        Some(component.join(&relative)),
        user_guidance_path(&relative),
    ]
    .into_iter()
    .flatten()
    {
        match std::fs::symlink_metadata(&path) {
            Ok(_) => return Ok(Some(path)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(source) => {
                return Err(KvistError::Io {
                    operation: "inspect authoring guidance",
                    path,
                    source,
                });
            }
        }
    }
    Ok(None)
}

/// Opens every path segment descriptor-relatively without following links.
fn read_file(path: &Path, bound: usize) -> Result<String> {
    let path = if path.is_absolute() {
        path.to_owned()
    } else {
        std::env::current_dir()
            .map_err(|source| KvistError::Io {
                operation: "resolve selected context directory",
                path: path.to_owned(),
                source,
            })?
            .join(path)
    };
    let io_error = |source: io::Error| KvistError::Io {
        operation: "read bounded selected context without following links",
        path: path.clone(),
        source,
    };
    let mut parts = Vec::new();
    for part in path.components() {
        match part {
            Component::RootDir | Component::CurDir => {}
            Component::Normal(name) => parts.push(name),
            _ => {
                return Err(invalid(
                    "context paths cannot contain parent traversal or prefixes",
                ));
            }
        }
    }
    let (name, directories) = parts
        .split_last()
        .ok_or_else(|| invalid("missing context filename"))?;
    let flags = OFlag::O_RDONLY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC;
    let mut directory = open(Path::new("/"), flags | OFlag::O_DIRECTORY, Mode::empty())
        .map_err(|error| io_error(error.into()))?;
    for name in directories {
        directory = openat(
            &directory,
            Path::new(name),
            flags | OFlag::O_DIRECTORY,
            Mode::empty(),
        )
        .map_err(|error| io_error(error.into()))?;
    }
    let descriptor = openat(
        &directory,
        Path::new(name),
        flags | OFlag::O_NONBLOCK,
        Mode::empty(),
    )
    .map_err(|error| io_error(error.into()))?;
    let mut file = File::from(descriptor);
    let before = file.metadata().map_err(io_error)?;
    if !before.is_file() || crate::filesystem::is_link_like(&before) || before.len() > bound as u64
    {
        return Err(invalid(format!(
            "`{}` must be a regular file within the {bound}-byte read budget",
            path.display()
        )));
    }
    let mut bytes = Vec::new();
    (&mut file)
        .take(bound as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(io_error)?;
    let after = file.metadata().map_err(io_error)?;
    use std::os::unix::fs::MetadataExt;
    if bytes.len() > bound
        || bytes.len() as u64 != before.len()
        || before.len() != after.len()
        || before.mtime() != after.mtime()
        || before.mtime_nsec() != after.mtime_nsec()
        || before.ctime() != after.ctime()
        || before.ctime_nsec() != after.ctime_nsec()
    {
        return Err(invalid(format!(
            "`{}` changed during its bounded read",
            path.display()
        )));
    }
    String::from_utf8(bytes).map_err(|_| invalid(format!("`{}` must be UTF-8", path.display())))
}

/// Builds a bounded brief and pins only its explicitly selected read-only artifacts.
pub(super) fn system_context(
    request: &AgentExecutionRequest<'_>,
    system: &str,
) -> Result<TaskContext> {
    if request.context_paths.len() > 8 {
        return Err(invalid(
            "at most eight local/root/parent artifacts and guidance inputs may be selected",
        ));
    }
    let mut bytes = 0_usize;
    let mut documents = BTreeMap::new();
    for selected in request.context_paths {
        if selected.as_os_str().len() > 4096 {
            return Err(invalid("selected context path exceeds 4096 bytes"));
        }
        let (alias, host_path) = source(request, selected)?;
        let bound = (MAX_CONTEXT_BYTES - bytes).min(MAX_COMPONENT_DOCUMENT_BYTES as usize);
        let contents = read_file(&host_path, bound)?;
        bytes += contents.len();
        if documents.insert(alias, contents).is_some() {
            return Err(invalid(format!("artifact `{alias}` was selected twice")));
        }
    }

    let queue = documents.remove("TODOS.yaml");
    let locators = crate::task_commands::task_brief::LocatorIndex::new(
        documents
            .iter()
            .filter(|(alias, _)| **alias != "IMPL.md")
            .map(|(alias, contents)| (document_name(alias), contents.as_str())),
    );
    let brief = queue
        .as_deref()
        .map(|contents| {
            selected_task(
                contents,
                request.task_id,
                request.target_dir,
                &locators,
                &documents,
            )
        })
        .transpose()?;

    let mut prompt = String::new();
    if !system.is_empty() {
        if system.len() > MAX_CONTEXT_BYTES - bytes {
            return Err(invalid(
                "model guidance exceeds the remaining snapshot budget",
            ));
        }
        documents.insert(MODEL_GUIDANCE, system.to_owned());
    }
    if let Some(brief) = &brief {
        documents.insert(
            TASK_BRIEF,
            serde_json::to_string_pretty(&brief.definition)
                .map_err(|error| invalid(format!("serialize task brief: {error}")))?,
        );
        prompt.push_str(&format!(
            "Read `{TASK_BRIEF}` for selected task `{}`: objective, expected outcome, \
             requirement locators, and prerequisite observations. Use the `path` and line \
             from a resolved locator to read the relevant clause.\n",
            request.task_id
        ));
    }
    prompt.push_str(
        "Use focused `read_file` ranges at the starting location. To locate a needed symbol, \
         use `search_files` with a narrow broker-relative path and a single-line literal query \
         (not a regex or alternation). Use `list_files` paths, `/workspace/component/...`, \
         or an exact artifact alias below. When the change is ready, \
         call `report_result` alone with a file changed in this run. Kvist runs verification. \
         If focused inspection leaves a missing prerequisite, call `request_information` alone \
         with the need, what you checked, and what it unblocks. For a material choice needing \
         human authority, use `propose_decision` with the relevant intent and alternatives.",
    );
    let advertised: Vec<_> = documents
        .keys()
        .copied()
        .filter(|&path| path != "IMPL.md")
        .collect();
    if !advertised.is_empty() {
        prompt.push_str(
            "\nRead applicable intent clauses before editing. Use exact paths from this \
             artifact list with `read_file`:\n",
        );
        prompt.push_str(&serde_json::json!(advertised).to_string());
    }
    if documents.contains_key(AUTHORING_GUIDANCE) || documents.contains_key(MODEL_GUIDANCE) {
        prompt
            .push_str("\nUse guidance snapshots for preferences consistent with approved intent.");
    }
    let requires_net_edit = brief.as_ref().is_some_and(|brief| brief.requires_net_edit);
    Ok(TaskContext {
        message_bytes: check_message_size(&prompt, request.prompt)?,
        system: prompt,
        documents,
        requires_net_edit,
        refocus_brief: brief
            .as_ref()
            .map_or_else(String::new, |brief| brief.refocus_brief.clone()),
        required_read_paths: brief.map_or_else(Vec::new, |brief| brief.required_read_paths),
    })
}

fn check_message_size(system: &str, user: &str) -> Result<usize> {
    let message_bytes = escaped_bytes(system).saturating_add(escaped_bytes(user));
    if message_bytes > MAX_INITIAL_MESSAGE_BYTES {
        return Err(invalid(format!(
            "initial message text needs {message_bytes} bytes, above {MAX_INITIAL_MESSAGE_KIB} KiB; shorten the prompt \
             and use artifact locators instead of copying document text"
        )));
    }
    Ok(message_bytes)
}

fn document_name(alias: &str) -> &str {
    alias.rsplit_once('/').map_or(alias, |(_, name)| name)
}

fn escaped_bytes(text: &str) -> usize {
    serde_json::Value::String(text.to_owned()).to_string().len()
}

fn selected_task(
    contents: &str,
    task_id: &str,
    component_dir: &Path,
    locators: &crate::task_commands::task_brief::LocatorIndex<'_>,
    documents: &BTreeMap<&str, String>,
) -> Result<TaskBrief> {
    let queue = crate::task_queue::parse(contents)
        .map_err(|error| invalid(format!("selected TODOS.yaml is invalid: {error}")))?;
    let task = queue
        .tasks
        .iter()
        .find(|task| task.id == task_id)
        .ok_or_else(|| {
            invalid(format!(
                "selected task `{task_id}` is absent from TODOS.yaml"
            ))
        })?;
    let mut prerequisite_budget = 1024;
    let mut prerequisites = Vec::new();
    // Cross-component dependencies (`component/task-id`) are dispatch
    // prerequisites, not local brief material: the host only starts
    // this task once that component's task is completed. Surface them
    // so the developer knows the interface must already exist, not
    // something to build.
    for id in task.depends_on.iter().take(8) {
        if crate::task_queue::DependencyRef::parse(id).is_some_and(|dep| !dep.is_local()) {
            let entry = serde_json::json!({
                "dependency": id,
                "note": "cross-component prerequisite; its feature is already completed — consume it through its public contract, do not reimplement it",
            });
            let cost = escaped_bytes(&entry.to_string());
            if cost <= prerequisite_budget {
                prerequisites.push(entry);
                prerequisite_budget -= cost;
            }
        }
    }
    for (index, earlier) in task
        .depends_on
        .iter()
        .filter(|_| task.kind != crate::task_queue::TaskKind::ContractTest)
        .take(8)
        .enumerate()
        .filter_map(|(index, id)| {
            crate::task_queue::DependencyRef::parse(id)
                .filter(|dep| dep.is_local())
                .and_then(|dep| {
                    queue
                        .tasks
                        .iter()
                        .find(|earlier| earlier.id == dep.task_id)
                        .map(|task| (index, task))
                })
        })
    {
        let observation = if index < 2 && earlier.status == crate::task_queue::TaskStatus::Completed
        {
            let journal = component_dir
                .join(".kvist-attempts")
                .join(format!("{}.jsonl", earlier.id));
            match read_file(&journal, MAX_ATTEMPT_JOURNAL_BYTES as usize) {
                Ok(text) => {
                    crate::task_commands::task_brief::retained_verification(&text, &earlier.id)
                        .map_err(|error| {
                            invalid(format!(
                                "malformed prerequisite evidence for `{}`: {error}",
                                earlier.id
                            ))
                        })?
                }
                Err(KvistError::Io { source, .. }) if source.kind() == io::ErrorKind::NotFound => {
                    None
                }
                Err(error) => return Err(error),
            }
        } else {
            None
        };
        let entry = serde_json::json!({
            "id":earlier.id,"title":earlier.title,"expected_outcome":earlier.expected_outcome,
            "regression_tests":earlier.regression_tests,
            "retained_verification":observation,
        });
        let cost = escaped_bytes(&entry.to_string());
        if cost <= prerequisite_budget {
            prerequisites.push(entry);
            prerequisite_budget -= cost;
        }
    }
    let mut links = Vec::new();
    let mut unresolved_requirements = Vec::new();
    for reference in &task.requirements {
        let Some(line) = locators.resolve(reference) else {
            // Never drop a requirement silently: an unresolvable
            // locator is exactly what makes an agent defer (or,
            // worse, invent the clause). Name it so the deferral
            // can be fixed by supplying the clause, not by
            // retrying the same brief.
            unresolved_requirements.push(reference.clone());
            continue;
        };
        let Some((document, _)) = reference.split_once('#') else {
            continue;
        };
        let Some(path) = documents
            .keys()
            .copied()
            .find(|alias| document_name(alias) == document)
        else {
            unresolved_requirements.push(reference.clone());
            continue;
        };
        links.push(ClauseLink {
            reference: reference.clone(),
            path: path.into(),
            line,
        });
    }
    let refocus_clauses: Vec<_> = links
        .iter()
        .take(4)
        .filter_map(|link| {
            let text = documents
                .get(link.path.as_str())?
                .lines()
                .nth(link.line - 1)?;
            let end = text.floor_char_boundary(text.len().min(384));
            Some(serde_json::json!({
                "path":link.path,"line":link.line,"excerpt":&text[..end]
            }))
        })
        .collect();
    let next_step = task
        .description
        .floor_char_boundary(task.description.len().min(1024));
    let refocus_brief = serde_json::json!({
        "task":task.id,"starting_guidance":&task.description[..next_step],
        "requirement_excerpts":refocus_clauses
    })
    .to_string();
    let definition = serde_json::json!({
        "schema_version":queue.schema_version,
        "projection":"selected_task_definition",
        "task":{
            "id":task.id,"title":task.title,"description":task.description,
            "context":task.context,"purpose":task.purpose,
            "expected_outcome":task.expected_outcome,"kind":task.kind,
            "depends_on":task.depends_on,"requirements":task.requirements,
            "regression_tests":task.regression_tests,
            "required_read_paths":task.required_read_paths,
            "expected_test_result":"green",
        },
        "reference_lines":links,
        "unresolved_requirements":unresolved_requirements,
        "prerequisites":prerequisites,
    });
    Ok(TaskBrief {
        definition,
        requires_net_edit: !task.regression_tests.is_empty()
            || task.kind == crate::task_queue::TaskKind::ContractTest,
        required_read_paths: task.required_read_paths.clone(),
        refocus_brief,
    })
}
