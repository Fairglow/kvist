use super::*;
use crate::task_commands::{
    continuous::{REVIEW_PATH, review_artifact_key},
    contract_gate,
};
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
                    evidence
                        .review_target
                        .as_deref()
                        .unwrap_or(&record.binding.base),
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
        let State::Parked {
            registration: original,
        } = &old.state
        else {
            return Err(fail("replay requires a parked projection"));
        };
        let mut saved = old.saved.clone();
        let mut candidate = self.clone();
        candidate.generation = self.replay_generation(&old)?;
        let projected = candidate.projected_context();
        let (registration, expected) = self.materialize(&projected, &plan.inventory)?;
        require_reconciliation(
            original.owner != registration.owner,
            "candidate cannot reproduce the saved projection owner and group",
        )?;
        let base = tree::entries(self.context, &plan.new_base)?;
        candidate.check_projection(&registration, &plan.new_base, &base, &plan.inventory)?;
        if let Some(pin) = &mut saved {
            let effects = changes(&base, &plan.inventory)
                .into_iter()
                .map(|(path, _)| (path.to_owned(), expected.get(path).cloned()))
                .collect();
            pin.tree = self.write_tree(&projected, &plan.new_base, &expected, &effects)?;
        } else {
            reject(
                plan.inventory != base,
                "replay without a saved attempt must match the new base",
            )?;
        }
        let replay_verification = verify(TaskSource {
            project_dir: &projected.project_dir,
            component_dir: &projected.component_dir,
        })?;
        self.require_anchor()?;
        let old_base = tree::entries(self.context, &plan.old_base)?;
        let old_tree = tree::entries(self.context, &plan.parked_tree)?;
        self.check_projection(original, &plan.old_base, &old_base, &old_tree)?;
        candidate.check_projection(&registration, &plan.new_base, &base, &plan.inventory)?;
        self.archive("replay", &old)?;
        self.write(
            &Record {
                binding: self.binding.clone(),
                state: State::Parked { registration },
                saved,
                replay_verification,
                generation: candidate.generation,
                reconciliation: None,
                ..old.clone()
            },
            &old,
        )
    }

    pub(super) fn plan_replay(&self, required_paths: &BTreeSet<String>) -> Result<ReplayPlan> {
        self.plan_replay_inner(required_paths, false)
    }

    pub(super) fn plan_reconciliation(
        &self,
        required_paths: &BTreeSet<String>,
    ) -> Result<ReplayPlan> {
        self.plan_replay_inner(required_paths, true)
    }

    pub(super) fn approved_reconciliation(&self, record: &Record) -> Result<bool> {
        let Some(authorization) = &record.reconciliation else {
            return Ok(false);
        };
        let mut current = self.binding.clone();
        current.base.clone_from(&authorization.base);
        if &current != authorization {
            return Ok(false);
        }
        if authorization.base != self.binding.base {
            verify_descent(self.context, &authorization.base, &self.binding.base).map_err(
                |error| KvistError::DetachedShelfNeedsReconciliation {
                    reason: format!(
                        "cannot prove the approved publishing target advanced: {error}"
                    ),
                },
            )?;
        }
        Ok(true)
    }

    fn replay_generation(&self, record: &Record) -> Result<u64> {
        if record.binding.base == self.binding.base {
            self.generation
                .checked_add(1)
                .ok_or_else(|| fail("shelf generation limit reached"))
        } else {
            Ok(self.generation)
        }
    }

    fn plan_replay_inner(
        &self,
        required_paths: &BTreeSet<String>,
        preview_reconciliation: bool,
    ) -> Result<ReplayPlan> {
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
        let definition_changed = current.definition != record.binding.definition;
        current.definition.clone_from(&record.binding.definition);
        let rebind = preview_reconciliation || self.approved_reconciliation(&record)?;
        if rebind {
            current.policy.clone_from(&record.binding.policy);
        }
        require_reconciliation(
            current != record.binding,
            "approved policy or target changed",
        )?;
        reject(
            new_base == current.base && !rebind,
            "replay requires a target advance or approved reconciliation",
        )?;
        require_reconciliation(
            path_metadata(&checkout_path(
                &self.slot,
                self.replay_generation(&record)?,
                &new_base,
            ))?
            .is_some(),
            "an unused replay candidate already exists; preview an explicit shelf restart",
        )?;
        if new_base != current.base {
            verify_descent(self.context, &current.base, &new_base).map_err(|error| {
                KvistError::DetachedShelfNeedsReconciliation {
                    reason: format!("cannot prove the same target advanced: {error}"),
                }
            })?;
        }
        let parked_tree = self.saved_tree(&record)?;
        let base = tree::entries(self.context, &current.base)?;
        let parked = tree::entries(self.context, &parked_tree)?;
        let target = tree::entries(self.context, &new_base)?;
        self.check_projection(registration, &current.base, &base, &parked)?;
        let held_contract = self.held_contract(&record)?;
        let queue_path = self.queue_path();
        let queue_changed = base.get(&queue_path) != target.get(&queue_path);
        require_reconciliation(
            definition_changed && !queue_changed,
            "approved task definitions changed outside the committed queue",
        )?;
        if queue_changed {
            require_reconciliation(
                !self.independent_queue_advance(
                    &base,
                    &target,
                    &record.binding.definition,
                    held_contract,
                )?,
                "target changed task definitions, component state, or a non-independent queue disposition",
            )?;
        }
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
                held_contract.is_some() && self.allowed_path(TaskKind::ContractTest, path)?,
                format!("target changed the retained public-contract suite at {path:?}"),
            )?;
            require_reconciliation(
                overlaps(path, &required)
                    || (path != queue_path && !self.is_disjoint_source_input(path)?),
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

    fn held_contract<'a>(&self, record: &'a Record) -> Result<Option<&'a str>> {
        let Some(pin) = record.saved.as_ref().filter(|pin| {
            pin.phase.kind == TaskKind::ContractTest
                && !record.completed.contains_key(&pin.phase.task_id)
        }) else {
            return Ok(None);
        };
        let journal = self.journal(&pin.phase)?;
        pin.journal.suffix(&journal)?;
        for event in Self::journal_events(&journal[..pin.journal.length]) {
            let event = event?;
            if event["phase"] == contract_gate::HELD
                && event["task_id"].as_str() == Some(&pin.phase.task_id)
                && event["attempt_id"].as_str() == Some(&pin.phase.attempt)
            {
                return Ok(Some(&pin.phase.task_id));
            }
        }
        Ok(None)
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
