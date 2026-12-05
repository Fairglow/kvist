//! Authenticated handoff from successful authoring to deferred verification.

use super::*;

pub(super) const PHASE: &str = "verification-paused";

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

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Renewal {
    key: String,
}

impl Renewal {
    fn new(pause: &Pause, policy: &str) -> Self {
        Self {
            key: digest(
                format!(
                    "verification-renewal/v1\n{}\n{policy}",
                    pause.authentication_tag
                )
                .as_bytes(),
            ),
        }
    }

    fn path(&self) -> Result<PathBuf> {
        let base = user_state_base()
            .filter(|path| path.is_absolute())
            .ok_or_else(|| KvistError::UnapprovedExecutionPolicy {
                reason: "cannot locate user-owned verification renewal state".into(),
            })?;
        Ok(base
            .join("kvist")
            .join(APPROVAL_STATE_DIRECTORY)
            .join("handoff-renewals")
            .join(self.key.trim_start_matches("sha256:")))
    }

    fn contents(&self, secret: &[u8]) -> String {
        hmac_sha256(secret, self.key.as_bytes())
    }

    fn approved(&self, secret: &[u8]) -> Result<bool> {
        let path = self.path()?;
        let directory = path
            .parent()
            .ok_or_else(|| journal_error(&path, "missing renewal directory"))?;
        let metadata = match fs::symlink_metadata(directory) {
            Ok(_) => {
                validate_user_state_directory(directory)?;
                match fs::symlink_metadata(&path) {
                    Ok(metadata) => metadata,
                    Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
                    Err(source) => {
                        return Err(KvistError::Io {
                            operation: "inspect verification renewal",
                            path,
                            source,
                        });
                    }
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(source) => {
                return Err(KvistError::Io {
                    operation: "inspect verification renewal directory",
                    path: directory.to_path_buf(),
                    source,
                });
            }
        };
        let expected = self.contents(secret);
        let actual = read_bounded_regular_file(&path, &metadata, expected.len() as u64)?;
        if !bool::from(subtle::ConstantTimeEq::ct_eq(
            actual.as_slice(),
            expected.as_bytes(),
        )) {
            return Err(journal_error(
                &path,
                "verification renewal is not authenticated",
            ));
        }
        Ok(true)
    }

    pub(super) fn approve(&self, secret: &[u8]) -> Result<()> {
        if !self.approved(secret)? {
            let path = self.path()?;
            let directory = path
                .parent()
                .ok_or_else(|| journal_error(&path, "missing renewal directory"))?;
            ensure_user_state_directory(directory)?;
            write_new_file_atomically(&path, &self.contents(secret))?;
            sync_directory(directory)?;
        }
        Ok(())
    }
}

#[derive(PartialEq, Eq)]
pub(super) struct Hold {
    pub reason: String,
    pub renewal: Option<Renewal>,
}

enum Admission {
    Ready(Pause),
    Held(Hold),
}

fn task_binding(queue: &TaskQueue, task: &Task) -> Result<String> {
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
    ) -> Result<Option<Self>> {
        match Self::admission(context, source, queue, task, || {
            Ok((policy_identity, secret))
        })? {
            None => Ok(None),
            Some(Admission::Ready(pause)) => Ok(Some(pause)),
            Some(Admission::Held(hold)) => Err(KvistError::TaskDeferred {
                task_id: task.public_id().to_owned(),
                reason: hold.reason,
            }),
        }
    }

    pub(super) fn inspect<'a>(
        context: &TaskContext,
        queue: &TaskQueue,
        task: &Task,
        policy: impl FnOnce() -> Result<(&'a str, &'a [u8])>,
    ) -> Result<Option<Hold>> {
        match Self::admission(context, context.source(), queue, task, policy)? {
            Some(Admission::Held(hold)) => Ok(Some(hold)),
            _ => Ok(None),
        }
    }

    fn admission<'a>(
        context: &TaskContext,
        source: TaskSource<'_>,
        queue: &TaskQueue,
        task: &Task,
        policy: impl FnOnce() -> Result<(&'a str, &'a [u8])>,
    ) -> Result<Option<Admission>> {
        let path = existing_attempt_path(&context.component_dir, &task.id);
        let journal = read_attempt_journal(&path)?;
        let Some(event) = Self::outstanding_event(&path, &journal, task)? else {
            return Ok(None);
        };
        let (policy_identity, secret) = policy()?;
        let pause = decode_evidence::<Self>(event, &path, PHASE)?;
        validate_finalization_identity(&path, &journal, &task.id, &pause.attempt_id)?;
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
        let current = verification_source_scopes(source)?;
        let mut changed = Vec::new();
        if definition_changed {
            changed.push("task definition or accepted intent");
        }
        if let Err(error) = pause.require_retained_scopes(&current, task.kind) {
            let scopes = pause.changed_scopes(&current);
            if !shared || scopes.is_empty() {
                return Err(error);
            }
            changed.extend(scopes);
        }
        if !changed.is_empty() {
            if policy_changed {
                changed.push("execution policy or runner identity");
            }
            return Ok(Some(Admission::Held(Hold {
                reason: format!(
                    "Inputs changed since verification was paused: {}. {}",
                    changed.join(", "),
                    pause.reset_guidance(context, task),
                ),
                renewal: None,
            })));
        }
        if policy_changed {
            let renewal = Renewal::new(&pause, policy_identity);
            if !renewal.approved(secret)? {
                return Ok(Some(Admission::Held(Hold {
                    reason: format!(
                        "Execution approval or runner identity changed since verification was paused. \
                         Renew this exact attempt interactively with `kvist task run`, or use recovery. {}",
                        pause.reset_guidance(context, task),
                    ),
                    renewal: Some(renewal),
                })));
            }
        }
        Ok(Some(Admission::Ready(pause)))
    }

    fn changed_scopes(&self, current: &Value) -> Vec<&'static str> {
        [
            ("src", "component src/"),
            ("tests", "component tests/"),
            ("contract_tests", "public contract suite"),
            ("manifest", "component Cargo.toml"),
            ("lockfile", "workspace Cargo.lock (Rust build inputs)"),
            ("build_script", "component build.rs"),
        ]
        .into_iter()
        .filter(|(key, _)| {
            self.scopes
                .get(key)
                .is_some_and(|retained| current.get(key) != Some(retained))
        })
        .map(|(_, label)| label)
        .collect()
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
