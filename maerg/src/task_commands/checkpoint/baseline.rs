//! Exact index-only recovery of a previously published queue acceptance.

use super::*;
use crate::task_commands::{
    TaskLock,
    continuous::recovery::{RecoveryReport, require_no_retained_run, with_recovery_lock},
    decisions, digest, validate_inspection_context,
};

const QUEUE: &str = "TODOS.yaml";

pub(crate) fn command(component: &Path) -> String {
    format!(
        "kvist recover {} baseline",
        decisions::component_argument(component)
    )
}

pub(crate) fn recover_baseline(
    project_dir: &Path,
    component: &Path,
    approval: Option<&str>,
) -> Result<RecoveryReport> {
    let context = validate_inspection_context(project_dir, component)?;
    let command = command(&context.component_path);
    with_recovery_lock(&context, "baseline-recovery", &command, approval, |apply| {
        recover(&context, &command, apply)
    })
}

pub(in crate::task_commands) fn describe_dirty(paths: &[DirtyPath]) -> String {
    let mut list = paths
        .iter()
        .take(12)
        .map(|path| {
            let state = match (path.staged, path.worktree) {
                (true, true) => "staged and worktree",
                (true, false) => "staged",
                _ => "worktree",
            };
            format!("{} ({state})", crate::presentation::literal(&path.path))
        })
        .collect::<Vec<_>>()
        .join(", ");
    if paths.len() > 12 {
        list.push_str(&format!(", and {} more", paths.len() - 12));
    }
    list
}

fn recover(
    context: &TaskContext,
    command: &str,
    apply: Option<(&str, &TaskLock)>,
) -> Result<RecoveryReport> {
    require_no_retained_run(context)?;
    let dirty = inspect_changes(context)?;
    if dirty.is_empty() {
        return Ok(RecoveryReport::baseline_result(
            "The checkpoint baseline is clean. No index change is needed.".to_owned(),
            false,
        ));
    }
    let (head, branch) = head_branch(context)?;
    let scope = capture(context)?;
    let path = scope.repo_path(QUEUE);
    let index = entries(context, &scope, None, None)?;
    let tree = entries(context, &scope, Some(&head), None)?;
    let unsupported = || {
        fail(format!(
            "no verified stale acceptance entry to repair. Dirty checkpoint paths: {}. Review the index with `git diff --cached` and the worktree with `git diff HEAD`; preserve intended edits explicitly. Nothing was changed.",
            describe_dirty(&dirty)
        ))
    };

    if !matches!(dirty.as_slice(), [item] if item.path == path && item.staged) {
        return Err(unsupported());
    }
    match verify_tree(context, &scope, &tree) {
        Ok(()) => {}
        Err(KvistError::DirtyCheckpointScope { .. }) => return Err(unsupported()),
        Err(error) => return Err(error),
    }
    let ancestry = git_text(context, None, &["rev-list", "--parents", "-n", "1", &head])?;
    let Some(parent) = ancestry
        .strip_prefix(&format!("{head} "))
        .filter(|parent| valid_oid(parent))
    else {
        return Err(unsupported());
    };
    let changed = git(
        context,
        None,
        &[
            "diff-tree",
            "--no-commit-id",
            "--name-only",
            "--no-renames",
            "-r",
            "-z",
            parent,
            &head,
        ],
        &[],
        MAX_GIT_OUTPUT,
    )?;
    if changed.strip_suffix(&[0]) != Some(path.as_bytes()) {
        return Err(unsupported());
    }
    let subject = git_text(context, None, &["show", "-s", "--format=%s", &head])?;
    if subject
        != format!(
            "accept component document changes for {}",
            context.component_path.display()
        )
        && git_text(
            context,
            None,
            &["reflog", "show", "-1", "--format=%H %gs", &branch],
        )? != format!("{head} Kvist acceptance commit")
    {
        return Err(unsupported());
    }
    let parent_tree = entries(context, &scope, Some(parent), None)?;
    let (Some(before), Some(after)) = (parent_tree.get(QUEUE), tree.get(QUEUE)) else {
        return Err(unsupported());
    };
    let after = after.clone();
    let mut expected = tree;
    expected.insert(QUEUE.to_owned(), before.clone());
    if index != expected
        || before.mode != after.mode
        || before.oid == after.oid
        || !queue_acceptance_only(context, &scope, &head, before, &after)?
    {
        return Err(unsupported());
    }
    let canonical = context
        .project_dir
        .canonicalize()
        .map_err(|source| KvistError::Io {
            operation: "identify checkout for baseline approval",
            path: context.project_dir.clone(),
            source,
        })?;
    let identity = serde_json::to_vec(&(
        "baseline-recovery-v1",
        canonical.as_os_str().as_encoded_bytes(),
        &head,
        parent,
        &branch,
        &scope,
        before,
        &after,
    ))
    .map_err(|error| fail(format!("cannot encode baseline recovery approval: {error}")))?;
    let approval = digest(&identity);
    let shown_path = crate::presentation::literal(&path);
    let verify_queue_flags = |index: Option<&Path>| {
        let flags = git(
            context,
            index,
            &["--literal-pathspecs", "ls-files", "-v", "-z", "--", &path],
            &[],
            MAX_GIT_OUTPUT,
        )?;
        reject(
            flags != format!("H {path}\0").as_bytes(),
            "queue index entry has special flags; inspect staging manually",
        )
    };
    let verify = || {
        require_no_retained_run(context)?;
        reject(
            capture(context)? != scope || head_branch(context)? != (head.clone(), branch.clone()),
            "baseline recovery inputs changed; refresh the preview",
        )
    };
    let Some((supplied, lock)) = apply else {
        verify_queue_flags(None)?;
        verify()?;
        reject(
            entries(context, &scope, None, None)? != expected,
            "index changed; refresh the preview",
        )?;
        return Ok(RecoveryReport::preview(
            format!(
                "**Nothing has changed.** The worktree matches acceptance `{head}`, but the index still has the parent version of {shown_path}.\n\nReplace only its index entry: `{}` → `{}`. No files, commits, or other staging will change.",
                before.oid, after.oid,
            ),
            approval,
            command,
        ));
    };
    reject(
        supplied != approval,
        &format!("baseline approval is stale; rerun `{command}`"),
    )?;
    lock.revalidate()?;
    let changes = BTreeMap::from([(
        QUEUE.to_owned(),
        Change {
            before: Some(before.clone()),
            after: Some(after),
        },
    )]);
    publish_index(
        context,
        &head,
        parent,
        (&head, &branch),
        "baseline index repair",
        |index| {
            reject(
                entries(context, &scope, None, Some(index))? != expected,
                "staged paths changed after the baseline preview; nothing was applied",
            )?;
            verify_queue_flags(Some(index))?;
            write_entries(context, index, &scope, &changes)
        },
        || {
            lock.revalidate()?;
            verify()
        },
    )?;
    Ok(RecoveryReport::baseline_result(
        format!(
            "Synchronized only the index entry for {shown_path} with `HEAD`. No commit was created. Run `kvist status {}` to check readiness.",
            decisions::component_argument(&context.component_path),
        ),
        true,
    ))
}

