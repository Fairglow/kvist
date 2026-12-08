//! Private detached worktrees and authenticated, best-effort snapshots.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{DirBuilder, Metadata};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};

use nix::fcntl::{RenameFlags, renameat2};

use super::*;
use crate::config::TASK_SHELF_DIRECTORY as STORAGE;
use crate::file_io::{replace_file_atomically, sync_directory, write_new_file_atomically};
use crate::sandbox::TaskSource;
use crate::task_commands::{
    MAX_ATTEMPT_JOURNAL_BYTES, TaskKind, TaskLock, existing_attempt_path, hmac_sha256,
    valid_attempt_id, valid_digest,
};
use crate::task_queue::valid_task_id;

mod cleanliness;
mod dispatch;
mod landing;
mod metadata;
mod queue;
mod recovery;
mod replay;
mod restart;
pub(in crate::task_commands) mod schedule;
mod status;
mod tree;

pub(in crate::task_commands) use cleanliness::require_clean_checkout;
pub(crate) use recovery::{recover_all_shelves, recover_task_shelf};
pub(crate) use status::ShelfStatus;
pub(in crate::task_commands) use status::{inspect, needs_attention};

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
struct CompletedPhase {
    phase: Phase,
    task_digest: String,
    journal: JournalBoundary,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::task_commands) struct ReplayVerification {
    pub task_id: String,
    pub attempt_id: String,
    pub command: String,
    pub source_scopes: serde_json::Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    review_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    review_target: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Registration {
    admin: PathBuf,
    device: u64,
    inode: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    owner: Option<(u32, u32)>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "kebab-case", deny_unknown_fields)]
enum State {
    Fresh,
    Materializing,
    Replaying,
    Restarting {
        plan: restart::RestartPlan,
    },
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
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    completed: BTreeMap<String, CompletedPhase>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    replay_verification: Vec<ReplayVerification>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reconciliation: Option<Binding>,
    generation: u64,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    record: Record,
    authentication_tag: String,
}

#[derive(Clone)]
pub(super) struct Store<'a> {
    context: &'a TaskContext,
    lock: Option<&'a TaskLock>,
    secret: &'a [u8],
    slot: PathBuf,
    key: String,
    scope: String,
    generation: u64,
    binding: Binding,
}

struct Scope {
    directory: PathBuf,
    namespace: String,
    git_dir: PathBuf,
    component: String,
}

struct Target {
    scope: Scope,
    branch: String,
    base: String,
}

impl Target {
    fn attached(context: &TaskContext) -> Result<Self> {
        let (base, branch) = head_branch(context)?;
        Ok(Self {
            scope: Scope::for_context(context)?,
            branch,
            base,
        })
    }
}

impl Scope {
    fn for_context(context: &TaskContext) -> Result<Self> {
        let git_dir = PathBuf::from(git_text(
            context,
            None,
            &["rev-parse", "--absolute-git-dir"],
        )?);
        open_dir(&git_dir)?;
        let component = component_name(context)?;
        let namespace = hash_key(&(&context.project_dir, &git_dir, &component))?;
        Ok(Self {
            directory: context.project_dir.join(STORAGE).join(&namespace),
            namespace,
            git_dir,
            component,
        })
    }

    fn pins(&self, context: &TaskContext) -> Result<BTreeSet<String>> {
        let namespace = format!("refs/kvist/task-shelves/{}/", self.namespace);
        let output = git_text(
            context,
            None,
            &["for-each-ref", "--format=%(refname)", &namespace],
        )?;
        output
            .lines()
            .map(|reference| {
                let (key, _) = reference
                    .strip_prefix(&namespace)
                    .and_then(|path| path.split_once('/'))
                    .ok_or_else(|| fail("invalid retained shelf pin namespace"))?;
                reject(
                    key.len() != 64 || !lower_hex(key),
                    "invalid retained shelf key",
                )?;
                Ok(key.to_owned())
            })
            .collect()
    }

    fn records(
        &self,
        context: &TaskContext,
        load_secret: impl FnOnce() -> Result<Vec<u8>>,
    ) -> Result<BTreeMap<String, Record>> {
        let mut pins = self.pins(context)?;
        let mut records = BTreeMap::new();
        if self.open(context)? {
            let secret = load_secret()?;
            for (index, entry) in io(fs::read_dir(&self.directory))?.enumerate() {
                reject(index >= MAX_SCOPE_ENTRIES, "too many retained shelf slots")?;
                let entry = io(entry)?;
                let key = entry.file_name();
                let key = key
                    .to_str()
                    .filter(|key| key.len() == 64 && lower_hex(key))
                    .ok_or_else(|| fail("unknown shelf slot; preserve it for recovery"))?;
                let record = read_record(&entry.path(), &secret)?;
                self.require_owner(context, &record, key)?;
                pins.remove(key);
                records.insert(record.binding.item.clone(), record);
            }
        }
        reject(
            !pins.is_empty(),
            "shelf pins remain without the authenticated receipt; preserve them for recovery",
        )?;
        Ok(records)
    }

