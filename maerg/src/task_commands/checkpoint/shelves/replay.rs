use super::*;
use crate::task_commands::continuous::{REVIEW_PATH, review_artifact_key};
use tree::{Tree, TreeEntry};

/// A candidate for a new private worktree, not authority to execute it.
#[derive(Debug)]
pub(super) struct ReplayPlan {
    pub(super) old_base: String,
    pub(super) parked_tree: String,
    pub(super) new_base: String,
    pub(super) target: String,
    pub(super) inventory: Tree,
}

impl Store<'_> {
    pub(super) fn require_replay_journal(
        &self,
        phase: &Phase,
        before: &JournalBoundary,
    ) -> Result<()> {
        let journal = self.journal(phase)?;
        for event in Self::journal_events(before.suffix(&journal)?) {
            let event = event?;
            reject(
                event["phase"] != "verification"
                    || event["task_id"] != phase.task_id
                    || event.get("schema_version").is_some()
                    || event.get("attempt_id").is_some(),
                "the retained attempt lifecycle changed during replay",
            )?;
        }
        Ok(())
    }

    pub(super) fn replay_review_digest(
        &self,
        task_id: &str,
        attempt: &str,
        target: &str,
    ) -> Result<String> {
        let name = review_artifact_key(task_id, attempt, Some(target));
        let path = self
            .context
            .component_dir
            .join(REVIEW_PATH)
            .join(format!("{name}.json"));
        let text = tree::read_exact_marker(&path, MAX_SCOPE_FILE_BYTES)?;
        Ok(digest(text.as_bytes()))
    }

    pub(super) fn require_replay_reviews(&self, record: &Record) -> Result<()> {
        for evidence in &record.replay_verification {
            if let Some(expected) = &evidence.review_digest {
                let actual = self.replay_review_digest(
                    &evidence.task_id,
                    &evidence.attempt_id,
                    &record.binding.base,
                )?;
                reject(
                    actual != *expected,
                    "replayed review report no longer matches authenticated shelf evidence",
                )?;
            }
        }
        Ok(())
    }

    pub(super) fn replay(
        &self,
        required_paths: &BTreeSet<String>,
        verify: impl FnOnce(TaskSource<'_>) -> Result<Vec<ReplayVerification>>,
    ) -> Result<()> {
        self.lock()?;
        let plan = self.plan_replay(required_paths)?;
        let old = self
            .read()?
            .ok_or_else(|| fail("replay receipt disappeared"))?;
        reject(
            old.binding.base != plan.old_base
                || self.saved_tree(&old)? != plan.parked_tree
                || plan.new_base != self.binding.base
                || plan.target != self.binding.branch,
            "replay identity changed after planning",
        )?;
        let mut saved = old
            .saved
            .clone()
            .ok_or_else(|| fail("replay needs a pinned shelf"))?;
        self.archive("replay", &old)?;
        let replaying = Record {
            state: State::Replaying,
            ..old.clone()
        };
        self.write(&replaying, Some(&old))?;
        let projected = self.projected_context();
        let (registration, expected) = self.materialize(&projected, &plan.inventory)?;
        let base = tree::entries(self.context, &plan.new_base)?;
        let effects = changes(&base, &plan.inventory)
            .into_iter()
            .map(|(path, _)| (path.to_owned(), expected.get(path).cloned()))
            .collect();
        let tree = self.write_tree(&projected, &plan.new_base, &expected, &effects)?;
        self.pin_object(&tree)?;
        self.check_projection(&registration, &plan.new_base, &base, &plan.inventory)?;
        let replay_verification = verify(TaskSource {
            project_dir: &projected.project_dir,
            component_dir: &projected.component_dir,
        })?;
        self.require_anchor()?;
        self.check_projection(&registration, &plan.new_base, &base, &plan.inventory)?;
        saved.tree = tree;
        self.write(
            &Record {
                binding: self.binding.clone(),
                state: State::Parked { registration },
                saved: Some(saved),
                replay_verification,
                ..old
            },
            Some(&replaying),
        )
    }

    pub(super) fn plan_replay(&self, required_paths: &BTreeSet<String>) -> Result<ReplayPlan> {
        self.require_anchor()?;
        reject(
            required_paths.len() > MAX_SCOPE_ENTRIES
                || required_paths.iter().any(|path| !tree::valid_path(path)),
            "invalid required input paths for shelf replay",
        )?;
        let record = self
            .read()?
            .ok_or_else(|| fail("replay requires a retained shelf"))?;
        let State::Parked { registration } = &record.state else {
            return Err(fail(
                "unfinished shelf operation is fenced; cannot plan replay",
            ));
        };
        self.require_replay_reviews(&record)?;
        let mut current = self.binding.clone();
        let new_base = std::mem::replace(&mut current.base, record.binding.base.clone());
        require_reconciliation(
            current != record.binding,
            "approved definition, policy or target changed",
        )?;
        reject(new_base == current.base, "replay requires a target advance")?;
        verify_descent(self.context, &current.base, &new_base).map_err(|error| {
            KvistError::DetachedShelfNeedsReconciliation {
                reason: format!("cannot prove the same target advanced: {error}"),
            }
        })?;
        reject(
            record.saved.is_none(),
            "parked shelf has no authenticated pin",
        )?;
        let parked_tree = self.saved_tree(&record)?;
        let base = tree::entries(self.context, &current.base)?;
        let parked = tree::entries(self.context, &parked_tree)?;
        let target = tree::entries(self.context, &new_base)?;
        self.check_projection(registration, &current.base, &base, &parked)?;
        let delta = changes(&base, &parked);
        let owned = delta.iter().map(|(path, _)| *path).collect::<BTreeSet<_>>();
        let required = required_paths
            .iter()
            .map(String::as_str)
            .collect::<BTreeSet<_>>();
        for (path, _) in changes(&base, &target) {
            require_reconciliation(
                overlaps(path, &owned),
                format!("target overlaps a shelved path at {path:?}"),
            )?;
            require_reconciliation(
                overlaps(path, &required)
                    || (!self.is_disjoint_source_input(path)?
                        && !self.independent_queue_advance(path, &base, &target)?),
                format!("target changed a controlled input at {path:?}"),
            )?;
        }
        let mut inventory = target;
        for (path, after) in delta {
            if let Some(after) = after {
                inventory.insert(path.to_owned(), after.clone());
            } else {
                inventory.remove(path);
            }
        }
        tree::validate_inventory(&inventory)?;
        self.require_anchor()?;
        reject(
            self.read()?.as_ref() != Some(&record) || self.saved_tree(&record)? != parked_tree,
            "shelf identity changed during replay planning",
        )?;
        Ok(ReplayPlan {
            old_base: current.base,
            parked_tree,
            new_base,
            target: current.branch,
            inventory,
        })
    }

    fn is_disjoint_source_input(&self, path: &str) -> Result<bool> {
        let controlled = path.split('/').any(|part| {
            matches!(
                part,
                "AGENTS.md"
                    | "REQUIREMENTS.md"
                    | "CONTRACT.md"
                    | "DESIGN.md"
                    | "TODOS.yaml"
                    | "Cargo.toml"
                    | "Cargo.lock"
                    | "build.rs"
                    | ".cargo"
                    | ".gitattributes"
                    | ".gitignore"
                    | ".gitmodules"
                    | ".kvist"
            )
        });
        Ok(!controlled
            && (self.allowed_path(TaskKind::Implementation, path)?
                || self.allowed_path(TaskKind::ContractTest, path)?))
    }
}

fn changes<'a>(base: &'a Tree, after: &'a Tree) -> Vec<(&'a str, Option<&'a TreeEntry>)> {
    base.keys()
        .chain(after.keys().filter(|path| !base.contains_key(*path)))
        .filter_map(|path| {
            let post = after.get(path);
            (base.get(path) != post).then_some((path.as_str(), post))
        })
        .collect()
}

fn overlaps(path: &str, paths: &BTreeSet<&str>) -> bool {
    if paths.contains(path)
        || path
            .match_indices('/')
            .any(|(i, _)| paths.contains(&path[..i]))
    {
        return true;
    }
    let prefix = format!("{path}/");
    paths
        .range(prefix.as_str()..)
        .next()
        .is_some_and(|other| other.starts_with(&prefix))
}
