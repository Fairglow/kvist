use super::*;
use crate::project_state::{self, ProjectState};

const COMMAND: &str = "kvist recover --all";

pub(crate) fn recover_project(
    project_dir: &Path,
    approval: Option<&str>,
) -> Result<RecoveryReport> {
    recover_project_with(project_dir, approval, recover_run)
}

fn recover_project_with(
    project_dir: &Path,
    approval: Option<&str>,
    recover_component: impl Fn(&Path, &Path, bool, Option<&str>) -> Result<RecoveryReport>,
) -> Result<RecoveryReport> {
    let canonical = project_dir
        .canonicalize()
        .map_err(|source| KvistError::Io {
            operation: "identify project for recovery approval",
            path: project_dir.to_path_buf(),
            source,
        })?;
    let mut steps = BTreeMap::new();
    let mut previews = Vec::new();
    let mut skipped = Vec::new();
    let inspection = project_state::inspect_artifacts(project_dir)?;
    if inspection.state != ProjectState::Current {
        return Err(KvistError::TaskProjectNotCurrent {
            project_dir: project_dir.to_path_buf(),
            state: inspection.state.name().to_owned(),
        });
    }
    for (component, directory) in crate::context::task_directories(&inspection)? {
        let label = decisions::component_argument(&component);
        let path = directory.join(LEDGER_PATH);
        match fs::symlink_metadata(&path) {
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => {
                skipped.push(format!("- `{label}`: cannot inspect retained run: {error}"));
                continue;
            }
        }
        match recover_component(project_dir, &component, false, None) {
            Ok(report) => {
                if let Some(token) = report.approval {
                    previews.push(format!("### `{label}`\n\n{}", report.message));
                    steps.insert(component, token);
                }
            }
            Err(error) => skipped.push(format!(
                "- `{label}`: {}",
                crate::presentation::literal(&error.to_string())
            )),
        }
    }
    let skipped = if skipped.is_empty() {
        String::new()
    } else {
        format!("\n\n**Needs separate recovery:**\n\n{}", skipped.join("\n"))
    };
    let encode_error = |source: serde_json::Error| KvistError::VcsCommitFailed {
        reason: format!("cannot encode project recovery plan: {source}"),
    };
    let plan = serde_json::to_vec(&(
        "project-run-recovery-v1",
        canonical.as_os_str().as_encoded_bytes(),
        steps
            .iter()
            .map(|(component, token)| (component.as_os_str().as_encoded_bytes(), token))
            .collect::<Vec<_>>(),
    ))
    .map_err(encode_error)?;
    let token = digest(&plan);
    if let Some(approval) = approval {
        if approval != token || steps.is_empty() {
            return Err(KvistError::VcsCommitFailed {
                reason: format!("project recovery approval does not match; rerun `{COMMAND}`"),
            });
        }
        let mut results = Vec::new();
        let mut partial = false;
        for (component, token) in steps {
            let label = decisions::component_argument(&component);
            match recover_component(project_dir, &component, false, Some(&token)) {
                Ok(report) => {
                    partial |= report.is_partial();
                    results.push(format!("### `{label}`\n\n{}", report.message));
                }
                Err(error) => {
                    partial = true;
                    results.push(format!(
                        "### `{label}`\n\nCould not apply: {}",
                        crate::presentation::literal(&error.to_string())
                    ));
                }
            }
        }
        let message = format!(
            "{}{skipped}\n\nNo task was started or accepted.",
            results.join("\n\n")
        );
        return Ok(if partial {
            RecoveryReport::partial(message)
        } else {
            RecoveryReport::baseline_result(message, true)
        });
    }
    if steps.is_empty() {
        return Ok(RecoveryReport {
            state: RecoveryState::NoRetainedRun,
            message: format!("No retained runs can be recovered in this batch.{skipped}"),
            approval: None,
            apply_command: None,
        });
    }
    Ok(RecoveryReport::preview(
        format!(
            "**Nothing has changed.**\n\n{}{skipped}",
            previews.join("\n\n")
        ),
        token,
        COMMAND,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_approval_rejects_changed_run_and_recovers_exact_original() {
        let (project, context, mut ledger) = super::super::super::tests::recovery_fixture();
        let secret = b"recovery fixture";
        let path = context.component_dir.join(LEDGER_PATH);
        let queue_path = context.component_dir.join("TODOS.yaml");
        let unchanged_queue = fs::read(&queue_path).unwrap();
        let original = fs::read(&path).unwrap();
        let component = |project: &Path, component: &Path, archive, approval: Option<&str>| {
            let context = validate_inspection_context(project, component)?;
            with_recovery_lock(&context, "run-recovery", COMMAND, approval, |apply| {
                recover(&context, archive, apply, || Ok(secret.to_vec()))
            })
        };
        let run = |token| recover_project_with(project.path(), token, component);
        let preview = run(None).unwrap();
        assert_eq!(fs::read(&path).unwrap(), original);
        let token = preview.approval.unwrap();
        assert_eq!(
            preview.apply_command,
            Some(format!("{COMMAND} --approve {token}"))
        );

        ledger.active_item = Some("changed".into());
        save(&context, &mut ledger, secret).unwrap();
        let changed = fs::read(&path).unwrap();
        assert!(run(Some(&token)).is_err());
        assert_eq!(fs::read(&path).unwrap(), changed);

        fs::write(&path, original).unwrap();
        let report = run(Some(&token)).unwrap();
        assert!(matches!(report.state, RecoveryState::Applied));
        assert!(!path.exists());
        assert_eq!(fs::read(&queue_path).unwrap(), unchanged_queue);
        assert!(matches!(
            run(None).unwrap().state,
            RecoveryState::NoRetainedRun
        ));
    }
}