fn queue_acceptance_only(
    context: &TaskContext,
    scope: &Snapshot,
    head: &str,
    before: &GitEntry,
    after: &GitEntry,
) -> Result<bool> {
    let read = |entry: &GitEntry| -> Result<_> {
        let bytes = git(
            context,
            None,
            &["cat-file", "blob", &entry.oid],
            &[],
            MAX_SCOPE_FILE_BYTES,
        )?;
        Ok(std::str::from_utf8(&bytes)
            .ok()
            .and_then(|text| crate::task_queue::parse(text).ok()))
    };
    let (Some(before), Some(after)) = (read(before)?, read(after)?) else {
        return Ok(false);
    };
    let accepted = after.component;
    if before.schema_version != after.schema_version
        || before.tasks != after.tasks
        || before.component == accepted
        || accepted.revalidation.state != crate::task_queue::RevalidationState::Current
        || !accepted.revalidation.causes.is_empty()
        || accepted.revalidation.stale_since.is_some()
    {
        return Ok(false);
    }
    for (name, revision) in [
        ("REQUIREMENTS.md", accepted.requirements_revision),
        ("CONTRACT.md", accepted.contract_revision),
        ("DESIGN.md", accepted.design_revision),
    ] {
        let object = format!("{head}:{}", scope.repo_path(name));
        let bytes = git(
            context,
            None,
            &["cat-file", "blob", &object],
            &[],
            MAX_SCOPE_FILE_BYTES,
        )?;
        if digest(&bytes) != revision {
            return Ok(false);
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A legacy acceptance commit whose queue index entry was never
    /// re-published, together with one unrelated staged change.
    struct Accepted {
        directory: tempfile::TempDir,
        context: TaskContext,
        head: String,
        branch: String,
        stale: GitEntry,
        current: GitEntry,
    }

    impl Accepted {
        fn new() -> Self {
            let directory = tempfile::tempdir().unwrap();
            let root = directory.path();
            crate::init::initialize(root).unwrap();
            let context = TaskContext {
                project_dir: root.to_owned(),
                component_dir: root.join("src"),
                component_path: PathBuf::from("."),
            };
            fs::create_dir_all(root.join("src/src")).unwrap();
            fs::write(root.join("src/src/main.rs"), b"before\n").unwrap();
            fs::write(root.join("unrelated"), b"original\n").unwrap();
            let queue_path = root.join("src/TODOS.yaml");
            let mut queue =
                crate::task_queue::parse(&fs::read_to_string(&queue_path).unwrap()).unwrap();
            queue.component.requirements_revision = digest(b"obsolete requirements");
            fs::write(&queue_path, crate::task_queue::serialize(&queue).unwrap()).unwrap();
            let git = |args: &[&str]| {
                let output = std::process::Command::new("git")
                    .args(args)
                    .current_dir(root)
                    .output()
                    .unwrap();
                assert!(output.status.success(), "{args:?}: {output:?}");
                String::from_utf8(output.stdout).unwrap().trim().to_owned()
            };
            git(&["init", "-q"]);
            git(&["config", "user.name", "Baseline Test"]);
            git(&["config", "user.email", "baseline@example.invalid"]);
            git(&["config", "commit.gpgsign", "false"]);
            git(&["add", "."]);
            git(&["commit", "-qm", "initial"]);
            // An unrelated change is already staged before the acceptance, so a
            // successful repair must still preserve it.
            fs::write(root.join("unrelated"), b"staged\n").unwrap();
            git(&["add", "unrelated"]);
            crate::task_commands::accept(
                root,
                &context.component_path,
                false,
                None,
                None,
                Some("isolated baseline fixture"),
                false,
            )
            .unwrap();
            git(&[
                "commit",
                "-qm",
                &format!(
                    "accept component document changes for {}",
                    context.component_path.display()
                ),
                "--",
                "src/TODOS.yaml",
            ]);
            let head = git(&["rev-parse", "HEAD"]);
            let branch = git(&["symbolic-ref", "-q", "HEAD"]);
            let parent = git(&["rev-list", "--parents", "-n", "1", "HEAD"])
                .strip_prefix(&format!("{head} "))
                .unwrap()
                .to_owned();
            let scope = capture(&context).unwrap();
            let tree = entries(&context, &scope, Some(&head), None).unwrap();
            let current = tree.get(QUEUE).cloned().unwrap();
            let stale = entries(&context, &scope, Some(&parent), None)
                .unwrap()
                .get(QUEUE)
                .cloned()
                .unwrap();
            // Reproduce the mismatch: the acceptance committed a new queue but
            // the scoped index entry still holds the parent version.
            git(&[
                "update-index",
                "--cacheinfo",
                &format!("{:o},{},src/TODOS.yaml", stale.mode, stale.oid),
            ]);
            Self {
                directory,
                context,
                head,
                branch,
                stale,
                current,
            }
        }

        fn command(&self) -> String {
            command(&self.context.component_path)
        }

        fn run(&self, approval: Option<&str>) -> Result<RecoveryReport> {
            let command = self.command();
            with_recovery_lock(
                &self.context,
                "baseline-recovery",
                &command,
                approval,
                |apply| recover(&self.context, &command, apply),
            )
        }

        fn staged_oid(&self, path: &str) -> String {
            let output = std::process::Command::new("git")
                .args(["ls-files", "-s", "--", path])
                .current_dir(self.directory.path())
                .output()
                .unwrap();
            assert!(output.status.success(), "read the index for {path}");
            String::from_utf8(output.stdout)
                .unwrap()
                .split_whitespace()
                .nth(1)
                .expect("index object ID")
                .to_owned()
        }

        fn rev(&self, revision: &str) -> String {
            let output = std::process::Command::new("git")
                .args(["rev-parse", revision])
                .current_dir(self.directory.path())
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
            String::from_utf8(output.stdout).unwrap().trim().to_owned()
        }
    }

    /// A verified stale queue entry is repaired by its exact approval alone: no
    /// commit, no ref movement, and unrelated staging stays exactly as it was.
    #[test]
    fn baseline_repair_replaces_only_the_verified_stale_index_entry() {
        let fixture = Accepted::new();
        let unrelated = fixture.staged_oid("unrelated");
        let preview = fixture.run(None).unwrap();
        assert!(preview.message.contains(&fixture.stale.oid));
        assert!(preview.message.contains(&fixture.current.oid));
        let approval = preview.approval.clone().unwrap();
        assert_eq!(
            fixture.staged_oid("src/TODOS.yaml"),
            fixture.stale.oid,
            "a preview changes nothing"
        );

        fixture.run(Some(&approval)).unwrap();
        assert_eq!(fixture.staged_oid("src/TODOS.yaml"), fixture.current.oid);
        assert_eq!(fixture.staged_oid("unrelated"), unrelated);
        assert_eq!(fixture.rev("HEAD"), fixture.head, "no commit was created");
        assert_eq!(fixture.rev(&fixture.branch), fixture.head);
        assert_eq!(
            fs::read_to_string(fixture.context.project_dir.join("unrelated")).unwrap(),
            "staged\n",
            "the unrelated staged change is preserved"
        );
        // A repaired baseline is clean and needs no approval.
        let repeat = fixture.run(None).unwrap();
        assert!(repeat.message.contains("clean"));
        assert!(repeat.approval.is_none());
    }

    /// An approval that is not the exact previewed digest is refused without
    /// touching the index.
    #[test]
    fn baseline_repair_refuses_a_stale_approval() {
        let fixture = Accepted::new();
        let stale = format!("sha256:{}", "0".repeat(64));
        let Err(error) = fixture.run(Some(&stale)) else {
            panic!("stale approval was applied");
        };
        let error = error.to_string();
        assert!(error.contains("baseline approval is stale"), "{error}");
        assert_eq!(fixture.staged_oid("src/TODOS.yaml"), fixture.stale.oid);
        assert_eq!(fixture.rev("HEAD"), fixture.head);
    }

    /// Unknown worktree changes are left untouched even when the caller supplies
    /// an approval token.
    #[test]
    fn baseline_repair_leaves_unknown_changes_untouched() {
        let fixture = Accepted::new();
        fs::write(
            fixture.context.component_dir.join("src/main.rs"),
            "edited\n",
        )
        .unwrap();
        let Err(error) = fixture.run(Some(&format!("sha256:{}", "1".repeat(64)))) else {
            panic!("unknown changes were repaired");
        };
        let error = error.to_string();
        assert!(
            error.contains("no verified stale acceptance entry to repair"),
            "{error}"
        );
        assert!(error.contains("src/main.rs"), "{error}");
        assert_eq!(fixture.staged_oid("src/TODOS.yaml"), fixture.stale.oid);
        assert_eq!(fixture.rev("HEAD"), fixture.head);
        assert_eq!(
            fs::read_to_string(fixture.context.component_dir.join("src/main.rs")).unwrap(),
            "edited\n"
        );
    }

    fn dirty(path: &str, staged: bool, worktree: bool) -> DirtyPath {
        DirtyPath {
            path: path.to_owned(),
            staged,
            worktree,
        }
    }

    #[test]
    fn describe_dirty_names_staged_worktree_and_unchanged_states() {
        assert_eq!(
            describe_dirty(&[dirty("TODOS.yaml", true, false)]),
            "TODOS.yaml (staged)"
        );
        assert_eq!(
            describe_dirty(&[dirty("src/main.rs", false, true)]),
            "src/main.rs (worktree)"
        );
        assert_eq!(
            describe_dirty(&[dirty("src/main.rs", true, true)]),
            "src/main.rs (staged and worktree)"
        );
    }

    #[test]
    fn describe_dirty_lists_paths_in_order() {
        assert_eq!(
            describe_dirty(&[
                dirty("TODOS.yaml", true, false),
                dirty("src/main.rs", false, true),
            ]),
            "TODOS.yaml (staged), src/main.rs (worktree)"
        );
    }

    #[test]
    fn describe_dirty_truncates_beyond_twelve_paths() {
        let paths: Vec<DirtyPath> = (0..15)
            .map(|index| {
                let staged = index % 2 == 0;
                // Even indices are staged-only and odd indices worktree-only,
                // so the rendered state distinguishes the two cleanly.
                dirty(&format!("src/file{index:02}.rs"), staged, !staged)
            })
            .collect();
        let list = describe_dirty(&paths);
        assert!(list.starts_with("src/file00.rs (staged), "));
        assert!(list.contains("src/file11.rs (worktree)"));
        assert!(list.ends_with(", and 3 more"));
        assert!(!list.contains("src/file12.rs"));
    }
}
