//! Bounded live diagnostics and separately authorized local controls.
//!
//! Neither interface grants tool authority or produces canonical evidence.

use std::path::{Path, PathBuf};

mod control;
mod journal;

pub use control::{ControlAction, ControlReply, ControlRequest, ControlServer, send_control};
pub use journal::{JournalFollower, JournalRecord, RunJournal};

/// The execution scope that decides where diagnostic outputs are routed.
///
/// Project diagnostics stay inside the identified project root, while
/// standalone diagnostics route to XDG base directories so a run outside any
/// project never writes journals into its working directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiagnosticScope {
    /// Execution within an identified project root.
    Project(PathBuf),
    /// Execution outside any identified project root.
    Standalone,
}

impl DiagnosticScope {
    /// Resolves this scope's diagnostic journal directory, creating it when
    /// absent so a journal can be opened at the resolved pathname.
    pub fn logs_directory(&self) -> Result<PathBuf, crate::Error> {
        match self {
            Self::Project(root) => ensure_directory(&root.join(".kvist/logs")),
            Self::Standalone => ensure_directory(&state_directory().join("kvist/logs")),
        }
    }

    /// Resolves this scope's execution-session directory, creating it when
    /// absent.
    pub fn sessions_directory(&self) -> Result<PathBuf, crate::Error> {
        match self {
            Self::Project(root) => ensure_directory(&root.join(".kvist/sessions")),
            Self::Standalone => ensure_directory(&data_directory().join("kvist/sessions")),
        }
    }

    /// Resolves this scope's transcript directory, creating it when absent.
    pub fn transcripts_directory(&self) -> Result<PathBuf, crate::Error> {
        match self {
            Self::Project(root) => ensure_directory(&root.join(".kvist/transcripts")),
            Self::Standalone => ensure_directory(&data_directory().join("kvist/transcripts")),
        }
    }

    /// Resolves the journal pathname for one run inside this scope's log
    /// directory. The run ID passes the journal identifier sanitization rule
    /// before it reaches the filesystem, so no caller-controlled text can
    /// redirect the destination.
    pub fn journal_path(&self, run_id: &str) -> Result<PathBuf, crate::Error> {
        if !identifier(run_id) || matches!(run_id, "." | "..") {
            return Err(invalid(
                "run ID must be a bounded filesystem-safe identifier",
            ));
        }
        Ok(self.logs_directory()?.join(format!("{run_id}.jsonl")))
    }
}

fn ensure_directory(path: &Path) -> Result<PathBuf, crate::Error> {
    std::fs::create_dir_all(path).map_err(|source| crate::Error::Io {
        operation: "create diagnostic directory",
        path: path.to_owned(),
        source,
    })?;
    Ok(path.to_owned())
}

/// Standalone diagnostic state root: `$XDG_STATE_HOME`, falling back to the
/// absolute `HOME` base and finally the documented relative `sav` store.
fn state_directory() -> PathBuf {
    absolute_environment_path("XDG_STATE_HOME")
        .or_else(|| absolute_environment_path("HOME").map(|home| home.join(".local/state")))
        .unwrap_or_else(|| PathBuf::from("sav"))
}

/// Standalone diagnostic data root: `$XDG_DATA_HOME`, falling back to the
/// absolute `HOME` base and finally the documented relative `sav` store.
fn data_directory() -> PathBuf {
    absolute_environment_path("XDG_DATA_HOME")
        .or_else(|| absolute_environment_path("HOME").map(|home| home.join(".local/share")))
        .unwrap_or_else(|| PathBuf::from("sav"))
}

fn absolute_environment_path(name: &str) -> Option<PathBuf> {
    let path = PathBuf::from(std::env::var_os(name)?);
    if path.as_os_str().is_empty() || !path.is_absolute() {
        return None;
    }
    Some(path)
}

/// Binds explicit private process controls to one runtime's bounded mailbox.
///
/// Guidance cannot start work. The returned listener must remain owned by the
/// host, and its pathname must not be placed in agent context or journals.
pub fn bind_runtime_controls(
    controls: &crate::runtime::ControlMailbox,
    cancellation: &crate::CancellationToken,
) -> crate::Result<ControlServer> {
    let controls = controls.clone();
    let cancellation = cancellation.clone();
    ControlServer::bind(move |request| match request.action {
        ControlAction::Cancel => match controls.cancel_active(&cancellation) {
            Ok(true) => ControlReply::cancellation_requested(request.id),
            Ok(false) => ControlReply::rejected(request.id, "no active run"),
            Err(_) => ControlReply::rejected(request.id, "runtime control is unavailable"),
        },
        ControlAction::Guide { text } => match controls.steer(text) {
            Ok(id) => {
                let mut reply = ControlReply::queued(request.id);
                reply.message = Some(format!("guidance #{} accepted; not yet delivered", id.0));
                reply
            }
            Err(error) => ControlReply::rejected(request.id, error.to_string()),
        },
    })
}

fn invalid(reason: impl Into<String>) -> crate::Error {
    crate::Error::Observation {
        reason: reason.into(),
    }
}

fn identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b':'))
}
