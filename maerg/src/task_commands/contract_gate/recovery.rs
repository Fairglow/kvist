use super::*;
use crate::file_io::write_new_bytes_atomically;

const REASON_LIMIT: usize = 512;
const RECEIPT_LIMIT: u64 = 8192;

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Binding {
    component: String,
    task_id: String,
    task_definition: String,
    hold: String,
    failed_attempt: String,
    retained_suite: String,
    corrected_suite: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    binding: Binding,
    journal: String,
    reason: String,
    authentication_tag: String,
}

impl Binding {
    pub(super) fn new(
        context: &TaskContext,
        queue: &TaskQueue,
        task: &Task,
        event: &Value,
        hold: &Hold,
        corrected_suite: &str,
    ) -> Result<Self> {
        let identity = context
            .component_dir
            .canonicalize()
            .map_err(|source| KvistError::Io {
                operation: "identify component for contract fixture recovery",
                path: context.component_dir.clone(),
                source,
            })?;
        let failed_attempt = event["attempt_id"].as_str().ok_or_else(|| {
            journal_error(
                &context.component_dir,
                "contract hold is missing its attempt ID",
            )
        })?;
        Ok(Self {
            component: digest(identity.as_os_str().as_encoded_bytes()),
            task_id: task.id.clone(),
            task_definition: verification_pause::task_binding(queue, task)?,
            hold: digest(&encode(&context.component_dir, event)?),
            failed_attempt: failed_attempt.to_owned(),
            retained_suite: hold.suite_digest.clone(),
            corrected_suite: corrected_suite.to_owned(),
        })
    }

    fn path(&self, context: &TaskContext) -> Result<PathBuf> {
        let local = context.component_dir.join(".kvist");
        let directory = local.join("contract-recovery");
        for path in [&local, &directory] {
            continuous::recovery::validate_directory(path)?;
        }
        let key = digest(&encode(&directory, self)?);
        Ok(directory.join(format!("{}.json", &key["sha256:".len()..])))
    }

    pub(super) fn approved(
        &self,
        context: &TaskContext,
        secret: impl FnOnce() -> Result<Vec<u8>>,
    ) -> Result<bool> {
        let path = self.path(context)?;
        let meta = match fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_file() && !is_link_like(&meta) => meta,
            Ok(_) => {
                return Err(journal_error(
                    &path,
                    "contract fixture receipt is not a regular file",
                ));
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(source) => {
                return Err(KvistError::Io {
                    operation: "inspect contract fixture receipt",
                    path,
                    source,
                });
            }
        };
        let bytes = read_bounded_regular_file(&path, &meta, RECEIPT_LIMIT)?;
        let receipt: Receipt = serde_json::from_slice(&bytes).map_err(|error| {
            journal_error(&path, &format!("invalid contract fixture receipt: {error}"))
        })?;
        if receipt.binding != *self
            || !valid_digest(&receipt.journal)
            || !bool::from(subtle::ConstantTimeEq::ct_eq(
                receipt.authentication_tag.as_bytes(),
                receipt.tag(&path, &secret()?)?.as_bytes(),
            ))
        {
            return Err(journal_error(
                &path,
                "contract fixture receipt is not authenticated for these inputs",
            ));
        }
        Ok(true)
    }
}

impl Receipt {
    fn tag(&self, path: &Path, secret: &[u8]) -> Result<String> {
        let material = encode(
            path,
            &(
                "contract-fixture-receipt-v1",
                &self.binding,
                &self.journal,
                &self.reason,
            ),
        )?;
        Ok(hmac_sha256(secret, &material))
    }
}

fn encode<T: Serialize>(path: &Path, value: &T) -> Result<Vec<u8>> {
    serde_json::to_vec(value).map_err(|error| {
        journal_error(
            path,
            &format!("cannot encode contract fixture recovery: {error}"),
        )
    })
}

pub(super) fn command(context: &TaskContext, task: &Task, reason: &str) -> String {
    format!(
        "kvist recover {} contract {} --reason={}",
        decisions::component_argument(&context.component_path),
        decisions::shell_token(task.public_id()),
        decisions::shell_token(reason)
    )
}

