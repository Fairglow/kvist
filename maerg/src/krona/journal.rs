use std::{
    fs::{self, File, OpenOptions},
    io,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::PathBuf,
};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use skott::krona::{Boundary, Handoff, ResultBinding};

use super::Project;
use crate::file_io::{read_text_bounded, replace_file_atomically, write_new_bytes_atomically};

pub(crate) const RESULT_BYTES: usize = 1024 * 1024;
// Eight admitted step bodies plus space for their metadata and framing.
const MAX_JOURNAL: usize = 10 * RESULT_BYTES;
const MAX_HISTORY: usize = 160 * 1024;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Disposition {
    NotStarted,
    Running,
    Success,
    Failure,
    Cancelled,
    Unknown,
    Skipped,
}

#[derive(Deserialize, Serialize)]
pub(crate) struct Record {
    version: u32,
    pub(crate) id: String,
    pub(crate) request: String,
    previous: Option<String>,
    scope: String,
    owner: String,
    request_digest: String,
    pub(crate) boundary: Boundary,
    pub(crate) recap: String,
    pub(crate) steps: Vec<Step>,
    pub(crate) settled: bool,
    pub(crate) pending_interpretation: bool,
}

#[derive(Deserialize, Serialize)]
pub(crate) struct Step {
    command: String,
    argv_digest: String,
    binding: Option<ResultBinding>,
    pub(crate) disposition: Disposition,
    pub(crate) result: Value,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) sessions: Vec<String>,
}

pub(crate) struct Journal {
    dir: PathBuf,
    scope: String,
    owner: String,
    identity: (u64, u64),
    lock_identity: (u64, u64),
    _lock: File,
}

impl Journal {
    pub(crate) fn directory(scope: &Project, managed: bool) -> io::Result<PathBuf> {
        let base = if managed {
            scope.root.join(".kvist/sessions")
        } else {
            let data = std::env::var_os("XDG_DATA_HOME")
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
                .or_else(|| {
                    std::env::var_os("HOME")
                        .map(PathBuf::from)
                        .filter(|path| path.is_absolute())
                        .map(|home| home.join(".local/share"))
                })
                .ok_or_else(|| {
                    io::Error::other("Set an absolute XDG_DATA_HOME or HOME for Kvist sessions")
                })?;
            data.join("kvist/sessions")
        };
        Ok(base.join("krona").join(scope_digest(scope)))
    }

    pub(crate) fn open(scope: &Project, managed: bool) -> io::Result<Self> {
        let dir = Self::directory(scope, managed)?;
        crate::bark::tui::storage::private_directory(&dir)?;
        let metadata = crate::file_io::open_directory_no_links(&dir)?.metadata()?;
        if metadata.mode() & 0o077 != 0 || metadata.uid() != nix::unistd::geteuid().as_raw() {
            return Err(io::Error::other("Krona session directory is not private"));
        }
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .mode(0o600)
            .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
            .open(dir.join("owner.lock"))?;
        let lock_meta = lock.metadata()?;
        if !lock_meta.is_file()
            || lock_meta.nlink() != 1
            || lock_meta.mode() & 0o077 != 0
            || lock_meta.uid() != metadata.uid()
        {
            return Err(io::Error::other(
                "Krona owner lock is not a private regular file",
            ));
        }
        lock.try_lock().map_err(|error| {
            io::Error::other(format!(
                "Krona session already has an owner or cannot be locked: {error}"
            ))
        })?;
        Ok(Self {
            dir,
            scope: scope_digest(scope),
            owner: nonce()?,
            identity: (metadata.dev(), metadata.ino()),
            lock_identity: (lock_meta.dev(), lock_meta.ino()),
            _lock: lock,
        })
    }

    fn current(&self) -> io::Result<()> {
        let metadata = crate::file_io::open_directory_no_links(&self.dir)?.metadata()?;
        let lock = std::fs::symlink_metadata(self.dir.join("owner.lock"))?;
        if (metadata.dev(), metadata.ino()) != self.identity
            || (lock.dev(), lock.ino()) != self.lock_identity
            || lock.nlink() != 1
            || lock.mode() & 0o077 != 0
            || metadata.mode() & 0o077 != 0
        {
            return Err(io::Error::other("Krona session directory changed"));
        }
        Ok(())
    }

