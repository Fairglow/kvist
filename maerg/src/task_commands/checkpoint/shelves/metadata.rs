use crate::config::ProjectConfig;
use crate::task_commands::{continuous::definition_digest, read_queue_snapshot};
use crate::task_queue::{RevalidationState, TaskQueue};

use super::*;

pub(super) struct Checkpoint {
    path: String,
    contents: String,
}

impl Store<'_> {
    pub(super) fn metadata_checkpoint(
        &self,
        config: &ProjectConfig,
        live: &TaskQueue,
    ) -> Result<Option<Checkpoint>> {
        self.require_anchor()?;
        let inventory = tree::entries(self.context, &self.binding.base)?;
        let mut committed = self.committed_queue(&inventory)?;
        if committed.component == live.component {
            return Ok(None);
        }
        committed.component = live.component.clone();
        if committed.schema_version != live.schema_version
            || definition_digest(&committed)? != self.binding.definition
        {
            return Ok(None);
        }
        let state = &live.component;
        if state.revalidation.state != RevalidationState::Current
            || state.revalidation.stale_since.is_some()
            || !state.revalidation.causes.is_empty()
        {
            return Ok(None);
        }
        self.require_controlled_inputs(config, live, &inventory)?;
        let path = self.queue_path();
        let dir = Path::new(&path).parent().unwrap_or(Path::new(""));
        let mut revisions = vec![
            (dir.join("REQUIREMENTS.md"), &state.requirements_revision),
            (dir.join("CONTRACT.md"), &state.contract_revision),
            (dir.join("DESIGN.md"), &state.design_revision),
        ];
        let actual_parent = crate::discovery::find_parent_component(
            &self.binding.project.join(&config.component_root),
            &self.context.component_path,
        )?;
        match (&state.parent_contract, actual_parent) {
            (Some(parent), Some((directory, relative))) => {
                if parent.path
                    != crate::project_state::relative_parent_contract_path(
                        &self.context.component_path,
                        &relative,
                    )
                {
                    return Ok(None);
                }
                let directory = directory
                    .strip_prefix(&self.binding.project)
                    .map_err(|_| fail("parent contract is outside the project"))?;
                revisions.push((directory.join("CONTRACT.md"), &parent.revision));
            }
            (None, None) => {}
            _ => return Ok(None),
        }
        for (file, revision) in revisions {
            let file = file
                .to_str()
                .ok_or_else(|| fail("controlled input path must be UTF-8"))?;
            let (_, bytes) = tree::image(&self.binding.project, file, MAX_SCOPE_FILE_BYTES)?;
            if digest(&bytes) != *revision {
                return Ok(None);
            }
        }
        let entry = inventory
            .get(&path)
            .ok_or_else(|| fail("queue is not committed"))?;
        let flags = git(
            self.context,
            None,
            &["--literal-pathspecs", "ls-files", "-v", "-z", "--", &path],
            &[],
            MAX_GIT_OUTPUT,
        )?;
        let staged = git(
            self.context,
            None,
            &[
                "--literal-pathspecs",
                "diff-index",
                "--cached",
                "--name-only",
                "-z",
                &self.binding.base,
                "--",
                &path,
            ],
            &[],
            MAX_GIT_OUTPUT,
        )?;
        let (queue_state, _) = tree::image(&self.binding.project, &path, MAX_SCOPE_FILE_BYTES)?;
        reject(
            entry.mode != 0o100644
                || queue_state.mode != entry.mode
                || flags != format!("H {path}\0").as_bytes()
                || !staged.is_empty(),
            "accepted queue metadata cannot be checkpointed over staging, a mode change, or special index flags on TODOS.yaml",
        )?;
        let contents = crate::task_queue::serialize(&committed)
            .map_err(|error| fail(format!("cannot encode accepted queue metadata: {error}")))?;
        Ok(Some(Checkpoint { path, contents }))
    }

    pub(super) fn publish_metadata(
        &self,
        checkpoint: Checkpoint,
        live: &TaskQueue,
    ) -> Result<String> {
        let lock = self.lock()?;
        let (_, before) = read_queue_snapshot(&self.context.component_dir)?;
        let revalidate = || {
            lock.revalidate()?;
            let config = self.require_current_policy()?;
            let (current, digest) = read_queue_snapshot(&self.context.component_dir)?;
            reject(
                &current != live
                    || digest != before
                    || self
                        .metadata_checkpoint(&config, &current)?
                        .is_none_or(|actual| {
                            actual.path != checkpoint.path || actual.contents != checkpoint.contents
                        }),
                "accepted queue metadata changed during checkpointing",
            )
        };
        revalidate()?;
        let context = self.context;
        let index = isolated_index(parent_dir(&index_path(context)?)?)?;
        let run =
            |args: &[&str], input: &[u8]| git(context, Some(&index), args, input, MAX_GIT_OUTPUT);
        let head = &self.binding.base;
        run(&["read-tree", head], &[])?;
        let blob = text(run(
            &["hash-object", "-w", "--no-filters", "--stdin"],
            checkpoint.contents.as_bytes(),
        )?)?;
        reject(!valid_oid(&blob), "Git returned an invalid queue blob ID")?;
        run(
            &["update-index", "-z", "--index-info"],
            format!("100644 {blob}\t{}\0", checkpoint.path).as_bytes(),
        )?;
        let tree = text(run(&["write-tree"], &[])?)?;
        reject(
            !valid_oid(&tree),
            "Git returned an invalid queue checkpoint tree ID",
        )?;
        let mut args = vec!["commit-tree", &tree, "-p", head];
        if signing_policy(context)? {
            args.push("-S");
        }
        let message = format!(
            "Checkpoint accepted queue metadata for {}\n\n{COAUTHOR}\n",
            self.binding.component
        );
        let commit = text(run(&args, message.as_bytes())?)?;
        publish_accepted_index(
            context,
            &commit,
            head,
            &self.binding.branch,
            &[(&checkpoint.path, Some(&blob))],
            revalidate,
        )?;
        Ok(commit)
    }
}
