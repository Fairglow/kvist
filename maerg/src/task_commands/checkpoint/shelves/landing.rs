use std::os::unix::fs::OpenOptionsExt;

use nix::{
    errno::Errno,
    fcntl::{RenameFlags, renameat2},
    sys::stat::{Mode, mkdirat},
};

use super::*;
use crate::file_io::{AccessState, FileAccess};
use crate::task_commands::checkpoint::make_commit;

const STAGE_PREFIX: &str = "landing-";
const INDEX: &str = "index.post";

pub(in crate::task_commands) struct QueueUpdate<'a> {
    pub before: &'a [u8],
    pub live_after: &'a [u8],
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct PreparedLanding {
    commit: String,
    directory: String,
    paths: BTreeMap<String, Images>,
    index_before: FileState,
    index_after: FileState,
    index_access: AccessState,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Images {
    before: Option<PathImage>,
    after: Option<PathImage>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PathImage {
    content: FileState,
    access: AccessState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Position {
    Before,
    After,
    Fenced,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(super) struct LandingProof {
    head: String,
    branch: String,
    index: FileState,
    index_access: AccessState,
    disposition: RecoveryDisposition,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
enum RecoveryDisposition {
    Move { remaining: BTreeSet<usize> },
    InstallIndex,
    Installed,
    Abandon,
}

impl Store<'_> {
    pub(super) fn reconcile_landing(
        &self,
        record: &Record,
        reuse: bool,
        queue: &crate::task_queue::TaskQueue,
    ) -> Result<bool> {
        let State::Landing { prepared, .. } = &record.state else {
            return Ok(false);
        };
        if let Err(error) = self.clear_landing_lock(prepared) {
            tracing::debug!(%error, "could not clear the checkpoint's retired index lock");
        }
        let (head, branch) = head_target(self.context)?;
        if branch == record.binding.branch
            && self.require_publication(&prepared.commit, &head).is_ok()
        {
            let mut installed = self.clone();
            installed.binding.clone_from(&record.binding);
            let finish = || {
                let proof = installed.landing_proof(record, false)?;
                reject(
                    matches!(proof.disposition, RecoveryDisposition::Move { .. }),
                    "installed checkpoint cannot move publication paths",
                )?;
                installed.recover_landing(&proof, || Ok(()))
            };
            if let Err(error) = finish() {
                tracing::debug!(%error, "preserving user changes after the checkpoint was published");
            }
            return Ok(true);
        }
        if reuse {
            let finish = || {
                let baseline = tree::entries(self.context, &record.binding.base)?;
                let proof = self.landing_proof(record, false)?;
                self.recover_landing(&proof, || {
                    let config = self.require_current_policy()?;
                    self.require_controlled_inputs(&config, queue, &baseline)
                })
            };
            match finish() {
                Ok(commit) => {
                    eprintln!(
                        "Local unaccepted checkpoint for `{}`: {commit}",
                        self.binding.item
                    );
                    return Ok(true);
                }
                Err(error) => tracing::debug!(%error, "could not resume a prepared checkpoint"),
            }
        }
        if (head, branch) != (record.binding.base.clone(), record.binding.branch.clone()) {
            return Ok(false);
        }
        let stage = match self
            .landing_stage(prepared)
            .and_then(|path| private_dir(&path))
        {
            Ok(stage) => stage,
            Err(error) => {
                tracing::debug!(%error, "could not read the abandoned checkpoint stage");
                return Ok(false);
            }
        };
        let root = open_dir(&self.binding.project)?;
        for (i, (path, images)) in prepared.paths.iter().enumerate() {
            if images.before == images.after {
                continue;
            }
            let slot = i.to_string();
            let undo = || {
                if read_live(&root, path)?.map(|(image, _)| image) == images.after
                    && read_image(&stage, &slot)? == images.before
                {
                    self.lock()?;
                    if head_branch(self.context)?
                        == (record.binding.base.clone(), record.binding.branch.clone())
                    {
                        move_image(
                            &root,
                            &stage,
                            path,
                            &slot,
                            &Images {
                                before: images.after.clone(),
                                after: images.before.clone(),
                            },
                        )?;
                    }
                }
                Ok::<_, KvistError>(())
            };
            if let Err(error) = undo() {
                tracing::debug!(%error, "left a changed publishing path untouched");
            }
        }
        Ok(false)
    }

    /// Prepare against a saved, verified projection. The queue's live image
    /// can include other items' private dispositions; its commit image cannot.
    pub(in crate::task_commands) fn prepare_landing(&self, queue: QueueUpdate<'_>) -> Result<()> {
        self.lock()?;
        self.require_anchor()?;
        let record = self.read()?.ok_or_else(|| fail("no shelf to publish"))?;
        let State::Parked { registration } = &record.state else {
            return Err(fail("publication needs a parked shelf"));
        };
        reject(record.saved.is_none(), "publication needs a saved attempt")?;
        self.require_binding(&record)?;
        let projected = self.projected_context();
        let base = tree::entries(self.context, &record.binding.base)?;
        let saved = self.saved_tree(&record)?;
        let pinned = tree::entries(self.context, &saved)?;
        self.check_projection(registration, &record.binding.base, &base, &pinned)?;
        let before = tree::from_objects(self.context, &base)?;
        let after = tree::from_objects(self.context, &pinned)?;
        let scope = Snapshot {
            component: self.binding.component.clone(),
            entries: BTreeMap::new(),
        };
        let mut delta = BTreeMap::new();
        let mut changes = BTreeMap::new();
        for path in base
            .keys()
            .chain(pinned.keys().filter(|p| !base.contains_key(*p)))
        {
            if base.get(path) == pinned.get(path) {
                continue;
            }
            reject(
                !self.allowed_path(TaskKind::Implementation, path)?
                    && !self.allowed_path(TaskKind::ContractTest, path)?,
                "saved delta is outside source and contract test ownership",
            )?;
            delta.insert(
                path.clone(),
                (before.get(path).cloned(), after.get(path).cloned()),
            );
            changes.insert(
                scope.local_path(path)?,
                Change {
                    before: base.get(path).map(|entry| entry.git_entry()),
                    after: pinned.get(path).map(|entry| entry.git_entry()),
                },
            );
        }
        let queue_path = scope.repo_path("TODOS.yaml");
        let queue_mode = base
            .get(&queue_path)
            .ok_or_else(|| fail("task queue must be committed before detached publication"))?
            .mode;
        reject(
            [queue.before, queue.live_after]
                .iter()
                .any(|bytes| bytes.len() as u64 > MAX_SCOPE_FILE_BYTES),
            "task queue exceeds the publication bound",
        )?;
        delta.insert(
            queue_path.clone(),
            (
                Some(image(queue.before, queue_mode)),
                Some(image(queue.live_after, queue_mode)),
            ),
        );
        let committed_queue = self.publication_queue(&base, queue.before, queue.live_after)?;
        let queue_oid = text(git(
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
            &committed_queue,
            128,
        )?)?;
        let queue_entry = GitEntry {
            mode: queue_mode,
            oid: queue_oid,
        };
        let old_queue = base.get(&queue_path).map(|entry| entry.git_entry());
        if old_queue.as_ref() != Some(&queue_entry) {
            changes.insert(
                "TODOS.yaml".to_owned(),
                Change {
                    before: old_queue,
                    after: Some(queue_entry),
                },
            );
        }
        reject(
            changes.is_empty() || delta.len() > MAX_SCOPE_ENTRIES,
            "publication has no commit delta or too many paths",
        )?;

        let root = open_dir(&self.binding.project)?;
        let temporary = io(tempfile::Builder::new()
            .prefix(STAGE_PREFIX)
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in(&self.slot))?;
        let stage = temporary.path();
        let directory = name(stage)?.to_owned();
        let paths = stage_paths(&root, stage, delta, |path, expected| {
            let (content, bytes) = if path == queue_path {
                (
                    image(queue.live_after, queue_mode),
                    queue.live_after.to_vec(),
                )
            } else {
                tree::image(&projected.project_dir, path, MAX_SCOPE_FILE_BYTES)?
            };
            reject(
                content != *expected,
                "shelf changed while staging a postimage",
            )?;
            Ok(bytes)
        })?;
        let index = index_path(self.context)?;
        let (index_before, index_access, index_bytes) = read_canonical_index(&index)?;
        let expected = paths
            .keys()
            .filter_map(|path| {
                base.get(path)
                    .map(|entry| (path.as_str(), entry.git_entry()))
            })
            .collect();
        verify_overlap(self.context, &index, &paths, &expected)?;
        let commit = make_commit(
            self.context,
            &index,
            &self.binding.base,
            &scope,
            &changes,
            &format!(
                "checkpoint({}): complete {} execution (unaccepted)",
                self.binding.component, self.binding.item
            ),
        )?;
        let landed = tree::entries(self.context, &commit)?;
        let mut expected = base;
        for (path, change) in &changes {
            let path = scope.repo_path(path);
            if let Some(entry) = &change.after {
                let actual = landed
                    .get(&path)
                    .filter(|actual| actual.git_entry() == *entry)
                    .ok_or_else(|| fail("prepared commit is missing an owned postimage"))?;
                expected.insert(path, actual.clone());
            } else {
                expected.remove(&path);
            }
        }
        reject(
            landed != expected,
            "prepared commit contains an unexpected delta",
        )?;
        let post = stage.join(INDEX);
        io(stage_file(&post, &index_bytes)?.sync_all())?;
        write_entries(self.context, &post, &scope, &changes)?;
        let (index_after, _) = read_index(&post)?;
        let expected = paths
            .keys()
            .filter_map(|path| {
                landed
                    .get(path)
                    .map(|entry| (path.as_str(), entry.git_entry()))
            })
            .collect();
        verify_overlap(self.context, &post, &paths, &expected)?;
        io(io(File::open(&post))?.sync_all())?;
        sync_directory(stage)?;
        let prepared = PreparedLanding {
            commit,
            directory,
            paths,
            index_before,
            index_after,
            index_access,
        };
        reject(
            self.position(&record, &prepared)? != Position::Before,
            "target, index, queue or worktree changed during preparation",
        )?;
        let _retained_stage = temporary.keep();
        sync_directory(&self.slot)?;
        self.write(
            &Record {
                state: State::Landing {
                    registration: registration.clone(),
                    prepared,
                },
                ..record.clone()
            },
            &record,
        )
    }

    #[cfg(test)]
    pub(super) fn finish_landing(&self) -> Result<String> {
        self.finish_landing_with(|| Ok(()))
    }

    #[cfg(test)]
    pub(super) fn finish_landing_with(
        &self,
        before_move: impl FnOnce() -> Result<()>,
    ) -> Result<String> {
        self.finish_landing_inner(None, before_move, || Ok(()))
    }

    pub(super) fn publish_landing(&self, revalidate: impl Fn() -> Result<()>) -> Result<String> {
        self.finish_landing_inner(None, || Ok(()), revalidate)
    }

    pub(super) fn recover_landing(
        &self,
        proof: &LandingProof,
        require_policy: impl Fn() -> Result<()>,
    ) -> Result<String> {
        self.finish_landing_inner(Some(proof), || Ok(()), require_policy)
    }

    fn finish_landing_inner(
        &self,
        recovery: Option<&LandingProof>,
        before_move: impl FnOnce() -> Result<()>,
        require_policy: impl Fn() -> Result<()>,
    ) -> Result<String> {
        self.lock()?;
        let record = self.read()?.ok_or_else(|| fail("no retained landing"))?;
        let State::Landing {
            registration,
            prepared,
        } = &record.state
        else {
            if let State::Published { commit, .. } = record.state {
                return Ok(commit);
            }
            return Err(fail("no prepared landing to recover"));
        };
        self.require_landing(&record, prepared, false)?;
        require_policy()?;
        let current = || -> Result<LandingProof> {
            if recovery.is_some() {
                self.landing_proof(&record, false)
            } else {
                let position = self.position(&record, prepared)?;
                let (head, index, disposition) = match position {
                    Position::Before => (
                        record.binding.base.clone(),
                        prepared.index_before.clone(),
                        RecoveryDisposition::Move {
                            remaining: (0..prepared.paths.len()).collect(),
                        },
                    ),
                    Position::After => (
                        prepared.commit.clone(),
                        prepared.index_after.clone(),
                        RecoveryDisposition::Installed,
                    ),
                    Position::Fenced => {
                        return Err(fail(
                            "checkpoint ref, index, queue, worktree or backup diverged",
                        ));
                    }
                };
                Ok(LandingProof {
                    head,
                    branch: record.binding.branch.clone(),
                    index,
                    index_access: prepared.index_access.clone(),
                    disposition,
                })
            }
        };
        let proof = current()?;
        reject(
            recovery.is_some_and(|approved| approved != &proof),
            "landing placement changed since recovery preview",
        )?;
        match &proof.disposition {
            RecoveryDisposition::Move { .. } | RecoveryDisposition::InstallIndex => {
                let stage = self.landing_stage(prepared)?;
                let stage_dir = private_dir(&stage)?;
                let root = open_dir(&self.binding.project)?;
                let (state, index_after) = read_index(&stage.join(INDEX))?;
                reject(
                    state != prepared.index_after,
                    "retained index postimage changed",
                )?;
                let verify_installed = || {
                    self.lock()?;
                    require_policy()?;
                    reject(
                        self.read()?.as_ref() != Some(&record),
                        "landing receipt changed during publication",
                    )?;
                    verify_live(&root, &prepared.paths, Position::After)?;
                    verify_stage(&stage_dir, &prepared.paths, Position::After)
                };
                super::super::publish_index_with_ref_check(
                    self.context,
                    &prepared.commit,
                    &record.binding.base,
                    (
                        &proof.head,
                        &proof.branch,
                        Some(IndexPlacement {
                            before: &prepared.index_before,
                            after: &prepared.index_after,
                            access: &prepared.index_access,
                        }),
                    ),
                    "Kvist detached task checkpoint (UNACCEPTED)",
                    |index| {
                        reject(
                            read_index(index)?.0 != prepared.index_before,
                            "Git index changed before landing",
                        )?;
                        io(fs::write(index, index_after))
                    },
                    (
                        || {
                            reject(
                                current()? != proof,
                                "landing placement changed before moving paths",
                            )?;
                            require_policy()?;
                            before_move()?;
                            if let RecoveryDisposition::Move { remaining } = &proof.disposition {
                                for (i, (path, images)) in prepared.paths.iter().enumerate() {
                                    if remaining.contains(&i) {
                                        move_image(
                                            &root,
                                            &stage_dir,
                                            path,
                                            &i.to_string(),
                                            images,
                                        )?;
                                    }
                                }
                            }
                            verify_installed()
                        },
                        verify_installed,
                    ),
                )?;
            }
            RecoveryDisposition::Installed => self.clear_landing_lock(prepared)?,
            RecoveryDisposition::Abandon => {
                return Err(fail("abandonment does not authorize publication"));
            }
        }
        reject(
            current()?.disposition != RecoveryDisposition::Installed,
            "landing changed before queue reconciliation; preserve both copies",
        )?;
        let commit = prepared.commit.clone();
        self.write(
            &Record {
                state: State::Published {
                    registration: registration.clone(),
                    commit: commit.clone(),
                },
                ..record.clone()
            },
            &record,
        )?;
        Ok(commit)
    }

    fn require_landing(
        &self,
        record: &Record,
        prepared: &PreparedLanding,
        abandon: bool,
    ) -> Result<()> {
        reject(
            record.binding.definition != self.binding.definition
                || record.binding.policy != self.binding.policy
                || !valid_oid(&prepared.commit),
            "landing approval or recorded commit no longer matches",
        )?;
        if !abandon {
            self.require_object(&prepared.commit, "commit")?;
        }
        Ok(())
    }

    pub(super) fn landing_proof(&self, record: &Record, abandon: bool) -> Result<LandingProof> {
        let State::Landing { prepared, .. } = &record.state else {
            return Err(fail("there is no prepared landing for this item"));
        };
        self.require_landing(record, prepared, abandon)?;
        let (head, branch) = head_branch(self.context)?;
        reject(
            branch != record.binding.branch,
            "return to the original target branch before recovering the landing",
        )?;
        let index_path = index_path(self.context)?;
        let (index, index_access, _) = read_canonical_index(&index_path)?;
        reject(
            !abandon && index_access != prepared.index_access,
            "landing is fenced: canonical Git index access metadata changed",
        )?;
        let stage = self.landing_stage(prepared)?;
        let stage_dir = private_dir(&stage)?;
        reject(
            read_index(&stage.join(INDEX))?.0 != prepared.index_after,
            "retained index postimage changed",
        )?;
        let root = open_dir(&self.binding.project)?;
        let remaining = uninstalled_paths(&root, &stage_dir, &prepared.paths)?;
        let disposition = if abandon {
            reject(
                remaining.len()
                    != prepared
                        .paths
                        .values()
                        .filter(|images| images.before != images.after)
                        .count()
                    || head == prepared.commit,
                "cannot abandon a landing once paths or the target ref moved",
            )?;
            if head != record.binding.base {
                verify_descent(self.context, &record.binding.base, &head)?;
                reject(
                    git_text(self.context, None, &["merge-base", &head, &prepared.commit])?
                        == prepared.commit,
                    "the prepared commit already belongs to the target history",
                )?;
            }
            RecoveryDisposition::Abandon
        } else if head == record.binding.base && index == prepared.index_before {
            RecoveryDisposition::Move { remaining }
        } else if head == prepared.commit
            && remaining.is_empty()
            && index == prepared.index_before
            && index != prepared.index_after
        {
            RecoveryDisposition::InstallIndex
        } else if remaining.is_empty() {
            if head != prepared.commit {
                verify_descent(self.context, &prepared.commit, &head).map_err(|error| {
                    fail(format!("landing ref or index changed before installation: {error}; preserve the private slot"))
                })?;
            }
            let landed = tree::entries(self.context, &prepared.commit)?;
            let expected = prepared
                .paths
                .keys()
                .filter_map(|path| {
                    landed
                        .get(path)
                        .map(|entry| (path.as_str(), entry.git_entry()))
                })
                .collect();
            verify_overlap(self.context, &index_path, &prepared.paths, &expected)?;
            RecoveryDisposition::Installed
        } else {
            return Err(fail(
                "landing ref, index or path placement is not a recorded state; preserve both copies",
            ));
        };
        let (current_index, current_access, _) = read_canonical_index(&index_path)?;
        reject(
            head_branch(self.context)? != (head.clone(), branch.clone())
                || current_index != index
                || current_access != index_access
                || self.read()?.as_ref() != Some(record),
            "landing changed during recovery inspection",
        )?;
        Ok(LandingProof {
            head,
            branch,
            index,
            index_access,
            disposition,
        })
    }

    pub(super) fn abandon_landing(&self, record: &Record, proof: &LandingProof) -> Result<()> {
        self.lock()?;
        reject(
            &self.landing_proof(record, true)? != proof,
            "landing changed since recovery preview",
        )?;
        let State::Landing {
            registration,
            prepared,
        } = &record.state
        else {
            return Err(fail("no landing to abandon"));
        };
        self.clear_landing_lock(prepared)?;
        self.archive("landing", record)?;
        self.write(
            &Record {
                state: State::Parked {
                    registration: registration.clone(),
                },
                ..record.clone()
            },
            record,
        )
    }

    fn clear_landing_lock(&self, prepared: &PreparedLanding) -> Result<()> {
        reject(!valid_oid(&prepared.commit), "invalid checkpoint identity")?;
        let index = index_path(self.context)?;
        let owner = parent_dir(&index)?.join(format!("kvist-checkpoint-{}.owner", prepared.commit));
        let lock = PathBuf::from(format!("{}.lock", index.display()));
        IndexLock::recover(&lock, &owner, &prepared.commit)
    }

    pub(super) fn require_publication(&self, commit: &str, head: &str) -> Result<()> {
        reject(!valid_oid(commit), "invalid published checkpoint ID")?;
        if head != commit {
            verify_descent(self.context, commit, head).map_err(|error| {
                fail(format!(
                    "the current target does not contain the published checkpoint: {error}"
                ))
            })?;
        }
        Ok(())
    }

    pub(in crate::task_commands) fn retire_published(&self) -> Result<()> {
        self.lock()?;
        let record = self
            .read()?
            .ok_or_else(|| fail("no published shelf to retire"))?;
        let State::Published {
            registration,
            commit,
        } = &record.state
        else {
            return Err(fail(
                "do not remove a projection before publication is reconciled",
            ));
        };
        let (head, branch) = head_branch(self.context)?;
        reject(
            branch != record.binding.branch,
            "cannot prove the published shelf still belongs to this target",
        )?;
        self.require_publication(commit, &head)?;
        let projected = self.projected_at(&record.binding.base);
        if path_metadata(&projected.project_dir)?.is_none() {
            if path_metadata(&registration.admin)?.is_some() {
                self.archive_registration(registration, &projected.project_dir, &record, &head)?;
            }
            return Ok(());
        }
        if registration.owner.is_none() {
            eprintln!(
                "Retained the published checkout for {:?}: its recorded registration does not bind ownership.",
                record.binding.item
            );
            return Ok(());
        }
        let base = tree::entries(self.context, &record.binding.base)?;
        let mut expected = tree::entries(self.context, commit)?;
        let queue = self.queue_path();
        let baseline = base
            .get(&queue)
            .ok_or_else(|| fail("the published shelf has no baseline queue"))?;
        expected.insert(queue, baseline.clone());
        self.check_projection(registration, &record.binding.base, &base, &expected)?;
        self.lock()?;
        reject(
            head_branch(self.context)? != (head, branch),
            "target changed during worktree retirement",
        )?;
        let checkout = projected
            .project_dir
            .to_str()
            .ok_or_else(|| fail("private projection path must be UTF-8"))?;
        git(
            self.context,
            None,
            &["worktree", "remove", "--force", "--force", "--", checkout],
            &[],
            MAX_GIT_OUTPUT,
        )?;
        sync_directory(&self.slot)?;
        let worktrees = parent_dir(&registration.admin)?;
        if path_metadata(worktrees)?.is_some() {
            sync_directory(worktrees)?;
        }
        sync_directory(parent_dir(worktrees)?)
    }

    fn archive_registration(
        &self,
        registration: &Registration,
        checkout: &Path,
        record: &Record,
        head: &str,
    ) -> Result<()> {
        let admin = &registration.admin;
        let verified = self.require_registration_markers(admin, checkout, &record.binding.base)?;
        let metadata = io(verified.metadata())?;
        let worktrees = parent_dir(admin)?;
        let common = parent_dir(worktrees)?;
        let archive = format!("kvist-retired-worktree-{}", hash_key(&record.binding)?);
        self.lock()?;
        let (current_head, current_branch) = head_branch(self.context)?;
        reject(
            current_head != head
                || current_branch != record.binding.branch
                || path_metadata(checkout)?.is_some(),
            "target or private checkout changed during retirement; preserve it for inspection",
        )?;
        renameat2(
            open_dir(worktrees)?,
            name(admin)?,
            open_dir(common)?,
            archive.as_str(),
            RenameFlags::RENAME_NOREPLACE,
        )
        .map_err(|error| {
            fail(format!(
                "cannot archive the retired worktree registration: {error}"
            ))
        })?;
        sync_directory(worktrees)?;
        sync_directory(common)?;
        let archived = io(open_dir(&common.join(archive))?.metadata())?;
        reject(
            (archived.dev(), archived.ino()) != (metadata.dev(), metadata.ino()),
            "worktree registration changed during archival; preserve it for inspection",
        )
    }

    fn position(&self, record: &Record, prepared: &PreparedLanding) -> Result<Position> {
        let (head, branch) = head_branch(self.context)?;
        if branch != record.binding.branch {
            return Ok(Position::Fenced);
        }
        let (index, access, _) = read_canonical_index(&index_path(self.context)?)?;
        if access != prepared.index_access {
            return Ok(Position::Fenced);
        }
        let position = if head == record.binding.base && index == prepared.index_before {
            Position::Before
        } else if head == prepared.commit && index == prepared.index_after {
            Position::After
        } else {
            return Ok(Position::Fenced);
        };
        let root = open_dir(&self.binding.project)?;
        let stage = private_dir(&self.landing_stage(prepared)?)?;
        verify_live(&root, &prepared.paths, position)?;
        verify_stage(&stage, &prepared.paths, position)?;
        Ok(position)
    }

    pub(super) fn landing_stage(&self, prepared: &PreparedLanding) -> Result<PathBuf> {
        let generation = prepared.directory.strip_prefix(STAGE_PREFIX);
        reject(
            generation.is_none_or(|value| {
                value.is_empty()
                    || value.len() > 32
                    || !value.bytes().all(|byte| byte.is_ascii_alphanumeric())
            }),
            "invalid retained landing generation",
        )?;
        Ok(self.slot.join(&prepared.directory))
    }
}

impl tree::TreeEntry {
    fn git_entry(&self) -> GitEntry {
        GitEntry {
            mode: self.mode,
            oid: self.oid.clone(),
        }
    }
}

fn image(bytes: &[u8], mode: u32) -> FileState {
    FileState {
        digest: hex::encode(Sha256::digest(bytes)),
        mode,
        size: bytes.len() as u64,
    }
}

fn stage_file(path: &Path, bytes: &[u8]) -> Result<File> {
    let mut file = io(OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path))?;
    io(file.write_all(bytes))?;
    Ok(file)
}

fn stage_paths(
    root: &File,
    stage: &Path,
    delta: BTreeMap<String, (Option<FileState>, Option<FileState>)>,
    postimage: impl Fn(&str, &FileState) -> Result<Vec<u8>>,
) -> Result<BTreeMap<String, Images>> {
    let mut paths = BTreeMap::new();
    for (i, (path, (before, after))) in delta.into_iter().enumerate() {
        let captured = read_live(root, &path)?;
        reject(
            captured.as_ref().map(|(image, _)| &image.content) != before.as_ref(),
            &format!("landing is fenced: worktree content or Git mode differs at {path:?}"),
        )?;
        let post = match after {
            Some(content) if Some(&content) == before.as_ref() => {
                captured.as_ref().map(|(image, _)| image.clone())
            }
            Some(content) => {
                let bytes = postimage(&path, &content)?;
                let file = stage_file(&stage.join(i.to_string()), &bytes)?;
                let initial = io(file.metadata())?;
                let access = match &captured {
                    Some((_, access)) => io(access.with_git_mode(content.mode))?,
                    None => FileAccess::private(&initial, content.mode),
                };
                io(access.install(&file, &initial))?;
                io(file.sync_all())?;
                Some(PathImage {
                    content,
                    access: access.state(),
                })
            }
            None => None,
        };
        paths.insert(
            path,
            Images {
                before: captured.map(|(image, _)| image),
                after: post,
            },
        );
    }
    Ok(paths)
}

fn read_index(path: &Path) -> Result<(FileState, Vec<u8>)> {
    super::super::index_content(&mut open_index(path)?)
}

fn read_canonical_index(path: &Path) -> Result<(FileState, AccessState, Vec<u8>)> {
    let mut file = open_index(path)?;
    let metadata = regular(&file, MAX_INDEX)?;
    let access = io(FileAccess::read(&file, &metadata))?.state();
    let (content, bytes) = super::super::index_content(&mut file)?;
    reject(
        stamp(&metadata) != stamp(&io(file.metadata())?),
        "index access metadata changed while reading its contents",
    )?;
    Ok((content, access, bytes))
}

fn open_index(path: &Path) -> Result<File> {
    let directory = open_dir(parent_dir(path)?)?;
    open_child(&directory, name(path)?)?.ok_or_else(|| fail("publication index is missing"))
}

fn verify_overlap(
    context: &TaskContext,
    index: &Path,
    paths: &BTreeMap<String, Images>,
    expected: &BTreeMap<&str, GitEntry>,
) -> Result<()> {
    let args = ["ls-files", "-v", "--stage", "-z"];
    let output = git(context, Some(index), &args, &[], MAX_GIT_OUTPUT)?;
    let mut seen = 0;
    for row in output
        .split(|byte| *byte == 0)
        .filter(|row| !row.is_empty())
    {
        let row = std::str::from_utf8(row).map_err(|_| fail("non-UTF-8 Git index path"))?;
        let (fields, path) = row
            .split_once('\t')
            .ok_or_else(|| fail("invalid Git index row"))?;
        if let Some(entry) = expected.get(path) {
            reject(
                fields != format!("H {:o} {} 0", entry.mode, entry.oid),
                &format!("staged or flagged overlap at {path:?}"),
            )?;
            seen += 1;
            continue;
        }
        let prefix = format!("{path}/");
        reject(
            paths.contains_key(path)
                || path
                    .match_indices('/')
                    .any(|(i, _)| paths.contains_key(&path[..i]))
                || paths
                    .range(prefix.clone()..)
                    .next()
                    .is_some_and(|(p, _)| p.starts_with(&prefix)),
            &format!("staged path overlaps detached publication at {path:?}"),
        )?;
    }
    reject(
        seen != expected.len(),
        "a publication path was removed from the Git index",
    )
}

fn parent(root: &File, path: &str, create: bool) -> Result<Option<File>> {
    reject(!tree::valid_path(path), "invalid landing path")?;
    let mut directory = io(root.try_clone())?;
    if let Some((parents, _)) = path.rsplit_once('/') {
        for part in parents.split('/') {
            if create {
                match mkdirat(&directory, part, Mode::S_IRWXU) {
                    Ok(()) => io(directory.sync_all())?,
                    Err(Errno::EEXIST) => {}
                    Err(error) => {
                        return Err(fail(format!("cannot create landing directory: {error}")));
                    }
                }
            }
            let Some(child) = open_child(&directory, part)? else {
                return Ok(None);
            };
            reject(
                !io(child.metadata())?.is_dir(),
                "landing ancestor is not a directory",
            )?;
            directory = child;
        }
    }
    Ok(Some(directory))
}

fn capture_image(directory: &File, file: &str) -> Result<Option<(PathImage, FileAccess)>> {
    let Some(mut file) = open_child(directory, file)? else {
        return Ok(None);
    };
    let before = regular(&file, MAX_SCOPE_FILE_BYTES)?;
    let access = io(FileAccess::read(&file, &before))?;
    let (content, _) = state(&mut file)?;
    reject(
        stamp(&before) != stamp(&regular(&file, MAX_SCOPE_FILE_BYTES)?),
        "landing access metadata or content changed while being read",
    )?;
    Ok(Some((
        PathImage {
            content,
            access: access.state(),
        },
        access,
    )))
}

fn read_live(root: &File, path: &str) -> Result<Option<(PathImage, FileAccess)>> {
    match parent(root, path, false)? {
        Some(directory) => capture_image(&directory, name(Path::new(path))?),
        None => Ok(None),
    }
}

fn read_image(directory: &File, file: &str) -> Result<Option<PathImage>> {
    Ok(capture_image(directory, file)?.map(|(image, _)| image))
}

fn verify_live(root: &File, paths: &BTreeMap<String, Images>, position: Position) -> Result<()> {
    for (path, images) in paths {
        let expected = if position == Position::Before {
            &images.before
        } else {
            &images.after
        };
        let actual = read_live(root, path)?.map(|(image, _)| image);
        reject(
            actual != *expected,
            &format!(
                "landing is fenced: queue or worktree differs at {path:?}; preserve both copies"
            ),
        )?;
    }
    Ok(())
}

fn verify_stage(stage: &File, paths: &BTreeMap<String, Images>, position: Position) -> Result<()> {
    for (i, (path, images)) in paths.iter().enumerate() {
        let expected = if images.before == images.after {
            &None
        } else if position == Position::Before {
            &images.after
        } else {
            &images.before
        };
        reject(
            read_image(stage, &i.to_string())? != *expected,
            &format!(
                "landing is fenced: staged or displaced image at {path:?} differs; preserve both copies"
            ),
        )?;
    }
    Ok(())
}

fn uninstalled_paths(
    root: &File,
    stage: &File,
    paths: &BTreeMap<String, Images>,
) -> Result<BTreeSet<usize>> {
    let mut remaining = BTreeSet::new();
    for (i, (path, images)) in paths.iter().enumerate() {
        let live = read_live(root, path)?.map(|(image, _)| image);
        let backup = read_image(stage, &i.to_string())?;
        if images.before == images.after && live == images.before && backup.is_none() {
            continue;
        }
        if images.before != images.after && live == images.before && backup == images.after {
            remaining.insert(i);
        } else if images.before == images.after || live != images.after || backup != images.before {
            return Err(fail(format!(
                "landing is fenced: live or retained image differs at {path:?}; preserve both copies"
            )));
        }
    }
    Ok(remaining)
}

fn move_image(root: &File, stage: &File, path: &str, slot: &str, images: &Images) -> Result<()> {
    if images.before == images.after {
        return Ok(());
    }
    let directory = parent(root, path, images.before.is_none())?
        .ok_or_else(|| fail("landing directory disappeared"))?;
    let file = name(Path::new(path))?;
    reject(
        read_image(&directory, file)? != images.before,
        &format!("worktree changed before landing {path:?}; preserve both copies"),
    )?;
    reject(
        read_image(stage, slot)? != images.after,
        &format!("staged image changed before landing {path:?}; preserve both copies"),
    )?;
    let moved = match (&images.before, &images.after) {
        (None, Some(_)) => renameat2(stage, slot, &directory, file, RenameFlags::RENAME_NOREPLACE),
        (Some(_), None) => renameat2(&directory, file, stage, slot, RenameFlags::RENAME_NOREPLACE),
        (Some(_), Some(_)) => {
            renameat2(stage, slot, &directory, file, RenameFlags::RENAME_EXCHANGE)
        }
        (None, None) => return Ok(()),
    };
    moved.map_err(|error| {
        fail(format!(
            "cannot move landing path {path:?}: {error}; preserve both copies"
        ))
    })?;
    io(directory.sync_all())?;
    io(stage.sync_all())?;
    reject(
        read_image(stage, slot)? != images.before || read_image(&directory, file)? != images.after,
        &format!("file raced landing at {path:?}; its displaced image is retained"),
    )
}
