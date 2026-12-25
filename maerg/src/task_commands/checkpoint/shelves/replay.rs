use super::*;
use crate::task_commands::{
    append_scope_child,
    continuous::{REVIEW_PATH, review_artifact_key},
    contract_gate, scope_file_digest, scoped_digest,
};
use tree::{Tree, TreeEntry};

pub(in crate::task_commands) fn publishing_contract_suite(context: &TaskContext) -> Result<String> {
    committed_contract_suite(context, &head_branch(context)?.0)
}

fn component_contract_path(context: &TaskContext) -> Result<PathBuf> {
    crate::contract_tests::relative_to_project(&context.project_dir, &context.component_dir)?
        .ok_or_else(|| fail("the component has no external contract suite"))
}

pub(super) fn committed_contract_suite(context: &TaskContext, revision: &str) -> Result<String> {
    let suite = component_contract_path(context)?;
    let mut files = tree::entries(context, revision)?;
    files.retain(|path, _| crate::contract_tests::immediate_file(&suite, Path::new(path)));
    reject(
        !suite
            .join(crate::contract_tests::ENTRY)
            .to_str()
            .is_some_and(|entry| files.contains_key(entry)),
        "the publishing branch does not contain the contract suite entry",
    )?;
    let mut material = Vec::new();
    material.extend_from_slice(&(files.len() as u64).to_be_bytes());
    let mut budget = ScopeHashBudget::default();
    tree::visit(context, &files, |path, _, bytes| {
        let name = path
            .rsplit('/')
            .next()
            .ok_or_else(|| fail("missing contract fixture name"))?;
        reject(
            bytes.len() as u64 > MAX_SCOPE_FILE_BYTES,
            "committed contract fixture exceeds the file limit",
        )?;
        budget.charge_entry(Path::new(path), name.len())?;
        budget.charge(Path::new(path), bytes.len())?;
        append_scope_child(&mut material, name, &scope_file_digest(bytes));
        Ok(())
    })?;
    budget.charge(&suite, material.len())?;
    Ok(scoped_digest(b"directory", &material))
}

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
        fixture_task: Option<&str>,
        verify: impl FnOnce(TaskSource<'_>) -> Result<Vec<ReplayVerification>>,
    ) -> Result<()> {
        self.lock()?;
        let plan = self.plan_replay(required_paths, fixture_task)?;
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
        let candidate = self;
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
                reconciliation: None,
                ..old.clone()
            },
            &old,
        )
    }

    pub(super) fn plan_replay(
        &self,
        required_paths: &BTreeSet<String>,
        fixture_task: Option<&str>,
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
        require_reconciliation(
            current != record.binding,
            "approved policy or target changed",
        )?;
        reject(new_base == current.base, "replay requires a target advance")?;
        require_reconciliation(
            path_metadata(&checkout_path(&self.slot, self.generation, &new_base))?.is_some(),
            "an unused replay candidate already exists",
        )?;
        verify_descent(self.context, &current.base, &new_base).map_err(|error| {
            KvistError::DetachedShelfNeedsReconciliation {
                reason: format!("cannot prove the same target advanced: {error}"),
            }
        })?;
        let parked_tree = self.saved_tree(&record)?;
        let base = tree::entries(self.context, &current.base)?;
        let parked = tree::entries(self.context, &parked_tree)?;
        let target = tree::entries(self.context, &new_base)?;
        self.check_projection(registration, &current.base, &base, &parked)?;
        let held_contract = self.held_contract(&record)?;
        let replace_failed_suite = fixture_task.is_some() && fixture_task == held_contract;
        if replace_failed_suite {
            require_reconciliation(
                record
                    .completed
                    .values()
                    .any(|phase| phase.phase.kind == TaskKind::ContractTest),
                "a completed private phase owns the retained contract suite",
            )?;
        }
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
        let mut delta = changes(&base, &parked);
        if replace_failed_suite {
            let suite = component_contract_path(self.context)?;
            delta.retain(|(path, _)| {
                !crate::contract_tests::immediate_file(&suite, Path::new(path))
            });
        }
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
                held_contract.is_some()
                    && !replace_failed_suite
                    && self.allowed_path(TaskKind::ContractTest, path)?,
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
        // A queue file is a controlled input only for its own
        // component: `skott/TODOS.yaml` advancing must not force a
        // maerg shelf to reconcile, or independent component work
        // would serialise every parked shelf. Intent documents and
        // build inputs stay controlled wherever they appear.
        let own_queue = path == "TODOS.yaml"
            || self
                .context
                .component_dir
                .strip_prefix(&self.context.project_dir)
                .ok()
                .and_then(|relative| relative.to_str())
                .is_some_and(|component| path == format!("{component}/TODOS.yaml"));
        let controlled = path.split('/').any(|part| {
            matches!(
                part,
                "AGENTS.md"
                    | "REQUIREMENTS.md"
                    | "CONTRACT.md"
                    | "DESIGN.md"
                    | "Cargo.toml"
                    | "Cargo.lock"
                    | "build.rs"
                    | ".cargo"
                    | ".gitattributes"
                    | ".gitignore"
                    | ".gitmodules"
                    | ".kvist"
            )
        }) || (path.ends_with("TODOS.yaml") && own_queue);
        if controlled {
            return Ok(false);
        }
        // Paths outside this shelf's component belong to peer
        // components or the project root and are independent of
        // this task's inputs by construction; only paths inside
        // the component need the allowed-path check.
        let in_component = self
            .context
            .component_dir
            .strip_prefix(&self.context.project_dir)
            .ok()
            .and_then(|relative| relative.to_str())
            .is_some_and(|component| path.starts_with(&format!("{component}/")));
        Ok(!in_component
            || self.allowed_path(TaskKind::Implementation, path)?
                || self.allowed_path(TaskKind::ContractTest, path)?)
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