    pub(crate) fn admit(
        &self,
        operator: &str,
        previous: Option<&str>,
        handoff: &Handoff,
        labels: Vec<String>,
        redactions: &[String],
    ) -> io::Result<Record> {
        self.current()?;
        let latest = self.latest()?;
        if latest.as_ref().is_some_and(|record| {
            !record.settled
                || record
                    .steps
                    .iter()
                    .any(|step| step.disposition == Disposition::Unknown)
        }) {
            return Err(io::Error::other(
                "A retained handoff has an unconfirmed effect. Inspect Bark and native Maerg evidence before recovering it; no command will be replayed.",
            ));
        }
        let request_digest = digest(operator.as_bytes());
        let proposed = handoff
            .steps
            .iter()
            .map(|step| serde_json::to_vec(&step.arguments).map(|args| digest(&args)))
            .collect::<Result<Vec<_>, _>>()?;
        let request = if let Some(previous) = previous {
            let record = latest
                .filter(|record| {
                    record.id == previous
                        && record.owner == self.owner
                        && record.settled
                        && !record.pending_interpretation
                        && record.request_digest == request_digest
                })
                .ok_or_else(|| io::Error::other("No matching live interpreted Bark boundary"))?;
            let request = record.request.clone();
            let mut entry = Some(record);
            for depth in 1..=4 {
                let Some(record) = entry.take() else { break };
                if depth == 4 {
                    return Err(io::Error::other(
                        "Bark continuation limit reached; submit a new request",
                    ));
                }
                if record.steps.iter().any(|step| {
                    proposed.contains(&step.argv_digest)
                        && !matches!(
                            step.disposition,
                            Disposition::Skipped | Disposition::NotStarted
                        )
                }) {
                    return Err(io::Error::other(
                        "The request already attempted that command; it will not be replayed. Submit a new request if you intend to run it again.",
                    ));
                }
                entry = record
                    .previous
                    .as_deref()
                    .map(|id| self.read(id))
                    .transpose()?;
            }
            request
        } else {
            nonce()?
        };
        let record = Record {
            version: 1,
            id: nonce()?,
            request,
            previous: previous.map(str::to_owned),
            scope: self.scope.clone(),
            owner: self.owner.clone(),
            request_digest,
            boundary: handoff.boundary,
            recap: redact_text(&handoff.recap, redactions),
            steps: handoff
                .steps
                .iter()
                .zip(labels.into_iter().zip(proposed))
                .map(|(step, (command, argv_digest))| Step {
                    command,
                    argv_digest,
                    binding: step.binding,
                    disposition: Disposition::NotStarted,
                    result: Value::Null,
                    sessions: Vec::new(),
                })
                .collect(),
            settled: false,
            pending_interpretation: false,
        };
        let data = serde_json::to_vec(&record)?;
        write_new_bytes_atomically(&self.record_path(&record.id), &data)
            .map_err(io::Error::other)?;
        replace_file_atomically(&self.dir.join("latest"), &record.id).map_err(io::Error::other)?;
        Ok(record)
    }

    pub(crate) fn save(&self, record: &Record) -> io::Result<()> {
        self.current()?;
        if record.scope != self.scope
            || record.owner != self.owner
            || read_text_bounded(&self.dir.join("latest"), 64)? != record.id
        {
            return Err(io::Error::other("Foreign or stale Krona handoff owner"));
        }
        let data = serde_json::to_string(record)?;
        if data.len() > MAX_JOURNAL {
            return Err(io::Error::other("Krona handoff record exceeds its bound"));
        }
        replace_file_atomically(&self.record_path(&record.id), &data).map_err(io::Error::other)
    }

    pub(crate) fn latest(&self) -> io::Result<Option<Record>> {
        self.current()?;
        let id = match read_text_bounded(&self.dir.join("latest"), 64) {
            Ok(id) => id,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                for entry in fs::read_dir(&self.dir)? {
                    let entry = entry?;
                    if entry
                        .file_name()
                        .to_str()
                        .is_some_and(|name| name.starts_with("handoff-") && name.ends_with(".json"))
                    {
                        return Err(io::Error::other(
                            "Krona journal index is missing with retained handoffs present; no command will be replayed",
                        ));
                    }
                }
                return Ok(None);
            }
            Err(error) => return Err(error),
        };
        self.read(&id).map(Some)
    }

    pub(crate) fn read(&self, id: &str) -> io::Result<Record> {
        self.current()?;
        if id.len() != 32 || !id.bytes().all(|ch| ch.is_ascii_hexdigit()) {
            return Err(io::Error::other("Invalid retained Krona handoff ID"));
        }
        let record: Record =
            serde_json::from_str(&read_text_bounded(&self.record_path(id), MAX_JOURNAL)?)?;
        if record.version != 1
            || record.id != id
            || record.scope != self.scope
            || record.steps.is_empty()
            || record.steps.len() > 8
        {
            return Err(io::Error::other(
                "Incompatible or foreign Krona handoff journal",
            ));
        }
        Ok(record)
    }

    pub(crate) fn load_history(&self) -> io::Result<Vec<String>> {
        self.current()?;
        let path = self.dir.join("conversation.json");
        match read_text_bounded(&path, MAX_HISTORY) {
            Ok(text) => serde_json::from_str(&text).map_err(io::Error::other),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(error) => Err(error),
        }
    }

    pub(crate) fn save_history(&self, history: &[String], redactions: &[String]) -> io::Result<()> {
        self.current()?;
        let mut blocks = Vec::new();
        let mut total = 0;
        for block in history.iter().rev() {
            if block.starts_with("**Retained Bark handoff `handoff:") {
                continue;
            }
            let redacted = redact_text(block, redactions);
            total += serde_json::to_vec(&redacted)?.len() + 1;
            if total >= MAX_HISTORY - 2 {
                break;
            }
            blocks.push(redacted);
        }
        blocks.reverse();
        replace_file_atomically(
            &self.dir.join("conversation.json"),
            &serde_json::to_string(&blocks)?,
        )
        .map_err(io::Error::other)
    }

    fn record_path(&self, id: &str) -> PathBuf {
        self.dir.join(format!("handoff-{id}.json"))
    }
}