    fn require_owner(&self, context: &TaskContext, record: &Record, key: &str) -> Result<()> {
        let binding = &record.binding;
        reject(
            binding.project != context.project_dir
                || binding.git_dir != self.git_dir
                || binding.component != self.component
                || !valid_task_id(&binding.item)
                || hash_key(&binding.item)? != key,
            "receipt belongs to a different project, worktree, component or delivery task",
        )
    }

    fn open(&self, context: &TaskContext) -> Result<bool> {
        let root = context.project_dir.join(".kvist");
        if path_metadata(&root)?.is_none() {
            return Ok(false);
        }
        open_dir(&root)?;
        for directory in [parent_dir(&self.directory)?, &self.directory] {
            if path_metadata(directory)?.is_none() {
                return Ok(false);
            }
            private_dir(directory)?;
        }
        Ok(true)
    }
}

fn retained(context: &TaskContext) -> Result<BTreeMap<String, Record>> {
    let root = context.project_dir.join(".kvist");
    if path_metadata(&context.project_dir.join(".git"))?.is_none() {
        reject(
            path_metadata(&root.join("task-shelves"))?.is_some(),
            "shelves remain but the publishing Git worktree is missing",
        )?;
        return Ok(BTreeMap::new());
    }
    Scope::for_context(context)?
        .records(context, crate::task_commands::load_existing_recovery_secret)
}

fn unpublished(records: &BTreeMap<String, Record>) -> BTreeSet<&str> {
    records
        .iter()
        .filter_map(|(item, record)| {
            (!matches!(record.state, State::Published { .. })).then_some(item.as_str())
        })
        .collect()
}

