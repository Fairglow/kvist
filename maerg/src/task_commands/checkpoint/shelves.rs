//! Private detached worktrees and durable pins. These operations do not publish tasks.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{DirBuilder, Metadata};
use std::os::unix::fs::DirBuilderExt;

use super::*;
use crate::file_io::{replace_file_atomically, sync_directory, write_new_file_atomically};
use crate::sandbox::TaskSource;
use crate::task_commands::{
    MAX_ATTEMPT_JOURNAL_BYTES, TaskKind, TaskLock, existing_attempt_path, hmac_sha256,
    valid_attempt_id, valid_digest,
};
use crate::task_queue::valid_task_id;

mod landing;
mod queue;
mod replay;
mod tree;

const STORAGE: &str = ".kvist/task-shelves";
const RECEIPT: &str = "receipt.json";
const LOCK_REASON: &str = "Kvist detached task shelf";
const VERSION: u32 = 1;
const MAX_RECEIPT_BYTES: u64 = 2 * 1024 * 1024;
const GIT_MARKER_BYTES: u64 = 8192;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Binding {
    project: PathBuf,
    git_dir: PathBuf,
    component: String,
    item: String,
    definition: String,
    policy: String,
    branch: String,
    base: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Phase {
    pub(super) task_id: String,
    pub(super) kind: TaskKind,
    pub(super) attempt: String,
}

impl Phase {
    fn validate(&self) -> Result<()> {
        reject(
            !valid_task_id(&self.task_id) || !valid_attempt_id(&self.attempt),
            "invalid private phase attempt binding",
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct JournalBoundary {
    length: usize,
    digest: String,
}

impl JournalBoundary {
    fn at(journal: &str) -> Self {
        Self {
            length: journal.len(),
            digest: digest(journal.as_bytes()),
        }
    }

    fn suffix<'a>(&self, journal: &'a str) -> Result<&'a str> {
        let before = journal
            .get(..self.length)
            .filter(|prefix| digest(prefix.as_bytes()) == self.digest)
            .ok_or_else(|| fail("attempt journal no longer matches the recorded lineage"))?;
        Ok(&journal[before.len()..])
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Pin {
    tree: String,
    phase: Phase,
    journal: JournalBoundary,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Registration {
    admin: PathBuf,
    device: u64,
    inode: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "kebab-case", deny_unknown_fields)]
enum State {
    Materializing,
    Replaying,
    Running {
        registration: Registration,
        phase: Phase,
        journal_before: JournalBoundary,
    },
    Parked {
        registration: Registration,
    },
    Landing {
        registration: Registration,
        prepared: landing::PreparedLanding,
    },
    Published {
        registration: Registration,
        commit: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    version: u32,
    binding: Binding,
    state: State,
    saved: Option<Pin>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    record: Record,
    authentication_tag: String,
}

pub(super) struct Store<'a> {
    context: &'a TaskContext,
    lock: &'a TaskLock,
    secret: &'a [u8],
    slot: PathBuf,
    key: String,
    binding: Binding,
}

pub(super) struct Projection {
    project: PathBuf,
    component: PathBuf,
}

impl Projection {
    pub(super) fn source(&self) -> TaskSource<'_> {
        TaskSource {
            project_dir: &self.project,
            component_dir: &self.component,
        }
    }
}

fn fail(reason: impl AsRef<str>) -> KvistError {
    KvistError::VcsCommitFailed {
        reason: format!("detached task shelf: {}", reason.as_ref()),
    }
}

fn reject(invalid: bool, reason: &str) -> Result<()> {
    if invalid { Err(fail(reason)) } else { Ok(()) }
}

fn encode(value: &impl Serialize) -> Result<Vec<u8>> {
    serde_json::to_vec(value).map_err(|error| fail(format!("cannot encode shelf receipt: {error}")))
}

fn private_dir(path: &Path) -> Result<File> {
    let file = open_dir(path)?;
    reject(
        io(file.metadata())?.mode() & 0o077 != 0,
        "shelf storage must be private to the operator",
    )?;
    Ok(file)
}

fn create_private(path: &Path) -> std::io::Result<()> {
    DirBuilder::new().mode(0o700).create(path)
}

fn path_metadata(path: &Path) -> Result<Option<Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => Ok(Some(metadata)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(fail(format!("cannot inspect shelf path: {error}"))),
    }
}

impl<'a> Store<'a> {
    pub(super) fn for_item(
        context: &'a TaskContext,
        lock: &'a TaskLock,
        secret: &'a [u8],
        item: &str,
        definition: &str,
        policy: &str,
    ) -> Result<Self> {
        reject(
            !valid_task_id(item)
                || !valid_digest(definition)
                || !valid_digest(policy)
                || secret.is_empty()
                || lock.path != TaskLock::task_lock_path(context)?,
            "invalid shelf operation lock or task, definition, or policy identity",
        )?;
        lock.revalidate()?;
        let (base, branch) = head_branch(context)?;
        let git_dir = PathBuf::from(git_text(
            context,
            None,
            &["rev-parse", "--absolute-git-dir"],
        )?);
        open_dir(&git_dir)?;
        let component = component_name(context)?;
        let key = digest(&encode(&(
            &context.project_dir,
            &git_dir,
            &component,
            item,
        ))?)[7..]
            .to_owned();
        Ok(Self {
            context,
            lock,
            secret,
            slot: context.project_dir.join(STORAGE).join(&key),
            key,
            binding: Binding {
                project: context.project_dir.clone(),
                git_dir,
                component,
                item: item.to_owned(),
                definition: definition.to_owned(),
                policy: policy.to_owned(),
                branch,
                base,
            },
        })
    }

    fn checkout(&self) -> PathBuf {
        self.checkout_at(&self.binding.base)
    }

    fn checkout_at(&self, base: &str) -> PathBuf {
        self.slot.join(format!("worktree-{base}"))
    }

    fn projected_context(&self) -> TaskContext {
        self.projected_at(&self.binding.base)
    }

    fn projected_at(&self, base: &str) -> TaskContext {
        let project_dir = self.checkout_at(base);
        TaskContext {
            component_dir: project_dir.join(&self.binding.component),
            component_path: self.context.component_path.clone(),
            project_dir,
        }
    }

    fn tag(&self, record: &Record) -> Result<String> {
        Ok(hmac_sha256(
            self.secret,
            &encode(&("kvist-detached-task-shelf", record))?,
        ))
    }

    fn read(&self) -> Result<Option<Record>> {
        let project_state = self.context.project_dir.join(".kvist");
        let storage = parent_dir(&self.slot)?;
        if path_metadata(&project_state)?.is_none() {
            return Ok(None);
        }
        open_dir(&project_state)?;
        if path_metadata(storage)?.is_none() {
            return Ok(None);
        }
        private_dir(storage)?;
        if path_metadata(&self.slot)?.is_none() {
            return Ok(None);
        }
        private_dir(&self.slot)?;
        let contents = tree::read_exact_marker(&self.slot.join(RECEIPT), MAX_RECEIPT_BYTES)
            .map_err(|error| {
                fail(format!(
                    "shelf slot is fenced: {error}; preserve it for recovery"
                ))
            })?;
        let receipt: Receipt = serde_json::from_str(&contents)
            .map_err(|_| fail("invalid shelf receipt; preserve it for recovery"))?;
        let record = receipt.record;
        reject(
            receipt.authentication_tag != self.tag(&record)? || record.version != VERSION,
            "shelf receipt does not authenticate; preserve it for recovery",
        )?;
        reject(
            record.binding.project != self.binding.project
                || record.binding.git_dir != self.binding.git_dir
                || record.binding.component != self.binding.component
                || record.binding.item != self.binding.item,
            "receipt belongs to a different project, worktree, component or delivery task",
        )?;
        Ok(Some(record))
    }

    fn write(&self, record: &Record, prior: Option<&Record>) -> Result<()> {
        self.lock.revalidate()?;
        private_dir(parent_dir(&self.slot)?)?;
        private_dir(&self.slot)?;
        let path = self.slot.join(RECEIPT);
        let contents = self.authenticated_receipt(record)?;
        reject(
            contents.len() as u64 > MAX_RECEIPT_BYTES,
            "shelf receipt exceeds its bound",
        )?;
        if let Some(prior) = prior {
            reject(
                self.read()?.as_ref() != Some(prior),
                "shelf receipt changed during the operation",
            )?;
            replace_file_atomically(&path, &contents)
        } else {
            write_new_file_atomically(&path, &contents)?;
            sync_directory(&self.slot)
        }
    }

    fn authenticated_receipt(&self, record: &Record) -> Result<String> {
        serde_json::to_string(&Receipt {
            authentication_tag: self.tag(record)?,
            record: record.clone(),
        })
        .map_err(|error| fail(format!("cannot serialize shelf receipt: {error}")))
    }

    fn reserve(&self) -> Result<Record> {
        self.lock.revalidate()?;
        reject(
            !git_text(
                self.context,
                None,
                &[
                    "for-each-ref",
                    "--count=1",
                    "--format=%(refname)",
                    &self.pin_namespace(),
                ],
            )?
            .is_empty(),
            "shelf slot is missing but Git pins remain; preserve them for recovery",
        )?;
        git(
            self.context,
            None,
            &["check-ignore", "--quiet", "--no-index", "--", &format!("{STORAGE}/")],
            &[],
            8192,
        ).map_err(|error| {
            fail(format!("cannot prove shelf storage is ignored by Git; ignore {STORAGE}/ before using it: {error}"))
        })?;
        let root = self.context.project_dir.join(".kvist");
        let storage = parent_dir(&self.slot)?;
        match fs::create_dir(&root) {
            Ok(()) => sync_directory(&self.context.project_dir)?,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => {
                return Err(fail(format!(
                    "cannot create project state directory: {error}"
                )));
            }
        }
        open_dir(&root)?;
        match create_private(storage) {
            Ok(()) => sync_directory(&root)?,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => {
                return Err(fail(format!(
                    "cannot create private shelf storage: {error}"
                )));
            }
        }
        private_dir(storage)?;
        create_private(&self.slot).map_err(|error| {
            fail(format!(
                "cannot reserve a fresh shelf slot: {error}; inspect retained state"
            ))
        })?;
        sync_directory(storage)?;
        let record = Record {
            version: VERSION,
            binding: self.binding.clone(),
            state: State::Materializing,
            saved: None,
        };
        self.write(&record, None)?;
        Ok(record)
    }

    fn registration(&self, projected: &TaskContext, base: &str) -> Result<Registration> {
        let checkout = &projected.project_dir;
        let metadata = io(open_dir(checkout)?.metadata())?;
        let common = PathBuf::from(git_text(
            self.context,
            None,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        )?);
        let pointer = tree::read_exact_marker(&checkout.join(".git"), GIT_MARKER_BYTES)?;
        let admin = pointer
            .strip_prefix("gitdir: ")
            .and_then(|path| path.strip_suffix('\n'))
            .map(PathBuf::from)
            .ok_or_else(|| fail("invalid detached worktree pointer"))?;
        reject(
            admin.parent() != Some(common.join("worktrees").as_path())
                || !matches!(admin.file_name(), Some(name) if name != ".." && name != "."),
            "worktree administrator path is outside the canonical repository",
        )?;
        open_dir(&admin)?;
        let back_pointer = tree::read_exact_marker(&admin.join("gitdir"), GIT_MARKER_BYTES)?;
        let head = tree::read_exact_marker(&admin.join("HEAD"), GIT_MARKER_BYTES)?;
        let lock = tree::read_exact_marker(&admin.join("locked"), GIT_MARKER_BYTES)?;
        let common_marker = tree::read_exact_marker(&admin.join("commondir"), GIT_MARKER_BYTES)?;
        let common_marker = common_marker.trim_end_matches('\n');
        let marker_path = admin.join(common_marker);
        reject(
            common_marker != "../.." && marker_path != common,
            "detached worktree belongs to another common Git directory",
        )?;
        reject(
            back_pointer.strip_suffix('\n').map(Path::new) != Some(checkout.join(".git").as_path())
                || head.strip_suffix('\n') != Some(base)
                || lock.trim_end_matches('\n') != LOCK_REASON,
            "detached worktree registration or base changed; preserve it for recovery",
        )?;
        Ok(Registration {
            admin,
            device: metadata.dev(),
            inode: metadata.ino(),
        })
    }

    fn require_index(&self, projected: &TaskContext, base: &tree::Tree) -> Result<()> {
        let index = git(
            projected,
            None,
            &["ls-files", "--stage", "-z"],
            &[],
            MAX_GIT_OUTPUT,
        )?;
        let mut expected = Vec::new();
        for (path, entry) in base {
            write!(expected, "{:o} {} 0\t{path}\0", entry.mode, entry.oid)
                .map_err(|error| fail(error.to_string()))?;
        }
        reject(
            index != expected,
            "private index differs from its committed base",
        )
    }

    fn pin_namespace(&self) -> String {
        format!("refs/kvist/task-shelves/{}/", self.key)
    }

    fn pin_ref(&self, tree: &str) -> String {
        format!("{}{tree}", self.pin_namespace())
    }

    fn existing_pin(&self, tree_id: &str) -> Result<bool> {
        reject(!valid_oid(tree_id), "invalid private tree pin")?;
        let reference = self.pin_ref(tree_id);
        let value = git_text(
            self.context,
            None,
            &[
                "for-each-ref",
                "--format=%(objectname) %(refname) %(symref)",
                &reference,
            ],
        )?;
        reject(
            !value.is_empty() && value != format!("{tree_id} {reference} "),
            "shelf pin was replaced or redirected",
        )?;
        Ok(!value.is_empty())
    }

    fn pin_object(&self, oid: &str) -> Result<()> {
        if !self.existing_pin(oid)? {
            let reference = self.pin_ref(oid);
            git(
                self.context,
                None,
                &[
                    "-c",
                    "core.fsync=all",
                    "update-ref",
                    "--no-deref",
                    &reference,
                    oid,
                    &"0".repeat(oid.len()),
                ],
                &[],
                8192,
            )?;
        }
        reject(!self.existing_pin(oid)?, "shelf object could not be pinned")
    }

    fn saved_tree(&self, record: &Record) -> Result<String> {
        if let Some(pin) = &record.saved {
            pin.phase.validate()?;
            reject(
                !self.existing_pin(&pin.tree)?,
                "authenticated shelf has no matching retained Git pin",
            )?;
            pin.journal.suffix(&self.journal(&pin.phase)?)?;
            Ok(pin.tree.clone())
        } else {
            Ok(record.binding.base.clone())
        }
    }

    fn require_binding(&self, record: &Record) -> Result<()> {
        reject(
            record.binding != self.binding,
            "shelf needs reconciliation: approved definition, policy, target or base changed",
        )
    }

    fn require_anchor(&self) -> Result<()> {
        reject(
            head_branch(self.context)? != (self.binding.base.clone(), self.binding.branch.clone()),
            "shelf target changed during admission",
        )
    }

    fn check_projection(
        &self,
        registration: &Registration,
        base_oid: &str,
        base: &tree::Tree,
        pinned: &tree::Tree,
    ) -> Result<()> {
        let projected = self.projected_at(base_oid);
        reject(
            self.registration(&projected, base_oid)? != *registration,
            "private projection is not its registered worktree",
        )?;
        self.require_index(&projected, base)?;
        let expected = tree::from_objects(self.context, pinned)?;
        reject(
            tree::capture(&projected.project_dir, &expected, &BTreeSet::new())? != expected,
            "private projection differs from the authenticated tree; preserve both copies",
        )
    }

    fn journal(&self, phase: &Phase) -> Result<String> {
        let path = existing_attempt_path(&self.context.component_dir, &phase.task_id);
        let parent = parent_dir(&path)?;
        if path_metadata(parent)?.is_none() {
            return Ok(String::new());
        }
        open_dir(parent)?;
        if path_metadata(&path)?.is_none() {
            return Ok(String::new());
        }
        let text = tree::read_exact_marker(&path, MAX_ATTEMPT_JOURNAL_BYTES)?;
        reject(
            !text.is_empty() && !text.ends_with('\n'),
            "attempt journal ends in a partial record",
        )?;
        Ok(text)
    }

    fn journal_events(journal: &str) -> impl Iterator<Item = Result<serde_json::Value>> + '_ {
        journal
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| {
                serde_json::from_str(line).map_err(|_| fail("invalid canonical attempt journal"))
            })
    }

    fn materialize(
        &self,
        projected: &TaskContext,
        inventory: &tree::Tree,
    ) -> Result<(Registration, tree::Inventory)> {
        let checkout = projected
            .project_dir
            .to_str()
            .ok_or_else(|| fail("private projection path must be UTF-8"))?;
        reject(
            path_metadata(&projected.project_dir)?.is_some(),
            "private projection already exists; preserve it for recovery",
        )?;
        git(
            self.context,
            None,
            &[
                "-c",
                "worktree.useRelativePaths=false",
                "-c",
                "core.fsync=all",
                "worktree",
                "add",
                "--detach",
                "--no-checkout",
                "--lock",
                "--reason",
                LOCK_REASON,
                "--",
                checkout,
                &self.binding.base,
            ],
            &[],
            MAX_GIT_OUTPUT,
        )?;
        let registration = self.registration(projected, &self.binding.base)?;
        git(
            projected,
            None,
            &[
                "-c",
                "core.sparseCheckout=false",
                "-c",
                "core.fsync=all",
                "read-tree",
                &self.binding.base,
            ],
            &[],
            MAX_GIT_OUTPUT,
        )?;
        let expected = tree::materialize(self.context, &projected.project_dir, inventory)?;
        sync_directory(&registration.admin)?;
        sync_directory(parent_dir(&registration.admin)?)?;
        sync_directory(&self.slot)?;
        Ok((registration, expected))
    }

    pub(super) fn begin(&self, phase: Phase) -> Result<Projection> {
        self.lock.revalidate()?;
        phase.validate()?;
        self.require_anchor()?;
        reject(
            path_metadata(&self.slot.join(landing::DIR))?.is_some(),
            "retained landing data fences phase dispatch",
        )?;
        let journal = self.journal(&phase)?;
        for event in Self::journal_events(&journal) {
            reject(
                event?["attempt_id"].as_str() == Some(&phase.attempt),
                "private phase needs a distinct attempt; this attempt already has evidence",
            )?;
        }
        let journal_before = JournalBoundary::at(&journal);
        let projected = self.projected_context();
        let base = tree::entries(self.context, &self.binding.base)?;
        let (mut record, registration, expected) = match self.read()? {
            None => {
                let record = self.reserve()?;
                let (registration, expected) = self.materialize(&projected, &base)?;
                (record, registration, expected)
            }
            Some(record) => {
                let State::Parked { registration } = &record.state else {
                    return Err(fail(
                        "unfinished materialization or phase is fenced; do not replay it",
                    ));
                };
                self.require_binding(&record)?;
                reject(
                    record.saved.as_ref().is_none_or(|pin| {
                        pin.phase.task_id == phase.task_id && pin.phase.attempt == phase.attempt
                    }),
                    "parked shelf has no prior, distinct attempt receipt",
                )?;
                let staged = tree::entries(self.context, &self.saved_tree(&record)?)?;
                let expected = tree::from_objects(self.context, &staged)?;
                (record.clone(), registration.clone(), expected)
            }
        };
        reject(
            self.registration(&projected, &self.binding.base)? != registration,
            "private projection is not its registered worktree",
        )?;
        self.require_index(&projected, &base)?;
        reject(
            tree::capture(&projected.project_dir, &expected, &BTreeSet::new())? != expected,
            "private projection differs from the authenticated tree; preserve both copies",
        )?;
        open_dir(&projected.component_dir).map_err(|error| {
            fail(format!(
                "component is missing from committed inputs: {error}"
            ))
        })?;
        self.require_anchor()?;
        reject(
            self.journal(&phase)? != journal,
            "canonical attempt journal changed during phase admission",
        )?;
        let prior = record.clone();
        record.state = State::Running {
            registration,
            phase,
            journal_before,
        };
        self.write(&record, Some(&prior))?;
        Ok(Projection {
            project: projected.project_dir,
            component: projected.component_dir,
        })
    }

    fn allowed_path(&self, kind: TaskKind, path: &str) -> Result<bool> {
        if !tree::valid_path(path) {
            return Ok(false);
        }
        Ok(match kind {
            TaskKind::Implementation | TaskKind::Test => {
                let path = Path::new(path);
                let component = Path::new(&self.binding.component);
                path.strip_prefix(component).is_ok_and(|path| {
                    path.components().count() > 1
                        && (path.starts_with("src") || path.starts_with("tests"))
                })
            }
            TaskKind::ContractTest => crate::contract_tests::relative(Path::new(
                &self.binding.component,
            ))?
            .is_some_and(|suite| crate::contract_tests::immediate_file(&suite, Path::new(path))),
            _ => false,
        })
    }

    pub(super) fn park_applied(
        &self,
        phase: &Phase,
        revisions: &BTreeMap<String, String>,
    ) -> Result<()> {
        self.lock.revalidate()?;
        let record = self
            .read()?
            .ok_or_else(|| fail("shelf reservation is missing"))?;
        self.require_binding(&record)?;
        let prior = tree::entries(self.context, &self.saved_tree(&record)?)?;
        let mut effects = BTreeMap::new();
        let mut budget = ScopeHashBudget::default();
        for (path, revision) in revisions {
            reject(
                !self.allowed_path(phase.kind, path)?,
                &format!("confirmed effect is outside this phase's scope at {path:?}"),
            )?;
            budget.charge_entry(Path::new(path), path.len())?;
            let (after, _) = tree::image(&self.checkout(), path, MAX_SCOPE_FILE_BYTES)?;
            // Both effect appliers install regular files from fresh temporary
            // files, so only their non-executable mode is authorized here.
            reject(
                after.digest != *revision || after.mode != 0o100644,
                &format!("projected path does not match the confirmed write at {path:?}"),
            )?;
            budget.charge(Path::new(path), after.size as usize)?;
            let changed = prior
                .get(path)
                .is_none_or(|entry| entry.mode != after.mode || entry.size != after.size);
            let before = if !changed {
                let entry = &prior[path];
                let bytes = git(
                    self.context,
                    None,
                    &["cat-file", "blob", &entry.oid],
                    &[],
                    MAX_SCOPE_FILE_BYTES,
                )?;
                Some(digest(&bytes))
            } else {
                None
            };
            if before
                .as_deref()
                .and_then(|value| value.strip_prefix("sha256:"))
                != Some(revision)
            {
                effects.insert(path.clone(), Some(after));
            }
        }
        self.park(phase, &effects)
    }

    /// `effects` must come from the host's reconciled attempt, not a dirty-path
    /// scan. Its images are the exact expected writes/deletions for this phase.
    pub(super) fn park(
        &self,
        phase: &Phase,
        effects: &BTreeMap<String, Option<FileState>>,
    ) -> Result<()> {
        self.lock.revalidate()?;
        let record = self
            .read()?
            .ok_or_else(|| fail("shelf reservation is missing"))?;
        let State::Running {
            registration,
            phase: active,
            journal_before,
        } = &record.state
        else {
            return Err(fail("shelf is not recording a running phase"));
        };
        self.require_binding(&record)?;
        reject(
            active != phase,
            "attempt identity does not match the running shelf phase",
        )?;
        let journal = self.journal(phase)?;
        let mut observed_attempt = false;
        for event in Self::journal_events(journal_before.suffix(&journal)?) {
            let event = event?;
            if event.get("schema_version").is_none() {
                continue;
            }
            reject(
                event["schema_version"].as_u64()
                    != Some(crate::task_commands::ATTEMPT_SCHEMA_VERSION as u64)
                    || event["attempt_id"].as_str() != Some(&phase.attempt)
                    || event["task_id"].as_str() != Some(&phase.task_id),
                "canonical journal advanced under a different attempt identity",
            )?;
            reject(
                matches!(
                    event["phase"].as_str(),
                    Some("attempt-cancelled" | "review-cancelled")
                ),
                "cancelled attempts cannot be parked automatically",
            )?;
            observed_attempt = true;
        }
        reject(
            !observed_attempt,
            "parking requires versioned evidence from the running attempt",
        )?;
        let projected = self.projected_context();
        reject(
            self.registration(&projected, &self.binding.base)? != *registration,
            "private projection is not its registered worktree",
        )?;
        let base = tree::entries(self.context, &self.binding.base)?;
        self.require_index(&projected, &base)?;
        let prior_tree = self.saved_tree(&record)?;
        let prior = tree::entries(self.context, &prior_tree)?;
        let before = tree::from_objects(self.context, &prior)?;
        let mut expected = before.clone();
        let mut budget = super::ScopeHashBudget::default();
        for (path, image) in effects {
            reject(
                !self.allowed_path(phase.kind, path)? || before.get(path) == image.as_ref(),
                &format!("unapproved or unchanged effect at {path:?}"),
            )?;
            budget.charge_entry(Path::new(path), path.len())?;
            if let Some(image) = image {
                reject(
                    !valid_mode(image.mode) || image.size > MAX_SCOPE_FILE_BYTES,
                    &format!("out-of-bounds effect at {path:?}"),
                )?;
                budget.charge(Path::new(path), image.size as usize)?;
                expected.insert(path.clone(), image.clone());
            } else {
                expected.remove(path);
            }
        }
        let allowed = effects.keys().map(String::as_str).collect::<BTreeSet<_>>();
        let inspect = || -> Result<()> {
            reject(
                tree::capture(&projected.project_dir, &before, &allowed)? != expected,
                "private worktree does not match the exact reconciled effects",
            )?;
            reject(
                !git(
                    &projected,
                    None,
                    &[
                        "ls-files",
                        "--others",
                        "--ignored",
                        "--exclude-standard",
                        "-z",
                    ],
                    &[],
                    MAX_GIT_OUTPUT,
                )?
                .is_empty(),
                "ignored material cannot be included in a shelf",
            )
        };
        inspect()?;
        let tree_id = self.write_tree(&projected, &prior_tree, &expected, effects)?;
        let pinned = tree::entries(self.context, &tree_id)?;
        let mut delta_budget = super::ScopeHashBudget::default();
        for path in base
            .keys()
            .chain(pinned.keys().filter(|path| !base.contains_key(*path)))
        {
            let before = base.get(path);
            let after = pinned.get(path);
            if before != after {
                let path = Path::new(path);
                delta_budget.charge_entry(path, path.as_os_str().len())?;
                for entry in [before, after].into_iter().flatten() {
                    reject(
                        entry.size > MAX_SCOPE_FILE_BYTES,
                        "shelf delta contains an oversized file",
                    )?;
                    delta_budget.charge(path, entry.size as usize)?;
                }
            }
        }
        self.pin_object(&tree_id)?;
        inspect()?;
        self.require_index(&projected, &base)?;
        reject(
            self.journal(phase)? != journal,
            "canonical attempt journal changed during parking",
        )?;
        let next = Record {
            state: State::Parked {
                registration: registration.clone(),
            },
            saved: Some(Pin {
                tree: tree_id,
                phase: phase.clone(),
                journal: JournalBoundary::at(&journal),
            }),
            ..record.clone()
        };
        self.write(&next, Some(&record))
    }

    fn write_tree(
        &self,
        projected: &TaskContext,
        prior_tree: &str,
        expected: &tree::Inventory,
        effects: &BTreeMap<String, Option<FileState>>,
    ) -> Result<String> {
        let index = isolated_index(&self.slot)?;
        git(
            self.context,
            Some(&index),
            &["-c", "core.sparseCheckout=false", "read-tree", prior_tree],
            &[],
            MAX_GIT_OUTPUT,
        )?;
        let mut removals = Vec::new();
        let mut upserts = Vec::new();
        for (path, effect) in effects {
            if let Some(expected) = effect {
                let (state, bytes) =
                    tree::image(&projected.project_dir, path, MAX_SCOPE_FILE_BYTES)?;
                reject(
                    state != *expected,
                    "authorized effect changed before pinning",
                )?;
                let oid = text(git(
                    self.context,
                    None,
                    &[
                        "-c",
                        "core.fsync=all",
                        "hash-object",
                        "-w",
                        "--no-filters",
                        "--stdin",
                    ],
                    &bytes,
                    128,
                )?)?;
                reject(
                    !valid_oid(&oid) || oid.len() != prior_tree.len(),
                    "invalid Git blob ID",
                )?;
                write!(upserts, "{:o} {oid}\t{path}\0", state.mode)
                    .map_err(|error| fail(error.to_string()))?;
            } else {
                write!(removals, "0 {}\t{path}\0", "0".repeat(prior_tree.len()))
                    .map_err(|error| fail(error.to_string()))?;
            }
        }
        removals.extend(upserts);
        git(
            self.context,
            Some(&index),
            &["update-index", "-z", "--index-info"],
            &removals,
            MAX_GIT_OUTPUT,
        )?;
        let tree_id = git_text(
            self.context,
            Some(&index),
            &["-c", "core.fsync=all", "write-tree"],
        )?;
        let tree = tree::entries(self.context, &tree_id)?;
        reject(
            tree::from_objects(self.context, &tree)? != *expected,
            "pinned Git tree differs from the exact authorized projection",
        )?;
        Ok(tree_id)
    }
}

#[cfg(test)]
mod tests;
