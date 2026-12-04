use super::*;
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
    pub(super) fn replay(
        &self,
        required_paths: &BTreeSet<String>,
        verify: impl FnOnce(TaskSource<'_>) -> Result<()>,
    ) -> Result<()> {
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
        let archived = self.slot.join(format!("receipt-{}.json", old.binding.base));
        write_new_file_atomically(&archived, &self.authenticated_receipt(&old)?)?;
        sync_directory(&self.slot)?;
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
        verify(TaskSource {
            project_dir: &projected.project_dir,
            component_dir: &projected.component_dir,
        })?;
        self.require_anchor()?;
        self.check_projection(&registration, &plan.new_base, &base, &plan.inventory)?;
        saved.tree = tree;
        self.write(
            &Record {
                version: VERSION,
                binding: self.binding.clone(),
                state: State::Parked { registration },
                saved: Some(saved),
            },
            Some(&replaying),
        )
    }

    pub(super) fn plan_replay(&self, required_paths: &BTreeSet<String>) -> Result<ReplayPlan> {
        self.lock.revalidate()?;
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
        let mut current = self.binding.clone();
        let new_base = std::mem::replace(&mut current.base, record.binding.base.clone());
        reject(
            current != record.binding,
            "shelf needs reconciliation: approved definition, policy or target changed",
        )?;
        reject(new_base == current.base, "replay requires a target advance")?;
        verify_descent(self.context, &current.base, &new_base)?;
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
            reject(
                overlaps(path, &owned),
                &format!("shelf needs reconciliation: target overlaps a shelved path at {path:?}"),
            )?;
            reject(
                overlaps(path, &required)
                    || (!self.is_disjoint_source_input(path)?
                        && !self.independent_queue_advance(path, &base, &target)?),
                &format!(
                    "shelf needs reconciliation: target changed a controlled input at {path:?}"
                ),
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
        self.lock.revalidate()?;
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
