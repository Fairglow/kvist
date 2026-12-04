use crate::task_commands::continuous::{definition_digest, item_groups};
use crate::task_queue::{Task, TaskQueue, TaskStatus};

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
        path: &str,
        before: &tree::Tree,
        after: &tree::Tree,
    ) -> Result<bool> {
        if path != self.queue_path() {
            return Ok(false);
        }
        let before = self.committed_queue(before)?;
        let after = self.committed_queue(after)?;
        let active = item_groups(&before.tasks)?
            .remove(&self.binding.item)
            .ok_or_else(|| fail("active delivery task is missing from the committed queue"))?;
        compatible_queue(&before, &after, &self.binding.definition)?;
        let changed = before
            .tasks
            .iter()
            .zip(&after.tasks)
            .filter(|(old, new)| old != new)
            .map(|(_, new)| new)
            .collect::<Vec<_>>();
        let groups = item_groups(&after.tasks)?;
        let tasks = after
            .tasks
            .iter()
            .map(|task| (task.id.as_str(), task))
            .collect::<BTreeMap<_, _>>();
        Ok(changed.iter().all(|task| {
            task.status == TaskStatus::Completed
                && !active.contains(&task.id)
                && !depends_on(&tasks, task, &active)
                && groups.values().any(|ids| {
                    ids.contains(&task.id)
                        && ids.iter().all(|id| {
                            tasks
                                .get(id.as_str())
                                .is_some_and(|member| member.status == TaskStatus::Completed)
                        })
                })
        }))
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

fn parse_queue(bytes: &[u8]) -> Result<TaskQueue> {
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