pub(crate) fn recover_contract_suite(
    project_dir: &Path,
    component: &Path,
    task_id: &str,
    reason: &str,
    approval: Option<&str>,
) -> Result<RecoveryReport> {
    let context = validate_inspection_context(project_dir, component)?;
    if !crate::task_queue::valid_task_id(task_id) {
        return Err(journal_error(&context.component_dir, "invalid task ID"));
    }
    if reason.trim().is_empty()
        || reason.len() > REASON_LIMIT
        || reason.chars().any(char::is_control)
    {
        return Err(journal_error(
            &context.component_dir,
            "fixture recovery requires a nonblank, single-line reason of at most 512 bytes",
        ));
    }
    let operation = "contract-fixture-recovery";
    let preview = format!(
        "kvist recover {} contract {task_id} --reason REASON",
        decisions::component_argument(&context.component_path)
    );
    continuous::recovery::with_recovery_lock(&context, operation, &preview, approval, |apply| {
        let config = crate::config::load(&context.project_dir)?;
        if config.task_run.uses_detached() {
            return Err(journal_error(
                &context.component_dir,
                "contract fixture recovery is only supported for shared-checkout runs",
            ));
        }
        let (queue, queue_digest) = read_queue_snapshot(&context.component_dir)?;
        let task = public_phase(&context, &queue, task_id)?;
        if task.kind != TaskKind::ContractTest
            || !matches!(task.status, TaskStatus::Pending | TaskStatus::Blocked)
            || task.regression_tests.is_empty()
        {
            return Err(journal_error(
                &context.component_dir,
                "select a pending or blocked public-contract phase with named assertions",
            ));
        }
        retry_all::ensure_no_pending(&context.component_dir)?;
        guard_known_attempt_journals(&context.component_dir, &queue)?;
        ensure_component_attempts_recovered_except(&context.component_dir, &queue, None)?;
        review(
            &context,
            &queue,
            &queue_digest,
            task,
            reason,
            apply,
            load_existing_recovery_secret,
        )
    })
}

fn review(
    context: &TaskContext,
    queue: &TaskQueue,
    queue_digest: &str,
    task: &Task,
    reason: &str,
    apply: Option<(&str, &TaskLock)>,
    secret: impl Fn() -> Result<Vec<u8>>,
) -> Result<RecoveryReport> {
    let journal_path = existing_attempt_path(&context.component_dir, &task.id);
    let journal = read_attempt_journal(&journal_path)?;
    let (hold, event) = latest_hold(&journal_path, &journal, task)?.ok_or_else(|| {
        journal_error(
            &journal_path,
            "no retained public-contract assertion failure to reconcile",
        )
    })?;
    let suite = crate::contract_tests::required(&context.project_dir, &context.component_dir)?;
    let corrected = contract_suite_digest(context.source())?;
    if corrected == hold.suite_digest {
        return Err(journal_error(
            &journal_path,
            "the suite is unchanged; schedule and complete a linked implementation correction",
        ));
    }
    let binding = Binding::new(context, queue, task, event, &hold, &corrected)?;
    let token = digest(&encode(
        &journal_path,
        &(
            "contract-fixture-recovery-v1",
            &binding,
            queue_digest,
            &journal.digest,
            reason,
        ),
    )?);
    let item = task.public_id();
    let component = decisions::component_argument(&context.component_path);
    let retry = if task.status == TaskStatus::Blocked {
        format!(
            "Return the task to pending with `kvist recover {component} task {item}`, then run `kvist task run {component} {item}`."
        )
    } else {
        format!(
            "Run `kvist task run {component} {item}` under the current approved execution policy."
        )
    };
    if apply.is_some_and(|(supplied, _)| supplied != token) {
        return Err(journal_error(
            &journal_path,
            "contract fixture approval is stale; refresh the preview",
        ));
    }
    let receipt_path = binding.path(context)?;
    let success = format!(
        "The corrected suite for `{item}` is recorded for reverification only in `{}`. No task state changed and no tests ran. {retry}",
        receipt_path.display(),
    );
    if binding.approved(context, &secret)? {
        return Ok(RecoveryReport::recorded(success, true));
    }
    let Some((_, lock)) = apply else {
        return Ok(RecoveryReport::preview(
            format!(
                "**Nothing has changed.** Review `{}` ({}) and the fixture diff in `{}`. Approve only a correction that preserves the promised assertions.\n\nRetained suite: `{}`\n\nCorrected suite: `{corrected}`\n\nNamed cases: {}\n\nReason:\n{}\n\nApproval records the two suite digests without changing the queue, tests, Git, or original journal. {retry}",
                journal_path.display(),
                binding.failed_attempt,
                suite.display(),
                hold.suite_digest,
                task.regression_tests.join(", "),
                crate::presentation::fence(reason, "text"),
            ),
            token,
            &command(context, task, reason),
        ));
    };
    let mut receipt = Receipt {
        binding,
        journal: journal.digest,
        reason: reason.to_owned(),
        authentication_tag: String::new(),
    };
    receipt.authentication_tag = receipt.tag(&receipt_path, &secret()?)?;
    let bytes = encode(&receipt_path, &receipt)?;
    lock.revalidate()?;
    if current_queue_digest(&context.component_dir)? != queue_digest
        || read_attempt_journal(&journal_path)?.digest != receipt.journal
        || contract_suite_digest(context.source())? != corrected
    {
        return Err(journal_error(
            &journal_path,
            "contract fixture recovery inputs changed; refresh the preview",
        ));
    }
    let directory = context
        .component_dir
        .join(".kvist")
        .join("contract-recovery");
    continuous::checked_directory(&context.component_dir.join(".kvist"))?;
    continuous::checked_directory(&directory)?;
    write_new_bytes_atomically(&receipt_path, &bytes)?;
    sync_directory(&directory)?;
    Ok(RecoveryReport::recorded(success, false))
}

#[cfg(test)]
mod tests {
    use super::{super::tests::task, *};

