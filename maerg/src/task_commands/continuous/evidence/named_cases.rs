use syn::spanned::Spanned;

use super::*;

impl Scope {
    #[allow(clippy::too_many_arguments)]
    pub(in crate::task_commands::continuous) fn refresh_named_cases(
        &mut self,
        context: &TaskContext,
        source: TaskSource<'_>,
        config: &crate::config::ProjectConfig,
        task: &Task,
        options: &ReviewOptions<'_>,
        snapshot: (&str, &Value),
        (log, cancellation): (&Path, &sav::CancellationToken),
    ) -> Result<()> {
        let (source_digest, scopes) = snapshot;
        let queue = read_queue(&context.component_dir)?;
        let prerequisites = contract_prerequisites(&queue, task)?;
        if prerequisites.is_empty() {
            return Ok(());
        }
        let redactions = evidence_redactions(config);
        let (suite, target) =
            crate::contract_tests::attributed_target(source.project_dir, source.component_dir)
                .map_err(|error| {
                    hold(format!(
                        "make the registered public-contract suite available: {error}"
                    ))
                })?;
        let names = prerequisites
            .iter()
            .flat_map(|prior| prior.regression_tests.iter().cloned())
            .collect::<BTreeSet<_>>();
        let mut cases = Cases {
            project: source.project_dir,
            suite: &suite,
            names: &names,
            found: BTreeMap::new(),
            budget: ScopeHashBudget::default(),
        };
        cases
            .module(&suite.join("contract.rs"), "", 0)
            .map_err(|error| {
                hold(format!(
                    "could not read the named public-contract cases: {error}"
                ))
            })?;
        for name in &names {
            if !cases.found.contains_key(name) {
                // Distinguish "never written" from "written but parked
                // in a detached shelf": a completed write-tests phase
                // may hold its suite in a shelf worktree, and the
                // remedy is delivery, not re-authoring. The scan is
                // bounded (a few shelves, a few entries each) and
                // read-only; it never admits shelf content as evidence.
                if let Some(shelf) = parked_case_location(source.project_dir, name) {
                    return Err(hold(format!(
                        "complete Rust case `{name}` exists only in detached shelf worktree `{}` and is not in the registered external suite; deliver the parked suite (recover the task and rerun its write-tests phase, or publish the shelf) before this review can proceed",
                        shelf.display()
                    )));
                }
                return Err(hold(format!(
                    "no complete Rust case `{name}` was found in the registered external suite; restore the named case and retry"
                )));
            }
        }
        let require_snapshot = || {
            require_current_verification_scopes(source, scopes).map_err(|error| {
                hold(format!(
                    "review inputs changed; retry against stable verification inputs: {error}"
                ))
            })
        };
        require_snapshot()?;
        let mut logs = BTreeMap::new();
        let mut missing = Vec::new();
        for prior in &prerequisites {
            let replay = options
                .reverified
                .iter()
                .find(|entry| entry.task_id == prior.id && &entry.source_scopes == scopes);
            if let Some((fresh, log)) =
                replay.and_then(|entry| entry.named_contract_log.as_ref().map(|log| (entry, log)))
                && verification_log::is_retained(context, log)?
            {
                logs.insert(prior.id.as_str(), (fresh.command.clone(), log.clone()));
            } else {
                missing.push(*prior);
            }
        }
        if let Some(first) = missing.first() {
            let mut combined = (*first).clone();
            combined.regression_tests = missing
                .iter()
                .flat_map(|prior| prior.regression_tests.iter().cloned())
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
            blad::diagnostic!(
                "Refreshing current public-contract evidence: {} case(s) for `{}`.",
                combined.regression_tests.len(),
                task.public_id()
            );
            let result = verify_task_controlled(
                &context.component_path,
                &combined,
                &context.project_dir,
                config,
                options.probe,
                options.policy_identity,
                &mut crate::sandbox::CargoParallelism::Normal,
                Some(cancellation),
                options.mode,
                false,
                true,
                require_snapshot,
            );
            if verification_interrupted(&result) || sav::take_interrupted() {
                return Err(KvistError::ReviewCancelled {
                    log: log.to_path_buf(),
                });
            }
            let result = result?;
            require_green(config, &result).map_err(|error| hold(format!(
                "current public-contract verification for `{}` did not pass; fix the cause and retry: {error}",
                task.public_id()
            )))?;
            require_snapshot()?;
            let log = verification_log::retain_named_contract(context, &task.id, &result)?;
            for prior in missing {
                logs.insert(prior.id.as_str(), (result.command.clone(), log.clone()));
            }
        }
        let mut budget = ReviewEvidence::new(BTreeMap::new());
        let mut recorded = BTreeSet::new();
        for prior in prerequisites {
            let (command, verification_log) = logs
                .get(prior.id.as_str())
                .ok_or_else(|| hold(format!("no current verifier receipt for `{}`", prior.id)))?;
            for name in &prior.regression_tests {
                if !recorded.insert(name) {
                    continue;
                }
                let case = cases.found.get(name).ok_or_else(|| {
                    hold(format!("no complete external assertion body for `{name}`"))
                })?;
                let evidence = serde_json::json!({
                    "case": name,
                    "task_id": prior.id,
                    "path": case.path,
                    "start_line": case.start_line,
                    "assertions": crate::presentation::redact(&case.code, &redactions),
                    "result": "passed",
                    "command": redact_bounded(command.clone(), &redactions, 1024),
                    "cargo": &target,
                    "verified_snapshot": source_digest,
                    "verification_input_scopes": scopes,
                    "verification_log": verification_log,
                });
                if !budget.add_if_fits("named_contract_verification", evidence.clone()) {
                    return Err(hold(
                        "complete named public-contract cases exceed the review evidence budget; narrow the named test scope and retry",
                    ));
                }
                self.named_cases.push(evidence);
            }
        }
        require_snapshot()
    }
}

