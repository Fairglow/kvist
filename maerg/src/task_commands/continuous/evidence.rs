use std::collections::VecDeque;

use super::*;
use crate::agent::review::ReviewEvidence;
use crate::task_commands::checkpoint::shelves::ReplayVerification;
use crate::task_commands::task_brief::LocatorIndex;

mod named_cases;

pub(super) struct Scope {
    hints: String,
    changed_paths: BTreeSet<String>,
    verification: Vec<Value>,
    named_cases: Vec<Value>,
}

impl Scope {
    pub(super) fn load(
        context: &TaskContext,
        task: &Task,
        reverified: &[ReplayVerification],
        current_scopes: &Value,
    ) -> Result<Self> {
        let queue = read_queue(&context.component_dir)?;
        let mut visited = BTreeSet::new();
        let mut pending = VecDeque::from_iter(task.depends_on.iter().map(String::as_str));
        let mut hints = task_hints(task);
        let mut verification = Vec::new();
        let mut changed_paths = BTreeSet::new();
        let suite_prefix = crate::contract_tests::relative_to_project(
            &context.project_dir,
            &context.component_dir,
        )?;
        while let Some(id) = pending.pop_front() {
            if visited.len() == 32 || verification.len() == 4 {
                break;
            }
            if !visited.insert(id) {
                continue;
            }
            let Some(prior) = task_by_id(&queue.tasks, id) else {
                return Err(review_evidence_error(format!(
                    "missing review prerequisite `{id}`"
                )));
            };
            if prior.status != TaskStatus::Completed {
                continue;
            }
            if !matches!(
                prior.kind,
                TaskKind::Implementation | TaskKind::Test | TaskKind::ContractTest
            ) {
                if verification.is_empty() {
                    pending.extend(prior.depends_on.iter().map(String::as_str));
                }
                continue;
            }
            if prior.kind == TaskKind::Implementation {
                pending.extend(prior.depends_on.iter().map(String::as_str).filter(|id| {
                    task_by_id(&queue.tasks, id).is_some_and(|parent| parent.kind == TaskKind::Test)
                }));
            }
            if prior.kind == TaskKind::ContractTest {
                pending.extend(prior.depends_on.iter().map(String::as_str));
            }
            hints.push_str(&task_hints(prior));
            let path = existing_attempt_path(&context.component_dir, &prior.id);
            let metadata = match fs::symlink_metadata(&path) {
                Ok(metadata) => metadata,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(source) => {
                    return Err(KvistError::Io {
                        operation: "inspect review prerequisite evidence",
                        path,
                        source,
                    });
                }
            };
            let bytes = read_bounded_regular_file(&path, &metadata, MAX_ATTEMPT_JOURNAL_BYTES)?;
            let mut events = bytes
                .rsplit(|byte| *byte == b'\n')
                .filter(|line| !line.is_empty());
            let component = &context.component_path;
            let mut attempt = None;
            let mut has_verification = false;
            for line in &mut events {
                let event: Value = serde_json::from_slice(line).map_err(|error| {
                    review_evidence_error(format!(
                        "invalid verification journal at {}: {error}",
                        path.display()
                    ))
                })?;
                let Some(id) = event["attempt_id"].as_str() else {
                    continue;
                };
                if attempt.get_or_insert_with(|| id.to_owned()).as_str() != id {
                    break;
                }
                match event["phase"].as_str() {
                    Some("verification-finished") if !has_verification => {
                        let fresh = reverified.iter().find(|fresh| {
                            fresh.task_id == prior.id
                                && fresh.attempt_id == id
                                && &fresh.source_scopes == current_scopes
                        });
                        let changes =
                            changed_verification_inputs(&event["source_scopes"], current_scopes);
                        let mut evidence = serde_json::json!({
                            "task_id":prior.id, "attempt_id":id,
                            "result":event["result"],
                            "command":event["command"],
                            "expected_test_result":event["expected_test_result"],
                            "regression_tests":event["regression_tests"],
                            "scope_status":match &changes {
                                None => "historical-unrecorded",
                                Some(changes) if changes.is_empty() => "historical-matched",
                                Some(_) => "historical-stale",
                            },
                            "changed_input_scopes": changes,
                        });
                        if let Some(fresh) = fresh {
                            evidence["reverified_after_replay"] = serde_json::json!({
                                "result": "success", "command": &fresh.command,
                            });
                        }
                        verification.push(evidence);
                        has_verification = true;
                    }
                    Some("execution-finished") => {
                        if let Some(changes) = event["changes"].as_array() {
                            for path in changes.iter().filter_map(|change| change["path"].as_str())
                            {
                                if let Ok(relative) = Path::new(path)
                                    .strip_prefix(component.strip_prefix(".").unwrap_or(component))
                                    && let Some(relative) = relative.to_str()
                                {
                                    changed_paths.insert(relative.to_owned());
                                } else if suite_prefix.as_ref().is_some_and(|suite| {
                                    crate::contract_tests::immediate_file(suite, Path::new(path))
                                }) {
                                    changed_paths.insert(path.to_owned());
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        Ok(Self {
            hints,
            changed_paths,
            verification,
            named_cases: Vec::new(),
        })
    }

    pub(super) fn source(
        &self,
        files: BTreeMap<String, String>,
        redactions: &[String],
    ) -> ReviewEvidence {
        let mut evidence = ReviewEvidence::new(files);
        self.add_named_cases(&mut evidence);
        let hints = self.hints.to_ascii_lowercase();
        let terms: BTreeSet<_> = words(&hints).collect();
        let mut paths: Vec<_> = evidence.files().keys().cloned().collect();
        paths.sort_by_cached_key(|path| {
            let name = path
                .rsplit('/')
                .next()
                .unwrap_or(path)
                .split('.')
                .next()
                .unwrap_or(path);
            let matches = words(name).filter(|word| terms.contains(word)).count();
            std::cmp::Reverse((
                hints.contains(&path.to_ascii_lowercase()),
                matches,
                self.changed_paths.contains(path),
            ))
        });
        let total = paths.len();
        for path in paths.into_iter().filter(|path| path.len() <= 256).take(16) {
            evidence.add(
                "source_paths",
                serde_json::json!({
                    "path":crate::presentation::redact(&path, redactions),
                    "lines":evidence.files()[&path].lines().count(),
                }),
            );
        }
        evidence.add(
            "coverage",
            serde_json::json!({
                "source_files_in_snapshot":total,
                "note":"This is a starting map. List, search and read the full snapshot as needed.",
            }),
        );
        self.add_verification(&mut evidence);
        evidence
    }

    pub(super) fn comparison(
        &self,
        mut files: BTreeMap<String, String>,
        public_tests: BTreeMap<String, String>,
        task: &Task,
        observed: &str,
        redactions: &[String],
    ) -> Result<ReviewEvidence> {
        let index = LocatorIndex::new(
            files
                .iter()
                .map(|(name, text)| (name.as_str(), text.as_str())),
        );
        let mut evidence = ReviewEvidence::new(BTreeMap::new());
        for reference in &task.requirements {
            let clause = reference.split_once('#').and_then(|(name, _)| {
                let (start, text) = index.clause(reference, files.get(name)?)?;
                Some(serde_json::json!({
                    "reference":reference, "path":name, "start_line":start,
                    "text": crate::presentation::redact(&text, redactions),
                }))
            });
            let clause = match clause {
                Some(clause) => clause,
                None if task.item.is_none() => {
                    serde_json::json!({"reference":reference,"error":"no unique intent locator found"})
                }
                None => {
                    return Err(KvistError::ReviewVerificationHold {
                        reason: format!(
                            "resolve the missing or ambiguous intent clause `{reference}` before comparison"
                        ),
                    });
                }
            };
            if !evidence.add_if_fits("linked_clauses", clause) {
                return Err(KvistError::ReviewVerificationHold {
                    reason: "linked intent clauses exceed the review evidence budget; narrow the linked scope before comparison".into(),
                });
            }
        }
        for case in self.named_cases() {
            if !evidence.add_if_fits("named_contract_verification", case.clone()) {
                return Err(KvistError::ReviewVerificationHold {
                    reason: "linked clauses and current public-contract cases exceed the review evidence budget".into(),
                });
            }
        }
        for (path, contents) in &files {
            evidence.add(
                "intent_paths",
                serde_json::json!({"path":path,"lines":contents.lines().count()}),
            );
        }
        for (path, contents) in &public_tests {
            evidence.add(
                "public_test_paths",
                serde_json::json!({"path":path,"lines":contents.lines().count()}),
            );
        }
        files.extend(public_tests);
        evidence.add(
            "observation",
            serde_json::json!({"path":"OBSERVATION.md","purpose":"source-only observations, not intent or a compliance verdict"}),
        );
        files.insert("OBSERVATION.md".into(), observed.to_owned());
        self.add_verification(&mut evidence);
        Ok(evidence.with_files(files))
    }

    fn add_verification(&self, evidence: &mut ReviewEvidence) {
        for entry in &self.verification {
            evidence.add("prerequisite_verification", entry.clone());
        }
    }

    fn add_named_cases(&self, evidence: &mut ReviewEvidence) {
        for case in &self.named_cases {
            evidence.add("named_contract_verification", case.clone());
        }
    }

    pub(super) fn named_cases(&self) -> &[Value] {
        &self.named_cases
    }

    pub(super) fn prerequisite_verification(&self) -> &[Value] {
        &self.verification
    }
}

fn task_hints(task: &Task) -> String {
    format!(
        " {} {} {} {} {}",
        task.title,
        task.description,
        task.context,
        task.requirements.join(" "),
        task.regression_tests.join(" ")
    )
}

fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|word| {
            word.len() > 2
                && !matches!(
                    *word,
                    "src" | "test" | "tests" | "review" | "mode" | "and" | "the"
                )
        })
}
