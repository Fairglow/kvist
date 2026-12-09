use crate::task_commands::continuous::{definition_digest, item_groups};
use crate::task_queue::{Task, TaskKind, TaskQueue, TaskStatus};

use super::*;

impl Store<'_> {
    pub(super) fn queue_path(&self) -> String {
        Snapshot {
            component: self.binding.component.clone(),
            entries: BTreeMap::new(),
        }
        .repo_path("TODOS.yaml")
    }

    pub(super) fn committed_queue(&self, inventory: &tree::Tree) -> Result<TaskQueue> {
        let entry = inventory
            .get(&self.queue_path())
            .filter(|entry| entry.size <= MAX_SCOPE_FILE_BYTES)
            .ok_or_else(|| fail("a bounded task queue must be committed to use shelves"))?;
        let bytes = git(
            self.context,
            None,
            &["cat-file", "blob", &entry.oid],
            &[],
            MAX_SCOPE_FILE_BYTES,
        )?;
        parse_queue(&bytes)
    }

    pub(super) fn independent_queue_advance(
        &self,
        before: &tree::Tree,
        after: &tree::Tree,
        prior_definition: &str,
        held_contract: Option<&str>,
    ) -> Result<bool> {
        let path = self.queue_path();
        if before.get(&path).map(|entry| entry.mode) != after.get(&path).map(|entry| entry.mode) {
            return Ok(false);
        }
        let before = self.committed_queue(before)?;
        let mut after = self.committed_queue(after)?;
        if after.component.revalidation.state == before.component.revalidation.state
            && after.component.revalidation.causes == before.component.revalidation.causes
            && after.component.revalidation.stale_since == before.component.revalidation.stale_since
        {
            after.component.revalidation.checked_at =
                before.component.revalidation.checked_at.clone();
        }
        if before.schema_version != after.schema_version
            || before.component != after.component
            || before.tasks.len() > after.tasks.len()
            || definition_digest(&before)? != prior_definition
            || definition_digest(&after)? != self.binding.definition
        {
            return Ok(false);
        }
        let prior_groups = item_groups(&before.tasks)?;
        let active = prior_groups
            .get(&self.binding.item)
            .ok_or_else(|| fail("active delivery task is missing from the committed queue"))?;
        let groups = item_groups(&after.tasks)?;
        let appended = after.tasks.split_off(before.tasks.len());
        if definition_digest(&after)? != prior_definition
            || prior_groups
                .iter()
                .any(|(item, phases)| groups.get(item) != Some(phases))
        {
            return Ok(false);
        }
        if !appended.is_empty()
            && !held_contract
                .and_then(|id| {
                    before.tasks.iter().find(|task| {
                        task.id == id
                            && task.kind == TaskKind::ContractTest
                            && active.contains(&task.id)
                    })
                })
                .is_some_and(|held| {
                    appended.iter().any(|task| {
                        task.kind == TaskKind::Implementation
                            && task
                                .requirements
                                .iter()
                                .any(|clause| held.requirements.contains(clause))
                    })
                })
        {
            return Ok(false);
        }
        let tasks = after
            .tasks
            .iter()
            .chain(&appended)
            .map(|task| (task.id.as_str(), task))
            .collect::<BTreeMap<_, _>>();
        let mut changed = before
            .tasks
            .iter()
            .zip(&after.tasks)
            .filter(|(old, new)| old != new);
        let is_independently_completed = |task: &Task| {
            task.status == TaskStatus::Completed
                && !active.contains(&task.id)
                && !depends_on(&tasks, task, active)
                && !active.iter().any(|id| {
                    tasks.get(id.as_str()).is_some_and(|phase| {
                        depends_on(&tasks, phase, std::slice::from_ref(&task.id))
                    })
                })
                && groups.values().any(|ids| {
                    ids.contains(&task.id)
                        && ids.iter().all(|id| {
                            tasks
                                .get(id.as_str())
                                .is_some_and(|member| member.status == TaskStatus::Completed)
                        })
                })
        };
        Ok(changed.all(|(old, new)| {
            old.status != TaskStatus::Completed && is_independently_completed(new)
        }) && appended.iter().all(is_independently_completed))
    }

    pub(super) fn publication_queue(
        &self,
        base: &tree::Tree,
        live_before: &[u8],
        live: &[u8],
    ) -> Result<Vec<u8>> {
        let mut committed = self.committed_queue(base)?;
        let live = parse_queue(live)?;
        let live_before = parse_queue(live_before)?;
        compatible_queue(&committed, &live, &self.binding.definition)?;
        compatible_queue(&live_before, &live, &self.binding.definition)?;
        let owners = item_groups(&live.tasks)?
            .remove(&self.binding.item)
            .ok_or_else(|| fail("live queue does not contain the delivery task"))?;
        for ((old, previously_live), new) in committed
            .tasks
            .iter_mut()
            .zip(&live_before.tasks)
            .zip(&live.tasks)
        {
            if owners.contains(&new.id) {
                if old.status == TaskStatus::Completed || old.acceptance_id.is_some() {
                    reject(
                        old != new,
                        "publication cannot change an already published phase",
                    )?;
                    continue;
                }
                reject(
                    new.status != TaskStatus::Completed || new.acceptance_id.is_some(),
                    "the selected delivery task has not passed all phases as unaccepted work",
                )?;
                *old = new.clone();
            } else {
                reject(
                    previously_live != new,
                    "publication cannot change another delivery task's queue state",
                )?;
            }
        }
        crate::task_queue::serialize(&committed)
            .map(String::into_bytes)
            .map_err(|error| {
                fail(format!(
                    "cannot encode the published delivery queue: {error}"
                ))
            })
    }
}

pub(super) fn parse_queue(bytes: &[u8]) -> Result<TaskQueue> {
    let text = std::str::from_utf8(bytes).map_err(|_| fail("task queue must be UTF-8"))?;
    crate::task_queue::parse(text)
        .map_err(|error| fail(format!("invalid task queue for shelves: {error}")))
}

pub(super) fn compatible_queue(
    before: &TaskQueue,
    after: &TaskQueue,
    definition: &str,
) -> Result<()> {
    reject(
        before.schema_version != after.schema_version
            || before.component != after.component
            || definition_digest(before)? != definition
            || definition_digest(after)? != definition,
        "shelf needs reconciliation: task definitions or component revisions changed",
    )
}

pub(super) fn depends_on(tasks: &BTreeMap<&str, &Task>, from: &Task, active: &[String]) -> bool {
    let mut dependencies = from
        .depends_on
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>();
    let mut seen = BTreeSet::new();
    while let Some(id) = dependencies.pop() {
        if active.iter().any(|active| active == id) {
            return true;
        }
        if seen.insert(id)
            && let Some(task) = tasks.get(id)
        {
            dependencies.extend(task.depends_on.iter().map(String::as_str));
        }
    }
    false
}