fn hold(reason: impl Into<String>) -> KvistError {
    KvistError::ReviewVerificationHold {
        reason: reason.into(),
    }
}

/// Bounded, read-only search of detached-shelf worktrees for a
/// `#[test] fn <name>` definition, returning the first worktree
/// directory that contains it. Shelf storage lives under
/// `<project>/.kvist/task-shelves/<shelf-id>/<entry>/worktree-*`;
/// the scan visits at most 8 shelf ids, 8 entries per shelf, 8
/// `tests/**` files per worktree, and 64 KiB per file, and skips
/// symlinks. It only *reports* where the case is parked — shelf
/// content is never treated as current-suite evidence.
fn parked_case_location(project_dir: &Path, name: &str) -> Option<PathBuf> {
    let root = project_dir.join(crate::config::TASK_SHELF_DIRECTORY);
    let needle = format!("fn {name}(");
    let mut shelves = Vec::new();
    for entry in std::fs::read_dir(&root).ok()?.take(8) {
        let entry = entry.ok()?;
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            shelves.push(entry.path());
        }
    }
    for shelf in shelves {
        for entry in std::fs::read_dir(&shelf).ok()?.take(8) {
            let Ok(entry) = entry else { continue };
            if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                continue;
            }
            for worktree in std::fs::read_dir(entry.path()).ok()?.take(8) {
                let Ok(worktree) = worktree else { continue };
                if !worktree
                    .file_name()
                    .to_string_lossy()
                    .starts_with("worktree-")
                {
                    continue;
                }
                let worktree = worktree.path();
                // Never follow a symlinked worktree root: the scan
                // reports shelf storage only, not arbitrary host files.
                if std::fs::symlink_metadata(&worktree)
                    .is_ok_and(|metadata| metadata.file_type().is_symlink())
                {
                    continue;
                }
                for candidate in shelf_test_files(&worktree).into_iter().take(8) {
                    let Ok(text) = crate::file_io::read_text_bounded(&candidate, 64 * 1024) else {
                        continue;
                    };
                    if text.contains(&needle) {
                        return Some(worktree);
                    }
                }
            }
        }
    }
    None
}