    #[test]
    fn reviewed_suite_is_exact_and_does_not_release_siblings() {
        let project = tempfile::tempdir().unwrap();
        crate::init::initialize(project.path()).unwrap();
        let context = TaskContext {
            project_dir: project.path().to_owned(),
            component_dir: project.path().join("src"),
            component_path: PathBuf::from("."),
        };
        let suite = project.path().join("tests/src");
        fs::create_dir_all(&suite).unwrap();
        let entry = suite.join("contract.rs");
        fs::write(&entry, "old fixture").unwrap();
        fs::write(
            context.component_dir.join("Cargo.toml"),
            "[[test]]\nname = \"kvist-contract\"\npath = \"../tests/src/contract.rs\"\n",
        )
        .unwrap();
        let mut queue = read_queue(&context.component_dir).unwrap();
        let mut held = task("held-contract", TaskKind::ContractTest, TaskStatus::Pending);
        let mut sibling = task(
            "sibling-contract",
            TaskKind::ContractTest,
            TaskStatus::Pending,
        );
        for phase in [&mut held, &mut sibling] {
            phase.depends_on.push("development".into());
        }
        queue.tasks.extend([
            task(
                "development",
                TaskKind::Implementation,
                TaskStatus::Completed,
            ),
            held.clone(),
            sibling.clone(),
        ]);
        let queue_bytes = serialize(&queue).unwrap();
        fs::write(context.component_dir.join("TODOS.yaml"), &queue_bytes).unwrap();
        let queue_digest = digest(queue_bytes.as_bytes());
        let journal = attempt_path(&context.component_dir, &held.id).unwrap();
        retain(context.source(), &journal, &held, "attempt-0001", &queue).unwrap();
        let original = fs::read(&journal).unwrap();

        let reason = "Use the fixture outcome for the current lane";
        let secret = || Ok(b"fixture recovery secret".to_vec());
        let preview = || review(&context, &queue, &queue_digest, &held, reason, None, secret);
        let ready =
            |phase| ready_with_secret(&context, context.source(), phase, &queue, None, secret);
        assert!(
            preview().is_err(),
            "the old suite needs a linked development fix"
        );
        fs::write(&entry, "corrected fixture").unwrap();
        let approval = preview().unwrap().approval.unwrap();
        assert!(ready(&held).is_err(), "preview grants no admission");
        let at = Timestamp::now().unwrap();
        let lock = TaskLock::for_context(&context, "fixture-recovery-test", &at).unwrap();
        let apply = || {
            review(
                &context,
                &queue,
                &queue_digest,
                &held,
                reason,
                Some((&approval, &lock)),
                secret,
            )
        };
        fs::write(&entry, "different fixture").unwrap();
        assert!(matches!(apply(), Err(error) if error.to_string().contains("stale")));
        fs::write(&entry, "corrected fixture").unwrap();
        apply().unwrap();
        lock.release().unwrap();
        assert_eq!(fs::read(&journal).unwrap(), original);
        assert_eq!(
            current_queue_digest(&context.component_dir).unwrap(),
            queue_digest
        );
        let suite_digest = ready(&held).unwrap().unwrap();
        assert!(
            ready(&sibling).is_err(),
            "approval does not release a shared-suite sibling"
        );
        fs::write(&entry, "different fixture").unwrap();
        let scopes = verification_source_scopes(context.source()).unwrap();
        assert!(require_suite(&scopes, Some(&suite_digest)).is_err());
        assert!(
            ready(&held).is_err(),
            "edited fixture requires another review"
        );

        fs::write(&entry, "corrected fixture").unwrap();
        let old = read_attempt_journal(&journal).unwrap();
        let (hold, event) = latest_hold(&journal, &old, &held).unwrap().unwrap();
        let binding = Binding::new(&context, &queue, &held, event, &hold, &suite_digest).unwrap();
        let path = binding.path(&context).unwrap();
        let mut receipt: Receipt = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        receipt.reason.push_str(" (tampered)");
        fs::write(&path, serde_json::to_vec(&receipt).unwrap()).unwrap();
        assert!(
            ready(&held)
                .unwrap_err()
                .to_string()
                .contains("not authenticated")
        );

        let scopes = verification_source_scopes(context.source()).unwrap();
        let failed = VerificationResult {
            success: false,
            command: "cargo test".into(),
            exit_code: Some(101),
            timed_out: false,
            output_limit_exceeded: false,
            cancelled: false,
            process_limit_exceeded: false,
            nested_sandbox: false,
            tests_failed: true,
            named_unobserved: Vec::new(),
            stdout: String::new(),
            stderr: String::new(),
        };
        let journal = attempt_path(&context.component_dir, &held.id).unwrap();
        let attempt = next_attempt_id(&context.component_dir, &held, &queue.tasks).unwrap();
        record_verification(&journal, &held, &attempt, &queue, &failed, &scopes).unwrap();
        assert!(fs::read(&journal).unwrap().starts_with(&original));
        assert!(
            ready(&held)
                .unwrap_err()
                .to_string()
                .contains("separate implementation task")
        );
    }
}
