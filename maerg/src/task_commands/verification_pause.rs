//! Authenticated handoff from successful authoring to deferred verification.

use super::*;

pub(super) const PHASE: &str = "verification-paused";

pub(super) fn private_attempt(context: &TaskContext, task: &Task) -> Result<bool> {
    let path = existing_attempt_path(&context.component_dir, &task.id);
    let journal = read_attempt_journal(&path)?;
    let mut recent = journal
        .events
        .iter()
        .rev()
        .filter(|event| event.get("schema_version").is_some());
    let Some(latest) = recent.next() else {
        return Ok(false);
    };
    Ok(std::iter::once(latest)
        .chain(recent)
        .take_while(|event| event["attempt_id"] == latest["attempt_id"])
        .any(|event| event["phase"] == "prepared" && event["private_projection"] == true))
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Pause {
    schema_version: u32,
    phase: String,
    task_id: String,
    pub attempt_id: String,
    task_binding: String,
    policy_identity: String,
    pub needs_finalization: bool,
    pub scopes: Value,
    pub retained_changes: Vec<Value>,
    authentication_tag: String,
}

pub(super) struct Resume {
    pub pause: Pause,
    pub scopes: Value,
    pub changed: Vec<&'static str>,
}

enum Admission {
    Ready(Box<Resume>),
    Held(String),
}

pub(super) fn task_binding(queue: &TaskQueue, task: &Task) -> Result<String> {
    let component = &queue.component;
    let bytes = serde_json::to_vec(&(
        &component.requirements_revision,
        &component.contract_revision,
        &component.design_revision,
        &component.parent_contract,
        (
            &task.id,
            &task.item,
            task.kind,
            &task.title,
            &task.description,
            &task.context,
            &task.purpose,
            &task.expected_outcome,
            &task.depends_on,
            &task.requirements,
            &task.required_read_paths,
            &task.regression_tests,
        ),
    ))
    .map_err(|error| KvistError::AgentEvidenceFailed {
        reason: format!("cannot bind retained authoring to task definition: {error}"),
    })?;
    Ok(digest(&bytes))
}

impl Pause {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn record(
        attempt: &agent_outcome::AgentAttempt<'_>,
        queue: &TaskQueue,
        task: &Task,
        policy_identity: &str,
        secret: &[u8],
        needs_finalization: bool,
        rust_lockfile_scope: Option<&str>,
        mut scopes: Value,
        retained_changes: Vec<Value>,
        allow_external_suite_repair: bool,
    ) -> Result<()> {
        let mut current = verification_source_scopes(attempt.source)?;
        let absent = scoped_digest(b"absent", b"");
        if let Some(original) = rust_lockfile_scope {
            if original == absent {
                return Err(KvistError::AgentEvidenceFailed {
                    reason:
                        "cannot authenticate recovery without the original Rust lockfile identity"
                            .into(),
                });
            }
            for snapshot in [&mut scopes, &mut current] {
                if snapshot["lockfile"] == absent {
                    snapshot["lockfile"] = Value::String(original.to_owned());
                }
            }
        }
        require_matching_verification_scopes(&current, &scopes)?;
        if task.kind != TaskKind::ContractTest && allow_external_suite_repair {
            scopes
                .as_object_mut()
                .ok_or_else(|| {
                    journal_error(attempt.journal, "verification scopes must be an object")
                })?
                .remove("contract_tests");
        }
        attempt.lock.revalidate()?;
        let mut pause = Self {
            schema_version: ATTEMPT_SCHEMA_VERSION,
            phase: PHASE.into(),
            task_id: task.id.clone(),
            attempt_id: attempt.attempt_id.into(),
            task_binding: task_binding(queue, task)?,
            policy_identity: policy_identity.into(),
            needs_finalization,
            scopes,
            retained_changes,
            authentication_tag: String::new(),
        };
        pause.authentication_tag = pause.tag(attempt.context, secret)?;
        append_json_attempt(attempt.journal, &pause, "retain paused verification")
    }

    fn tag(&self, context: &TaskContext, secret: &[u8]) -> Result<String> {
        let component = context
            .component_dir
            .canonicalize()
            .map_err(|source| KvistError::Io {
                operation: "identify component for paused verification",
                path: context.component_dir.clone(),
                source,
            })?;
        let bytes = serde_json::to_vec(&(
            component.as_os_str().as_encoded_bytes(),
            self.schema_version,
            &self.phase,
            &self.task_id,
            &self.attempt_id,
            &self.task_binding,
            &self.policy_identity,
            self.needs_finalization,
            &self.scopes,
            &self.retained_changes,
        ))
        .map_err(|error| KvistError::AgentEvidenceFailed {
            reason: format!("cannot authenticate paused verification: {error}"),
        })?;
        Ok(hmac_sha256(secret, &bytes))
    }

    fn outstanding_event<'a>(
        path: &Path,
        journal: &'a AttemptJournal,
        task: &Task,
    ) -> Result<Option<&'a Value>> {
        let mut events = journal
            .events
            .iter()
            .rev()
            .filter(|event| event.get("schema_version").is_some());
        let Some(latest) = events.next() else {
            return Ok(None);
        };
        if latest["phase"] == PHASE {
            return Ok(Some(latest));
        }
        if latest["phase"] == checkpoint::shelves::DISCARDED {
            return Ok(None);
        }
        let reset = latest["phase"] == "human-finalized"
            && latest["disposition"] == "reset"
            && task.disposition == Some(crate::task_queue::FinalizeDispositionArgument::Reset);
        if !reset
            && latest["phase"] != contract_gate::HELD
            && events
                .take_while(|event| event["attempt_id"] == latest["attempt_id"])
                .any(|event| event["phase"] == PHASE)
        {
            return Err(journal_error(
                path,
                "resumed verification has retained publication evidence; inspect the attempt before proceeding, do not replay authoring",
            ));
        }
        Ok(None)
    }

    pub(super) fn outstanding(context: &TaskContext, task: &Task) -> Result<bool> {
        let path = existing_attempt_path(&context.component_dir, &task.id);
        Ok(Self::outstanding_event(&path, &read_attempt_journal(&path)?, task)?.is_some())
    }

    pub(super) fn load(
        context: &TaskContext,
        source: TaskSource<'_>,
        queue: &TaskQueue,
        task: &Task,
        policy_identity: &str,
        secret: &[u8],
    ) -> Result<Option<Resume>> {
        let path = existing_attempt_path(&context.component_dir, &task.id);
        let journal = read_attempt_journal(&path)?;
        match Self::admission(context, source, queue, task, &journal, || {
            Ok((policy_identity, secret))
        })? {
            None => Ok(None),
            Some(Admission::Ready(resume)) => Ok(Some(*resume)),
            Some(Admission::Held(reason)) => Err(KvistError::TaskDeferred {
                task_id: task.public_id().to_owned(),
                reason,
            }),
        }
    }

    pub(super) fn inspect<'a>(
        context: &TaskContext,
        queue: &TaskQueue,
        task: &Task,
        policy: impl FnOnce() -> Result<(&'a str, &'a [u8])>,
    ) -> Result<Option<String>> {
        let path = existing_attempt_path(&context.component_dir, &task.id);
        let journal = read_attempt_journal(&path).map_err(continuous::component_fence)?;
        match Self::admission(context, context.source(), queue, task, &journal, policy)? {
            Some(Admission::Held(hold)) => Ok(Some(hold)),
            _ => Ok(None),
        }
    }

    fn admission<'a>(
        context: &TaskContext,
        source: TaskSource<'_>,
        queue: &TaskQueue,
        task: &Task,
        journal: &AttemptJournal,
        policy: impl FnOnce() -> Result<(&'a str, &'a [u8])>,
    ) -> Result<Option<Admission>> {
        let path = existing_attempt_path(&context.component_dir, &task.id);
        let Some(event) = Self::outstanding_event(&path, journal, task)? else {
            return Ok(None);
        };
        let (policy_identity, secret) = policy()?;
        let pause = decode_evidence::<Self>(event, &path, PHASE)?;
        validate_finalization_identity(&path, journal, &task.id, &pause.attempt_id)?;
        if !bool::from(subtle::ConstantTimeEq::ct_eq(
            pause.authentication_tag.as_bytes(),
            pause.tag(context, secret)?.as_bytes(),
        )) {
            return Err(journal_error(
                &path,
                "paused verification evidence is not authenticated",
            ));
        }
        if task.status != TaskStatus::Pending {
            return Err(journal_error(
                &path,
                "return the paused task to pending through explicit recovery before retrying verification",
            ));
        }
        let shared = source.project_dir == context.project_dir;
        let definition_changed = pause.task_binding != task_binding(queue, task)?;
        let policy_changed = pause.policy_identity != policy_identity;
        if !shared && (definition_changed || policy_changed) {
            return Err(journal_error(
                &path,
                "detached verification handoff requires its original task definition and execution policy",
            ));
        }
        if pause.scopes["lockfile"] != scoped_digest(b"absent", b"") {
            crate::rust_readiness::require_lockfile(source.project_dir)?;
        }
        let scopes = verification_source_scopes(source)?;
        let recorded = pause.scopes.as_object().ok_or_else(|| {
            journal_error(&path, "retained verification scopes must be an object")
        })?;
        let malformed = Self::INPUTS
            .iter()
            .any(|(key, _)| match recorded.get(*key) {
                Some(value) => !value.is_string(),
                None => *key != "contract_tests" || task.kind == TaskKind::ContractTest,
            });
        if malformed || recorded.keys().any(|key| scopes.get(key).is_none()) {
            return Err(journal_error(
                &path,
                "unrecognized retained verification scopes",
            ));
        }
        let mut changed = Vec::new();
        let mut component_inputs_changed = false;
        for (key, label) in Self::INPUTS {
            if recorded
                .get(key)
                .is_some_and(|old| scopes.get(key) != Some(old))
            {
                changed.push(label);
                component_inputs_changed |= key != "lockfile";
            }
        }
        let mut hold = None;
        if !shared {
            pause.require_retained_scopes(&scopes, task.kind)?;
        } else if definition_changed {
            changed.insert(0, "task definition or accepted intent");
            hold = Some("The prior attempt did not verify this definition.");
        } else if component_inputs_changed {
            let assertions_changed = task.kind == TaskKind::ContractTest
                && pause.scopes.get("contract_tests") != scopes.get("contract_tests");
            hold = if assertions_changed {
                Some("The retained public-contract suite must remain exact.")
            } else if task.regression_tests.is_empty() {
                Some("This task has no named regression tests to verify changed component inputs.")
            } else if !pause.retained_files_match(source, task.kind)? {
                Some("Retained files are missing, changed, or not recorded.")
            } else {
                None
            };
        }
        if policy_changed {
            changed.push("execution policy or runner identity");
        }
        if let Some(reason) = hold {
            return Ok(Some(Admission::Held(format!(
                "Inputs changed since verification was paused: {}. {reason} {}",
                changed.join(", "),
                pause.reset_guidance(context, task),
            ))));
        }
        Ok(Some(Admission::Ready(Box::new(Resume {
            pause,
            scopes,
            changed,
        }))))
    }

    const INPUTS: [(&str, &str); 6] = [
        ("src", "component src/"),
        ("tests", "component tests/"),
        ("contract_tests", "public contract suite"),
        ("manifest", "component Cargo.toml"),
        ("lockfile", "workspace Cargo.lock (Rust build inputs)"),
        ("build_script", "component build.rs"),
    ];

    fn retained_files_match(&self, source: TaskSource<'_>, kind: TaskKind) -> Result<bool> {
        if self.retained_changes.is_empty() {
            return Ok(false);
        }
        let suite = (kind == TaskKind::ContractTest)
            .then(|| crate::contract_tests::required(source.project_dir, source.component_dir))
            .transpose()?;
        let current =
            completion::changes(source.project_dir, source.component_dir, suite.as_deref())?;
        let current: BTreeMap<_, _> = current
            .iter()
            .map(|file| (file["path"].as_str(), &file["post_digest"]))
            .collect();
        Ok(self.retained_changes.iter().all(|file| {
            file["path"].as_str().is_some_and(|path| {
                current
                    .get(&Some(path))
                    .is_some_and(|digest| **digest == file["post_digest"])
            })
        }))
    }

    fn reset_guidance(&self, context: &TaskContext, task: &Task) -> String {
        let component = decisions::component_argument(&context.component_path);
        let item = decisions::shell_token(task.public_id());
        let attempt = decisions::shell_token(&self.attempt_id);
        format!(
            "Review retained edits and attempt `{attempt}`; to clear the handoff without accepting \
             or rolling back files, run `kvist task finalize {component} {item} {attempt} reset`."
        )
    }

    pub(super) fn require_retained_scopes(&self, current: &Value, kind: TaskKind) -> Result<()> {
        let mut current = current.clone();
        if kind != TaskKind::ContractTest
            && self.scopes.get("contract_tests").is_none()
            && let Some(fields) = current.as_object_mut()
        {
            fields.remove("contract_tests");
        }
        require_matching_verification_scopes(&current, &self.scopes)
    }
}
