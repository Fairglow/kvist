//! Bounded diagnostic captures are kept outside the lifecycle journal.

use super::*;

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
    let relative = Path::new(".kvist/logs");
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