/// `tests/**/*.rs` files under a shelf worktree, bounded
/// to depth 4 and 32 entries, skipping symlinks and dot-directories.
fn shelf_test_files(worktree: &Path) -> Vec<PathBuf> {
    fn walk(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
        if depth > 4 || out.len() >= 32 {
            return;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let name = entry.file_name();
            if name.to_string_lossy().starts_with('.') {
                continue;
            }
            if kind.is_symlink() {
                continue;
            }
            let path = entry.path();
            if kind.is_dir() {
                walk(&path, depth + 1, out);
            } else if kind.is_file() && path.extension().is_some_and(|ext| ext == "rs") {
                out.push(path);
            }
            if out.len() >= 32 {
                return;
            }
        }
    }
    let mut out = Vec::new();
    walk(&worktree.join("tests"), 0, &mut out);
    out
}

fn contract_prerequisites<'a>(queue: &'a TaskQueue, review: &Task) -> Result<Vec<&'a Task>> {
    let mut pending = VecDeque::from_iter(review.depends_on.iter().map(String::as_str));
    let mut visited = BTreeSet::new();
    let mut cases = Vec::new();
    while let Some(id) = pending.pop_front() {
        if !visited.insert(id) {
            continue;
        }
        if visited.len() > 32 {
            return Err(hold(
                "the prerequisite closure exceeds the review evidence bound; narrow the review scope",
            ));
        }
        let prior = task_by_id(&queue.tasks, id)
            .ok_or_else(|| review_evidence_error(format!("missing review prerequisite `{id}`")))?;
        if prior.status != TaskStatus::Completed
            || (review.item.is_some() && prior.item != review.item)
        {
            continue;
        }
        if prior.kind == TaskKind::ContractTest {
            if prior.regression_tests.is_empty() {
                return Err(hold(format!(
                    "public-contract prerequisite `{id}` names no exact cases; record the required cases before retrying"
                )));
            }
            cases.push(prior);
        } else if prior.kind.is_review() {
            pending.extend(prior.depends_on.iter().map(String::as_str));
        }
    }
    let direct: BTreeSet<_> = cases.iter().map(|task| task.id.as_str()).collect();
    let unfinished_items: BTreeSet<_> = queue
        .tasks
        .iter()
        .filter(|task| task.status != TaskStatus::Completed)
        .filter_map(|task| task.item.as_deref())
        .collect();
    cases.extend(queue.tasks.iter().filter(|prior| {
        prior.kind == TaskKind::ContractTest
            && prior.status == TaskStatus::Completed
            && !prior.regression_tests.is_empty()
            && !direct.contains(prior.id.as_str())
            && prior
                .item
                .as_deref()
                .is_none_or(|item| !unfinished_items.contains(item))
            && prior
                .requirements
                .iter()
                .any(|locator| review.requirements.contains(locator))
    }));
    Ok(cases)
}

struct Case {
    path: String,
    start_line: usize,
    code: String,
}

struct Cases<'a> {
    project: &'a Path,
    suite: &'a Path,
    names: &'a BTreeSet<String>,
    found: BTreeMap<String, Case>,
    budget: ScopeHashBudget,
}