pub(crate) fn scope_digest(scope: &Project) -> String {
    let mut hash = Sha256::new();
    hash.update(scope.root.as_os_str().as_encoded_bytes());
    hash.update(scope.identity.0.to_be_bytes());
    hash.update(scope.identity.1.to_be_bytes());
    hex::encode(hash.finalize())
}

pub(crate) fn digest(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

pub(crate) fn redact_text(text: &str, values: &[String]) -> String {
    crate::presentation::redact(text, values)
        .split_inclusive('\n')
        .map(|line| {
            let lower = line.to_ascii_lowercase();
            if lower.contains("authorization:")
                || lower.contains("bearer ")
                || lower.contains("private key")
                || lower.contains("password=")
                || lower.contains("password:")
                || lower.contains("api_key=")
                || lower.contains("api-key=")
                || lower.contains("api key:")
                || lower.contains("api key=")
                || lower.contains("token=")
                || lower.contains("://") && lower.contains('@')
            {
                "[Sensitive line omitted]\n".to_owned()
            } else {
                line.to_owned()
            }
        })
        .collect()
}

pub(crate) fn redact_result(value: &mut Value, values: &[String]) {
    match value {
        Value::String(text) => *text = redact_text(text, values),
        Value::Array(entries) => entries
            .iter_mut()
            .for_each(|entry| redact_result(entry, values)),
        Value::Object(entries) => {
            *entries = std::mem::take(entries)
                .into_iter()
                .map(|(key, mut entry)| {
                    if matches!(
                        key.to_ascii_lowercase().as_str(),
                        "approval"
                            | "authorization"
                            | "password"
                            | "token"
                            | "api_key"
                            | "secret"
                            | "access_token"
                            | "refresh_token"
                            | "client_secret"
                            | "credentials"
                    ) {
                        entry = Value::String("[Sensitive value omitted]".into());
                    } else {
                        redact_result(&mut entry, values);
                    }
                    (redact_text(&key, values), entry)
                })
                .collect();
        }
        _ => {}
    }
}

fn nonce() -> io::Result<String> {
    let mut nonce = [0; 16];
    getrandom::fill(&mut nonce).map_err(|error| io::Error::other(error.to_string()))?;
    Ok(hex::encode(nonce))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use skott::krona::HandoffStep;

    #[test]
    fn large_batch_results_survive_journal_round_trip() {
        let directory = tempfile::tempdir().unwrap();
        let scope = Project::pin(directory.path()).unwrap();
        let journal = Journal::open(&scope, true).unwrap();
        let mut record = journal
            .admit(
                "Inspect work",
                None,
                &Handoff {
                    steps: ["status", "format"]
                        .map(|command| HandoffStep {
                            arguments: vec![command.into()],
                            binding: None,
                        })
                        .into(),
                    boundary: Boundary::Batch,
                    recap: String::new(),
                },
                vec!["status".into(), "format".into()],
                &[],
            )
            .unwrap();
        let body = json!({"content": "observed output ".repeat(6000)});
        for step in &mut record.steps {
            step.disposition = Disposition::Success;
            step.result = body.clone();
        }
        record.settled = true;
        journal.save(&record).unwrap();
        let restored = journal.latest().unwrap().unwrap();
        assert!(restored.settled);
        assert_eq!(restored.steps.len(), 2);
        assert!(
            restored
                .steps
                .iter()
                .all(|step| { step.disposition == Disposition::Success && step.result == body })
        );
    }
}