pub(in crate::task_commands) fn guard_shared(context: &TaskContext) -> Result<()> {
    let records = retained(context)?;
    if let Some(item) = unpublished(&records).first() {
        return Err(fail(format!(
            "delivery task {item:?} has an active shelf; continue under its approved detached policy or inspect shelf recovery"
        )));
    }
    Ok(())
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

fn require_reconciliation(changed: bool, reason: impl AsRef<str>) -> Result<()> {
    if changed {
        Err(KvistError::DetachedShelfNeedsReconciliation {
            reason: reason.as_ref().to_owned(),
        })
    } else {
        Ok(())
    }
}

fn encode(value: &impl Serialize) -> Result<Vec<u8>> {
    serde_json::to_vec(value).map_err(|error| fail(format!("cannot encode shelf receipt: {error}")))
}

fn hash_key(value: &impl Serialize) -> Result<String> {
    Ok(digest(&encode(value)?)[7..].to_owned())
}

fn receipt_tag(secret: &[u8], record: &Record) -> Result<String> {
    Ok(hmac_sha256(
        secret,
        &encode(&("kvist-detached-task-shelf", record))?,
    ))
}

fn read_record(slot: &Path, secret: &[u8]) -> Result<Record> {
    private_dir(slot)?;
    let contents =
        tree::read_exact_marker(&slot.join(RECEIPT), MAX_RECEIPT_BYTES).map_err(|error| {
            fail(format!(
                "shelf slot is fenced: {error}; preserve it for recovery"
            ))
        })?;
    let receipt: Receipt = serde_json::from_str(&contents)
        .map_err(|_| fail("invalid shelf receipt; preserve it for recovery"))?;
    let record = receipt.record;
    reject(
        receipt.authentication_tag != receipt_tag(secret, &record)? || record.version != VERSION,
        "shelf receipt does not authenticate; preserve it for recovery",
    )?;
    Ok(record)
}

fn private_dir(path: &Path) -> Result<File> {
    let file = open_dir(path)?;
    reject(
        io(file.metadata())?.mode() & 0o077 != 0,
        "shelf storage must be private to the operator",
    )?;
    Ok(file)
}

fn checkout_path(slot: &Path, generation: u64, base: &str) -> PathBuf {
    slot.join(format!("worktree-{generation}-{base}"))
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
    #[cfg(test)]
    pub(super) fn for_item(
        context: &'a TaskContext,
        lock: &'a TaskLock,
        secret: &'a [u8],
        item: &str,
        definition: &str,
        policy: &str,
    ) -> Result<Self> {
        Self::at_target(
            context,
            Some(lock),
            secret,
            (item, definition, policy),
            &Target::attached(context)?,
            0,
        )
    }

    fn at_target(
        context: &'a TaskContext,
        lock: Option<&'a TaskLock>,
        secret: &'a [u8],
        (item, definition, policy): (&str, &str, &str),
        target: &Target,
        generation: u64,
    ) -> Result<Self> {
        reject(
            !valid_task_id(item)
                || !valid_digest(definition)
                || !valid_digest(policy)
                || secret.is_empty(),
            "invalid shelf operation lock or task, definition, or policy identity",
        )?;
        if let Some(lock) = lock {
            reject(
                lock.path != TaskLock::task_lock_path(context)?,
                "shelf operation lock belongs to a different component",
            )?;
            lock.revalidate()?;
        }
        let key = hash_key(&item)?;
        let scope = &target.scope;
        Ok(Self {
            context,
            lock,
            secret,
            slot: scope.directory.join(&key),
            key,
            scope: scope.namespace.clone(),
            generation,
            binding: Binding {
                project: context.project_dir.clone(),
                git_dir: scope.git_dir.clone(),
                component: scope.component.clone(),
                item: item.to_owned(),
                definition: definition.to_owned(),
                policy: policy.to_owned(),
                branch: target.branch.clone(),
                base: target.base.clone(),
            },
        })
    }

    fn lock(&self) -> Result<&TaskLock> {
        let lock = self
            .lock
            .ok_or_else(|| fail("mutating a shelf requires the component operation lock"))?;
        lock.revalidate()?;
        Ok(lock)
    }

    fn checkout(&self) -> PathBuf {
        self.checkout_at(&self.binding.base)
    }

    fn checkout_at(&self, base: &str) -> PathBuf {
        checkout_path(&self.slot, self.generation, base)
    }

    fn next_fresh_generation(&self) -> Result<u64> {
        for offset in 1..=MAX_SCOPE_ENTRIES as u64 {
            let generation = self
                .generation
                .checked_add(offset)
                .ok_or_else(|| fail("shelf generation limit reached"))?;
            if path_metadata(&checkout_path(&self.slot, generation, &self.binding.base))?.is_none()
            {
                return Ok(generation);
            }
        }
        Err(fail(
            "no unused shelf generation; inspect the retained checkouts",
        ))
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

    fn read(&self) -> Result<Option<Record>> {
        let scope = Scope {
            directory: parent_dir(&self.slot)?.to_owned(),
            namespace: self.scope.clone(),
            git_dir: self.binding.git_dir.clone(),
            component: self.binding.component.clone(),
        };
        if !scope.open(self.context)? || path_metadata(&self.slot)?.is_none() {
            return Ok(None);
        }
        let record = read_record(&self.slot, self.secret)?;
        scope.require_owner(self.context, &record, &self.key)?;
        reject(
            record.generation != self.generation,
            "active shelf generation changed during the operation",
        )?;
        Ok(Some(record))
    }

    fn write(&self, record: &Record, prior: &Record) -> Result<()> {
        self.lock()?;
        private_dir(parent_dir(&self.slot)?)?;
        private_dir(&self.slot)?;
        let path = self.slot.join(RECEIPT);
        let contents = self.authenticated_receipt(record)?;
        reject(
            self.read()?.as_ref() != Some(prior),
            "shelf receipt changed during the operation",
        )?;
        replace_file_atomically(&path, &contents)
    }

    fn authenticated_receipt(&self, record: &Record) -> Result<String> {
        let contents = serde_json::to_string(&Receipt {
            authentication_tag: receipt_tag(self.secret, record)?,
            record: record.clone(),
        })
        .map_err(|error| fail(format!("cannot serialize shelf receipt: {error}")))?;
        reject(
            contents.len() as u64 > MAX_RECEIPT_BYTES,
            "shelf receipt exceeds its bound",
        )?;
        Ok(contents)
    }

    fn archive(&self, label: &str, record: &Record) -> Result<()> {
        self.lock()?;
        let text = self.authenticated_receipt(record)?;
        let path = self
            .slot
            .join(format!("{label}-{}.json", &digest(text.as_bytes())[7..]));
        if path_metadata(&path)?.is_none() {
            write_new_file_atomically(&path, &text)?;
            sync_directory(&self.slot)?;
        }
        reject(
            tree::read_exact_marker(&path, MAX_RECEIPT_BYTES)? != text,
            "archive already exists with different bytes",
        )
    }

    fn reserve(&self) -> Result<Record> {
        self.reserve_with(|_| Ok(()))
    }

    fn reserve_with(&self, before_install: impl FnOnce(&Path) -> Result<()>) -> Result<Record> {
        self.lock()?;
        reject(
            self.has_pins()?,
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
        let scope = parent_dir(&self.slot)?;
        let storage = parent_dir(scope)?;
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
        for (parent, directory) in [(&root as &Path, storage), (storage, scope)] {
            match create_private(directory) {
                Ok(()) => sync_directory(parent)?,
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => {
                    return Err(fail(format!(
                        "cannot create private shelf storage: {error}"
                    )));
                }
            }
            private_dir(directory)?;
        }
        let record = Record {
            version: VERSION,
            binding: self.binding.clone(),
            state: State::Materializing,
            saved: None,
            completed: BTreeMap::new(),
            replay_verification: Vec::new(),
            reconciliation: None,
            generation: self.generation,
        };
        let contents = self.authenticated_receipt(&record)?;
        let staged = io(tempfile::Builder::new()
            .prefix("reserve-")
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in(storage))?;
        private_dir(staged.path())?;
        write_new_file_atomically(&staged.path().join(RECEIPT), &contents)?;
        sync_directory(staged.path())?;
        before_install(staged.path())?;
        self.lock()?;
        renameat2(
            private_dir(storage)?,
            name(staged.path())?,
            private_dir(scope)?,
            self.key.as_str(),
            RenameFlags::RENAME_NOREPLACE,
        )
        .map_err(|error| fail(format!("cannot install the staged shelf slot: {error}")))?;
        let _ = staged.keep();
        sync_directory(scope)?;
        sync_directory(storage)?;
        Ok(record)
    }

    fn registration(&self, projected: &TaskContext, base: &str) -> Result<Registration> {
        let checkout = &projected.project_dir;
        let metadata = io(open_dir(checkout)?.metadata())?;
        let pointer = tree::read_exact_marker(&checkout.join(".git"), GIT_MARKER_BYTES)?;
        let admin = pointer
            .strip_prefix("gitdir: ")
            .and_then(|path| path.strip_suffix('\n'))
            .map(PathBuf::from)
            .ok_or_else(|| fail("invalid detached worktree pointer"))?;
        self.require_registration_markers(&admin, checkout, base)?;
        Ok(Registration {
            admin,
            device: metadata.dev(),
            inode: metadata.ino(),
            owner: Some((metadata.uid(), metadata.gid())),
        })
    }

    fn require_registration_markers(
        &self,
        admin: &Path,
        checkout: &Path,
        base: &str,
    ) -> Result<File> {
        let common = PathBuf::from(git_text(
            self.context,
            None,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        )?);
        reject(
            admin.parent() != Some(common.join("worktrees").as_path())
                || !matches!(admin.file_name(), Some(name) if name != ".." && name != "."),
            "worktree administrator path is outside the canonical repository",
        )?;
        let directory = open_dir(admin)?;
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
        Ok(directory)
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
        format!("refs/kvist/task-shelves/{}/{}/", self.scope, self.key)
    }

    fn has_pins(&self) -> Result<bool> {
        Ok(!git_text(
            self.context,
            None,
            &[
                "for-each-ref",
                "--count=1",
                "--format=%(refname)",
                &self.pin_namespace(),
            ],
        )?
        .is_empty())
    }

    fn require_object(&self, oid: &str, kind: &str, recovery: &str) -> Result<()> {
        reject(!valid_oid(oid), "invalid authenticated shelf object ID")?;
        let actual = git_text(self.context, None, &["cat-file", "-t", oid]).map_err(|error| {
            fail(format!(
                "saved shelf {kind} object is unavailable (it may have been garbage-collected); {recovery}: {error}"
            ))
        })?;
        reject(
            actual != kind,
            "authenticated shelf object has the wrong type",
        )
    }

    fn saved_lineage(&self, record: &Record) -> Result<()> {
        if let Some(saved) = &record.saved {
            saved.phase.validate()?;
            saved.journal.suffix(&self.journal(&saved.phase)?)?;
        }
        Ok(())
    }

    fn saved_tree(&self, record: &Record) -> Result<String> {
        self.saved_lineage(record)?;
        if let Some(saved) = &record.saved {
            self.require_object(
                &saved.tree,
                "tree",
                "inspect the private projection and preview an explicit shelf restart",
            )?;
            Ok(saved.tree.clone())
        } else {
            Ok(record.binding.base.clone())
        }
    }

    fn require_binding(&self, record: &Record) -> Result<()> {
        require_reconciliation(
            record.binding != self.binding,
            "approved definition, policy, target or base changed",
        )?;
        self.require_replay_reviews(record)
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

    #[cfg(test)]
    pub(super) fn begin(&self, phase: Phase) -> Result<Projection> {
        self.start_phase(phase, false)
    }

    fn start_phase(&self, phase: Phase, verification_only: bool) -> Result<Projection> {
        self.lock()?;
        phase.validate()?;
        self.require_anchor()?;
        let journal = self.journal(&phase)?;
        if !verification_only {
            for event in Self::journal_events(&journal) {
                reject(
                    event?["attempt_id"].as_str() == Some(&phase.attempt),
                    "private phase needs a distinct attempt; this attempt already has evidence",
                )?;
            }
        }
        let projected = self.projected_context();
        let base = tree::entries(self.context, &self.binding.base)?;
        let (mut record, registration, expected) = match self.read()? {
            None => {
                reject(
                    verification_only,
                    "retained verification has no private shelf",
                )?;
                let record = self.reserve()?;
                let (registration, expected) = self.materialize(&projected, &base)?;
                (record, registration, expected)
            }
            Some(record) if matches!(record.state, State::Fresh) => {
                reject(
                    verification_only,
                    "a restarted item has no verification handoff",
                )?;
                self.require_fresh_binding(&record)?;
                let fresh = Record {
                    binding: self.binding.clone(),
                    state: State::Materializing,
                    ..record.clone()
                };
                self.write(&fresh, &record)?;
                let (registration, expected) = self.materialize(&projected, &base)?;
                (fresh, registration, expected)
            }
            Some(record) => {
                let State::Parked { registration } = &record.state else {
                    return Err(fail(
                        "unfinished materialization or phase is fenced; do not replay it",
                    ));
                };
                self.require_binding(&record)?;
                reject(
                    record.saved.as_ref().is_some_and(|pin| pin.phase == phase)
                        != verification_only,
                    "parked shelf does not match the selected attempt lineage",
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
            journal_before: JournalBoundary::at(&journal),
        };
        self.write(&record, &prior)?;
        Ok(Projection {
            project: projected.project_dir,
            component: projected.component_dir,
        })
    }

    fn require_fresh_binding(&self, record: &Record) -> Result<()> {
        let current = Binding {
            base: record.binding.base.clone(),
            ..self.binding.clone()
        };
        require_reconciliation(
            current != record.binding,
            "approved definition, policy or target changed after restart",
        )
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
        completed: Option<&crate::task_queue::Task>,
    ) -> Result<()> {
        self.lock()?;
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
            let authorized_mode = prior.get(path).map_or(0o100644, |entry| entry.mode);
            reject(
                after.digest != *revision || after.mode != authorized_mode,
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
        self.park_effects(phase, &effects, completed)
    }

    /// `effects` must come from the host's reconciled attempt, not a dirty-path
    /// scan. Its images are the exact expected writes/deletions for this phase.
    #[cfg(test)]
    pub(super) fn park(
        &self,
        phase: &Phase,
        effects: &BTreeMap<String, Option<FileState>>,
    ) -> Result<()> {
        self.park_effects(phase, effects, None)
    }

    fn park_effects(
        &self,
        phase: &Phase,
        effects: &BTreeMap<String, Option<FileState>>,
        completed: Option<&crate::task_queue::Task>,
    ) -> Result<()> {
        self.lock()?;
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
        inspect()?;
        self.require_index(&projected, &base)?;
        reject(
            self.journal(phase)? != journal,
            "canonical attempt journal changed during parking",
        )?;
        let boundary = JournalBoundary::at(&journal);
        let mut next = Record {
            state: State::Parked {
                registration: registration.clone(),
            },
            saved: Some(Pin {
                tree: tree_id,
                phase: phase.clone(),
                journal: boundary.clone(),
            }),
            ..record.clone()
        };
        if let Some(task) = completed {
            reject(
                task.id != phase.task_id || task.kind != phase.kind,
                "completed phase is not the selected private attempt",
            )?;
            next.completed.insert(
                phase.task_id.clone(),
                CompletedPhase {
                    phase: phase.clone(),
                    journal: boundary,
                    task_digest: digest(&encode(task)?),
                },
            );
        } else {
            next.completed.remove(&phase.task_id);
        }
        self.write(&next, &record)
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
                    "authorized effect changed before saving",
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
            "saved Git tree differs from the exact authorized projection",
        )?;
        Ok(tree_id)
    }
}

#[cfg(test)]
mod tests;