impl Cases<'_> {
    fn module(&mut self, path: &Path, prefix: &str, depth: usize) -> Result<()> {
        if depth > MAX_SCOPE_DEPTH {
            return Err(hold(
                "public-contract module nesting exceeds the evidence bound",
            ));
        }
        let Some(metadata) = crate::contract_tests::metadata(path)? else {
            return Ok(());
        };
        let bytes = read_bounded_scope_file(path, &metadata, &mut self.budget)?;
        let text = std::str::from_utf8(&bytes).map_err(|error| {
            hold(format!(
                "public-contract source `{}` is not UTF-8: {error}",
                path.display()
            ))
        })?;
        let file = syn::parse_file(text).map_err(|error| {
            hold(format!(
                "cannot read complete cases from `{}`: {error}",
                path.display()
            ))
        })?;
        self.items(path, text, &file.items, prefix, depth)
    }

    fn items(
        &mut self,
        path: &Path,
        text: &str,
        items: &[syn::Item],
        prefix: &str,
        depth: usize,
    ) -> Result<()> {
        if depth > MAX_SCOPE_DEPTH {
            return Err(hold(
                "public-contract module nesting exceeds the evidence bound",
            ));
        }
        for item in items {
            match item {
                syn::Item::Fn(function) => {
                    let name = format!("{prefix}{}", function.sig.ident);
                    if !self.names.contains(&name)
                        || !function.attrs.iter().any(|attr| {
                            attr.path()
                                .segments
                                .last()
                                .is_some_and(|part| part.ident == "test")
                        })
                    {
                        continue;
                    }
                    let span = function.span();
                    let code = text
                        .get(span.byte_range())
                        .filter(|code| code.contains('{') && code.ends_with('}'))
                        .ok_or_else(|| {
                            hold(format!("cannot locate the complete body of `{name}`"))
                        })?;
                    let path = path
                        .strip_prefix(self.project)
                        .ok()
                        .and_then(Path::to_str)
                        .ok_or_else(|| {
                            hold("public-contract case path is not project-relative UTF-8")
                        })?;
                    if self
                        .found
                        .insert(
                            name.clone(),
                            Case {
                                path: path.into(),
                                start_line: span.start().line,
                                code: code.into(),
                            },
                        )
                        .is_some()
                    {
                        return Err(hold(format!(
                            "more than one external assertion body matches `{name}`"
                        )));
                    }
                }
                syn::Item::Mod(module) => {
                    let prefix = format!("{prefix}{}::", module.ident);
                    if !self.names.iter().any(|name| name.starts_with(&prefix)) {
                        continue;
                    }
                    if let Some((_, items)) = &module.content {
                        self.items(path, text, items, &prefix, depth + 1)?;
                    } else {
                        let explicit = module.attrs.iter().find_map(|attr| match &attr.meta {
                            syn::Meta::NameValue(value) if value.path.is_ident("path") => {
                                match &value.value {
                                    syn::Expr::Lit(syn::ExprLit {
                                        lit: syn::Lit::Str(path),
                                        ..
                                    }) => Some(path.value()),
                                    _ => None,
                                }
                            }
                            _ => None,
                        });
                        if let Some(name) = explicit
                            .or_else(|| (depth == 0).then(|| format!("{}.rs", module.ident)))
                            && crate::contract_tests::only_name(Path::new(&name)).is_some()
                        {
                            self.module(&self.suite.join(name), &prefix, depth + 1)?;
                        }
                    }
                }
                syn::Item::Macro(item) if item.mac.path.is_ident("include") => {
                    if let Ok(path) = item.mac.parse_body::<syn::LitStr>()
                        && crate::contract_tests::only_name(Path::new(&path.value())).is_some()
                    {
                        self.module(&self.suite.join(path.value()), prefix, depth + 1)?;
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parked_case_location_finds_shelf_worktree() {
        // A case present only in a detached-shelf worktree is
        // reported by worktree, so the hold can say "deliver the
        // parked suite" instead of claiming the case is missing.
        let project = tempfile::tempdir().unwrap();
        let worktree = project
            .path()
            .join(".kvist/task-shelves/shelf1/entry1/worktree-42-abc");
        std::fs::create_dir_all(worktree.join("tests/maerg")).unwrap();
        std::fs::write(
            worktree.join("tests/maerg/verification_syntax_recovery.rs"),
            "#[test]\nfn contract_verification_syntax_recovery() {}\n",
        )
        .unwrap();
        let found = parked_case_location(project.path(), "contract_verification_syntax_recovery");
        assert_eq!(found, Some(worktree));
        assert_eq!(
            parked_case_location(project.path(), "contract_missing"),
            None
        );
    }

    #[test]
    fn parked_case_location_ignores_symlinked_worktrees() {
        // A symlinked worktree must not be followed: shelf scan is
        // a diagnostic, never a path to arbitrary host files.
        let project = tempfile::tempdir().unwrap();
        let outside = project.path().join("outside");
        std::fs::create_dir_all(outside.join("tests")).unwrap();
        std::fs::write(
            outside.join("tests/x.rs"),
            "#[test]\nfn contract_hidden() {}\n",
        )
        .unwrap();
        let entry = project.path().join(".kvist/task-shelves/shelf1/entry1");
        std::fs::create_dir_all(&entry).unwrap();
        std::os::unix::fs::symlink(&outside, entry.join("worktree-1-abc")).unwrap();
        assert_eq!(
            parked_case_location(project.path(), "contract_hidden"),
            None
        );
    }
}
