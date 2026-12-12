//! Bounded diagnostic captures are kept outside the lifecycle journal.

use super::*;

const LOG_DIRECTORY: &str = ".kvist/logs";

pub(super) fn retain_cargo_diagnostics(
    context: &TaskContext,
    config: &crate::config::ProjectConfig,
    label: &str,
    command: &str,
    result: &crate::sandbox::ExecutionResult,
) -> String {
    let redactions = evidence_redactions(config);
    let redact =
        |bytes: &[u8]| crate::presentation::redact(&String::from_utf8_lossy(bytes), &redactions);
    match retain(
        context,
        label,
        command,
        &redact(&result.output.stdout),
        &redact(&result.output.stderr),
    ) {
        Ok(Some(path)) => format!(
            "; retained diagnostic: {}",
            context.component_dir.join(path).display()
        ),
        Ok(None) => String::new(),
        Err(error) => format!("; could not retain the diagnostic: {error}"),
    }
}

pub(super) fn retain(
    context: &TaskContext,
    task_id: &str,
    command: &str,
    stdout: &str,
    stderr: &str,
) -> Result<Option<PathBuf>> {
    if stdout.is_empty() && stderr.is_empty() {
        return Ok(None);
    }
    let relative = Path::new(LOG_DIRECTORY);
    let directory = context.component_dir.join(relative);
    continuous::checked_directory(&context.component_dir.join(".kvist"))?;
    continuous::checked_directory(&directory)?;
    let recording_error = |source| KvistError::Io {
        operation: "retain redacted verification log",
        path: directory.clone(),
        source,
    };
    let mut log = tempfile::Builder::new()
        .prefix(&format!("verify-{task_id}-"))
        .suffix(".log")
        .tempfile_in(&directory)
        .map_err(recording_error)?;
    write!(
        log,
        "Command: {command}\n\nStdout:\n{stdout}\n\nStderr:\n{stderr}\n"
    )
    .and_then(|()| log.as_file().sync_all())
    .map_err(recording_error)?;
    let (_, path) = log.keep().map_err(|error| recording_error(error.error))?;
    sync_directory(&directory)?;
    let name = path
        .file_name()
        .ok_or_else(|| journal_error(&path, "verification log has no file name"))?;
    Ok(Some(relative.join(name)))
}

pub(super) fn retain_named_contract(
    context: &TaskContext,
    task_id: &str,
    result: &VerificationResult,
) -> Result<PathBuf> {
    let command = format!(
        "cargo {}",
        galla::protocol::CARGO_CONTRACT_TEST_ARGS.join(" ")
    );
    if !result.success || result.command != command {
        return Err(KvistError::ReviewVerificationHold {
            reason: format!(
                "no passing named-test result from the registered Cargo target for `{task_id}`"
            ),
        });
    }
    retain(
        context,
        task_id,
        &result.command,
        &result.stdout,
        &result.stderr,
    )?
    .ok_or_else(|| KvistError::ReviewVerificationHold {
        reason: format!("no verifier log was produced for `{task_id}`; retry verification"),
    })
}

pub(super) fn is_retained(context: &TaskContext, relative: &Path) -> Result<bool> {
    let directory = Path::new(LOG_DIRECTORY);
    if !crate::contract_tests::immediate_file(directory, relative) {
        return Ok(false);
    }
    let path = context.component_dir.join(relative);
    match fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.is_file() => {
            crate::authoring::apply::verify_no_follow_ancestors(
                &context.component_dir,
                Some(context.component_dir.join(directory)),
            )?;
            Ok(true)
        }
        Ok(_) => Ok(false),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(source) => Err(KvistError::Io {
            operation: "inspect retained verification log",
            path,
            source,
        }),
    }
}
