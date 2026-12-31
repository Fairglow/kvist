use super::*;

const REGISTRY: &str = "shortcuts.json";
const MAX_ACTIONS: usize = 4096;

/// A host-rendered response; its number refers to exact stored arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ResponseAction {
    pub number: u32,
    pub description: String,
    pub command: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub(in crate::task_commands::decisions) enum Command {
    OptionPlan {
        task: String,
        catalog_digest: String,
        option: String,
        title: String,
    },
    ApplyPlan {
        task: String,
        plan_id: String,
        approval: String,
        continue_run: bool,
    },
    Schedule {
        plan_id: String,
        approval: String,
    },
    /// Preview dismissing a decision (returning the task to
    /// `pending`). `do` only previews: applying needs the exact
    /// approval hash from the preview, so a number never dismisses
    /// silently.
    Dismiss {
        task: String,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Registry {
    schema_version: u32,
    project: PathBuf,
    component: PathBuf,
    next_number: u32,
    actions: BTreeMap<u32, Command>,
    authentication_tag: String,
}

fn read(context: &TaskContext) -> Result<Option<(Registry, String)>> {
    let path = context.component_dir.join(DIRECTORY).join(REGISTRY);
    if !exists(&path)? {
        return Ok(None);
    }
    let text = read_text(&path)?;
    let registry: Registry = serde_json::from_str(&text)
        .map_err(|error| fail(&path, format!("invalid shortcut JSON: {error}")))?;
    let secret = existing_secret()?;
    if registry.schema_version != 1
        || registry.project != absolute(&context.project_dir)?
        || registry.component != absolute(&context.component_dir)?
        || registry.next_number == 0
        || registry.actions.len() > MAX_ACTIONS
        || registry
            .actions
            .keys()
            .any(|number| *number == 0 || *number >= registry.next_number)
        || (!equal(
            &registry.authentication_tag,
            &authenticated(&registry, &secret)?,
        ) && !equal(
            &registry.authentication_tag,
            &storage::authenticated_struct_order(&registry, &registry.authentication_tag, &secret)?,
        ))
    {
        return Err(fail(
            &path,
            "shortcut authentication, numbering or component identity failed; no response was executed",
        ));
    }
    Ok(Some((registry, text)))
}

fn expansion(component_path: &Path, command: &Command) -> String {
    let component = component_argument(component_path);
    match command {
        Command::OptionPlan {
            task,
            option,
            catalog_digest,
            ..
        } => format!(
            "kvist decision {component} plan --task {} --option {} --catalog {}",
            crate::task_commands::decisions::shell_token(task),
            quote(option),
            quote(catalog_digest),
        ),
        Command::ApplyPlan {
            plan_id,
            approval,
            continue_run,
            ..
        } => format!(
            "kvist decision {component} apply {} --approve {}{}",
            quote(plan_id),
            quote(approval),
            if *continue_run { " --continue" } else { "" },
        ),
        Command::Schedule { plan_id, approval } => format!(
            "kvist task apply {} {} --approve {}",
            shell_token(&component_path.to_string_lossy()),
            shell_token(plan_id),
            shell_token(approval),
        ),
        Command::Dismiss { task } => format!(
            "kvist decision {component} dismiss {}",
            crate::task_commands::decisions::shell_token(task),
        ),
    }
}

fn response(context: &TaskContext, number: u32, command: &Command) -> ResponseAction {
    let description = match command {
        Command::OptionPlan { task, title, .. } => {
            format!("Prepare {title} ({task}); no controlled edits")
        }
        Command::ApplyPlan {
            task,
            plan_id,
            continue_run,
            ..
        } => format!(
            "Approve plan {} for {task}{}",
            plan_id.chars().take(12).collect::<String>(),
            if *continue_run {
                " and continue ordinary execution"
            } else {
                "; stop after application"
            },
        ),
        Command::Schedule { plan_id, .. } => format!(
            "Approve schedule {}; do not run tasks",
            plan_id.chars().take(12).collect::<String>(),
        ),
        Command::Dismiss { task } => {
            format!("Preview dismissing {task} (return to pending; approve to apply)")
        }
    };
    ResponseAction {
        number,
        description,
        command: expansion(&context.component_path, command),
    }
}

struct Active<'a> {
    context: &'a TaskContext,
    directory: PathBuf,
    phases: BTreeSet<String>,
    captures: BTreeMap<Option<String>, Capture>,
}

impl<'a> Active<'a> {
    fn open(context: &'a TaskContext) -> Result<Option<Self>> {
        let directory = context.component_dir.join(DIRECTORY);
        if exists(&directory.join("pending.json"))? || exists(&TaskLock::task_lock_path(context)?)?
        {
            return Ok(None);
        }
        let queue = read_queue(&context.component_dir)?;
        // Numbered responses are decisions, so only awaiting-decision
        // tasks can anchor one; blocked tasks carry no responses.
        let phases = crate::task_queue::current_phases(&queue.tasks)
            .into_iter()
            .filter(|task| task.status == TaskStatus::AwaitingDecision)
            .map(|task| task.public_id().to_owned())
            .collect();
        Ok(Some(Self {
            context,
            directory,
            phases,
            captures: BTreeMap::new(),
        }))
    }

    fn capture(&mut self, scope: Option<&str>) -> Result<Option<&Capture>> {
        if scope.is_some_and(|task| !self.phases.contains(task)) {
            return Ok(None);
        }
        let key = scope.map(str::to_owned);
        let context = self.context;
        if let std::collections::btree_map::Entry::Vacant(entry) = self.captures.entry(key.clone())
        {
            let input = if let Some(task) = scope {
                capture(&context.project_dir, &context.component_path, Some(task))?
            } else {
                capture_queue(&context.project_dir, &context.component_path)?
            };
            entry.insert(input);
        }
        Ok(self.captures.get(&key))
    }

    fn plan_is_current(&mut self, plan: &Plan) -> Result<bool> {
        if exists(&self.directory.join(format!("{}.applied.json", plan.id)))? {
            return Ok(false);
        }
        let scope = plan.input.task.as_ref().map(Task::public_id);
        Ok(match self.capture(scope)? {
            Some(input) => encode(input)? == encode(&plan.input)?,
            None => false,
        })
    }

    fn command_is_current(&mut self, command: &Command) -> Result<bool> {
        match command {
            Command::OptionPlan {
                task,
                catalog_digest,
                option,
                title,
            } => {
                let directory = self.directory.clone();
                let Some(input) = self.capture(Some(task))? else {
                    return Ok(false);
                };
                if input.bindings.get("decision-options") != Some(catalog_digest) {
                    return Ok(false);
                }
                let path = directory.join(format!("{}.options.json", capture_id(input)?));
                let text = read_text(&path)?;
                if digest(text.as_bytes()) != *catalog_digest {
                    return Ok(false);
                }
                let Some(catalog) = current_catalog(input, &text)? else {
                    return Ok(false);
                };
                Ok(catalog
                    .alternatives
                    .options
                    .iter()
                    .any(|entry| entry.id == *option && entry.title == *title))
            }
            Command::ApplyPlan {
                plan_id, approval, ..
            }
            | Command::Schedule { plan_id, approval } => {
                if matches!(command, Command::ApplyPlan { task, .. } if !self.phases.contains(task))
                    || exists(&self.directory.join(format!("{plan_id}.applied.json")))?
                {
                    return Ok(false);
                }
                let plan = transaction::load(self.context, plan_id, &existing_secret()?)?;
                Ok(equal(&plan.approval, approval)
                    && plan_commands(&plan).contains(command)
                    && self.plan_is_current(&plan)?)
            }
            Command::Dismiss { task } => Ok(self.phases.contains(task)),
        }
    }
}

/// Registers a dismiss-preview response for every awaiting-decision
/// task, so `show` offers a numbered dismissal alongside the
/// option plans. Preview only: applying needs the exact approval
/// from the preview.
pub(in crate::task_commands::decisions) fn dismiss_previews(
    context: &TaskContext,
    tasks: &[Task],
) -> Result<Vec<ResponseAction>> {
    if tasks.is_empty() {
        return Ok(Vec::new());
    }
    register_current(
        context,
        tasks
            .iter()
            .map(|task| Command::Dismiss {
                task: task.public_id().to_string(),
            })
            .collect(),
    )
}

pub(in crate::task_commands::decisions) fn list(
    context: &TaskContext,
) -> Result<Vec<ResponseAction>> {
    current_responses(context, None)
}

pub(in crate::task_commands::decisions) fn list_for_task(
    context: &TaskContext,
    task_id: &str,
) -> Result<Vec<ResponseAction>> {
    current_responses(context, Some(task_id))
}

fn current_responses(context: &TaskContext, task_id: Option<&str>) -> Result<Vec<ResponseAction>> {
    let Some((registry, _)) = read(context)? else {
        return Ok(Vec::new());
    };
    let Some(mut active) = Active::open(context)? else {
        return Ok(Vec::new());
    };
    let mut responses = Vec::new();
    for (number, command) in registry.actions {
        if task_id.is_some_and(|id| {
            !matches!(&command,
            Command::OptionPlan { task, .. }
                | Command::ApplyPlan { task, .. }
                | Command::Dismiss { task } if task == id)
        }) {
            continue;
        }
        if active.command_is_current(&command)? {
            responses.push(response(context, number, &command));
        }
    }
    Ok(responses)
}

fn register(context: &TaskContext, commands: Vec<Command>) -> Result<Vec<ResponseAction>> {
    safe_path(&context.component_dir, false)?;
    let lock = TaskLock::for_context(context, "decision-shortcuts", &now()?)?;
    let result = (|| {
        lock.revalidate()?;
        ensure_no_pending(&context.component_dir)?;
        let (previous, before) = read(context)?
            .map(|(registry, text)| (Some(registry), Some(text)))
            .unwrap_or((None, None));
        let mut registry = previous.unwrap_or(Registry {
            schema_version: 1,
            project: absolute(&context.project_dir)?,
            component: absolute(&context.component_dir)?,
            next_number: 1,
            actions: BTreeMap::new(),
            authentication_tag: String::new(),
        });
        let mut responses = Vec::new();
        for command in commands {
            let number = match registry
                .actions
                .iter()
                .find(|(_, existing)| *existing == &command)
            {
                Some((number, _)) => *number,
                None => {
                    if registry.actions.len() >= MAX_ACTIONS {
                        return Err(fail(
                            &context.component_dir,
                            "shortcut registry reached 2048 retained actions; use the full exact command; numbers were not recycled",
                        ));
                    }
                    let number = registry.next_number;
                    registry.next_number = number.checked_add(1).ok_or_else(|| {
                        fail(
                            &context.component_dir,
                            "shortcut number space exhausted; use the full command",
                        )
                    })?;
                    registry.actions.insert(number, command.clone());
                    number
                }
            };
            responses.push(response(context, number, &command));
        }
        registry.authentication_tag = authenticated(&registry, &secret(context)?)?;
        let path = context.component_dir.join(DIRECTORY).join(REGISTRY);
        storage::directory(
            path.parent()
                .ok_or_else(|| fail(&path, "missing shortcut directory"))?,
        )?;
        let text = encode(&registry)?;
        bounded(&text, &path)?;
        lock.revalidate()?;
        ensure_no_pending(&context.component_dir)?;
        if let Some(before) = before {
            if before != text {
                replace_controlled(&path, &before, &text, &lock)?;
            }
        } else {
            write_new(&path, &text)?;
        }
        Ok(responses)
    })();
    let released = lock.release();
    result.and_then(|responses| released.map(|()| responses))
}

pub(in crate::task_commands::decisions) fn options(
    context: &TaskContext,
    catalog: &Catalog,
    text: &str,
    task: &Task,
) -> Result<Vec<ResponseAction>> {
    let catalog_digest = digest(text.as_bytes());
    register_current(
        context,
        catalog
            .alternatives
            .options
            .iter()
            .map(|option| Command::OptionPlan {
                task: task.public_id().to_owned(),
                catalog_digest: catalog_digest.clone(),
                option: option.id.clone(),
                title: option.title.clone(),
            })
            .collect(),
    )
}

pub(in crate::task_commands::decisions) fn plan(
    context: &TaskContext,
    plan: &Plan,
) -> Result<Vec<ResponseAction>> {
    register_current(context, plan_commands(plan))
}

fn register_current(context: &TaskContext, commands: Vec<Command>) -> Result<Vec<ResponseAction>> {
    let responses = register(context, commands.clone())?;
    let changed = || {
        fail(
            &context.component_dir,
            "decision inputs changed before display; request choices for the current inputs",
        )
    };
    let mut active = Active::open(context)?.ok_or_else(changed)?;
    for command in &commands {
        if !active.command_is_current(command)? {
            return Err(changed());
        }
    }
    Ok(responses)
}

fn plan_commands(plan: &Plan) -> Vec<Command> {
    if let Some(task) = &plan.input.task {
        [false, true]
            .into_iter()
            .map(|continue_run| Command::ApplyPlan {
                task: task.public_id().to_owned(),
                plan_id: plan.id.clone(),
                approval: plan.approval.clone(),
                continue_run,
            })
            .collect()
    } else {
        vec![Command::Schedule {
            plan_id: plan.id.clone(),
            approval: plan.approval.clone(),
        }]
    }
}

pub(in crate::task_commands::decisions) fn discover(
    context: &TaskContext,
) -> Result<Vec<ResponseAction>> {
    let directory = context.component_dir.join(DIRECTORY);
    if !exists(&directory)? {
        return Ok(Vec::new());
    }
    let Some(mut active) = Active::open(context)? else {
        return Ok(Vec::new());
    };
    safe_path(&directory, false)?;
    let mut ids = Vec::new();
    for (index, entry) in fs::read_dir(&directory)
        .map_err(|error| fail(&directory, error.to_string()))?
        .enumerate()
    {
        if index >= MAX_ACTIONS {
            return Err(fail(
                &directory,
                "shortcut discovery exceeds {MAX_ACTIONS} entries",
            ));
        }
        let path = entry
            .map_err(|error| fail(&directory, error.to_string()))?
            .path();
        if path.extension().and_then(|extension| extension.to_str()) != Some("json") {
            continue;
        }
        if let Some(id) = path.file_stem().and_then(|stem| stem.to_str())
            && id.len() == 64
            && id
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
            && !exists(&directory.join(format!("{id}.applied.json")))?
        {
            ids.push(id.to_owned());
        }
    }
    ids.sort();
    let mut commands = Vec::new();
    let mut bytes = 0;
    for id in ids {
        let plan = transaction::load(context, &id, &existing_secret()?)?;
        if active.plan_is_current(&plan)? {
            bytes += encode(&plan)?.len();
            if bytes > MAX_TOTAL {
                return Err(fail(
                    &directory,
                    "current shortcut plan discovery exceeds 8 MiB",
                ));
            }
            commands.extend(plan_commands(&plan));
        }
    }
    if !commands.is_empty() {
        register(context, commands)?;
    }
    list(context)
}

pub(in crate::task_commands::decisions) fn resolve(
    context: &TaskContext,
    number: u32,
) -> Result<(Command, ResponseAction)> {
    if let Some((registry, _)) = read(context)?
        && let Some(command) = registry.actions.get(&number)
    {
        let current = if let Some(mut active) = Active::open(context)? {
            active.command_is_current(command)?
        } else if exists(&context.component_dir.join(DIRECTORY).join("pending.json"))? {
            match command {
                Command::ApplyPlan {
                    plan_id, approval, ..
                }
                | Command::Schedule { plan_id, approval } => {
                    transaction::permits_retry(context, plan_id, approval)?
                }
                Command::OptionPlan { .. } | Command::Dismiss { .. } => false,
            }
        } else {
            false
        };
        if current {
            return Ok((command.clone(), response(context, number, command)));
        }
    }
    ensure_no_pending(&context.component_dir)?;
    Err(fail(
        &context.component_dir,
        format!(
            "response {number} is not available for the current inputs; run `kvist decision {} actions` or request current options; no action was substituted",
            component_argument(&context.component_path)
        ),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (tempfile::TempDir, TaskContext) {
        let directory = tempfile::tempdir().unwrap();
        let component_dir = directory.path().join("component");
        fs::create_dir(&component_dir).unwrap();
        let context = TaskContext {
            project_dir: directory.path().to_path_buf(),
            component_dir,
            component_path: PathBuf::from("component"),
        };
        (directory, context)
    }

    fn command(id: &str) -> Command {
        Command::ApplyPlan {
            task: "paused-task".into(),
            plan_id: id.into(),
            approval: format!("sha256:{id}"),
            continue_run: false,
        }
    }

    #[test]
    fn numbered_commands_are_immutable_deduplicated_and_component_bound() {
        let (_directory, context) = fixture();
        let first = register(&context, vec![command("first")]).unwrap();
        let mut continuing = command("first");
        if let Command::ApplyPlan { continue_run, .. } = &mut continuing {
            *continue_run = true;
        }
        let second = register(
            &context,
            vec![command("first"), continuing, command("later")],
        )
        .unwrap();
        assert_eq!(first[0].number, 1);
        assert_eq!(
            second
                .iter()
                .map(|response| response.number)
                .collect::<Vec<_>>(),
            [1, 2, 3]
        );
        assert_eq!(
            read(&context).unwrap().unwrap().0.actions[&1],
            command("first")
        );
        assert!(resolve(&context, 0).is_err());
        assert!(resolve(&context, 4).is_err());
        assert!(second[1].command.ends_with("--continue"));
        assert!(!second[0].command.contains("--continue"));
        let other = context.project_dir.join("other");
        fs::create_dir_all(other.join(DIRECTORY)).unwrap();
        fs::copy(
            context.component_dir.join(DIRECTORY).join(REGISTRY),
            other.join(DIRECTORY).join(REGISTRY),
        )
        .unwrap();
        let other = TaskContext {
            component_dir: other,
            component_path: "other".into(),
            ..context
        };
        assert!(list(&other).is_err());
    }

    #[test]
    fn changed_registry_unknown_fields_and_links_do_not_authorize_commands() {
        let (_directory, context) = fixture();
        register(&context, vec![command("original")]).unwrap();
        let path = context.component_dir.join(DIRECTORY).join(REGISTRY);
        let original = fs::read_to_string(&path).unwrap();
        fs::write(&path, original.replace("original", "retargeted")).unwrap();
        assert!(resolve(&context, 1).is_err());
        assert!(register(&context, vec![command("new")]).is_err());
        let mut value: Value = serde_json::from_str(&original).unwrap();
        value["shell"] = Value::String("arbitrary command".into());
        fs::write(&path, value.to_string()).unwrap();
        assert!(list(&context).is_err());
        fs::write(&path, &original).unwrap();
        let linked = context
            .component_dir
            .join(DIRECTORY)
            .join("hardlinked.json");
        fs::hard_link(&path, &linked).unwrap();
        assert!(resolve(&context, 1).is_err());
        fs::remove_file(&linked).unwrap();
        #[cfg(unix)]
        {
            let target = context.project_dir.join("outside.json");
            fs::rename(&path, &target).unwrap();
            std::os::unix::fs::symlink(&target, &path).unwrap();
            assert!(resolve(&context, 1).is_err());
        }
    }

    #[test]
    fn pending_transactions_and_live_locks_prevent_shortcut_publication() {
        let (_directory, context) = fixture();
        register(&context, vec![command("original")]).unwrap();
        let path = context.component_dir.join(DIRECTORY).join(REGISTRY);
        let original = fs::read(&path).unwrap();
        let pending = context.component_dir.join(DIRECTORY).join("pending.json");
        fs::write(&pending, "{}").unwrap();
        assert!(register(&context, vec![command("new")]).is_err());
        assert_eq!(fs::read(&path).unwrap(), original);
        assert!(discover(&context).unwrap().is_empty());
        assert!(
            resolve(&context, 1).is_err(),
            "untrusted recovery cannot resolve"
        );
        fs::remove_file(pending).unwrap();
        let lock = TaskLock::for_context(&context, "other-writer", &now().unwrap()).unwrap();
        assert!(register(&context, vec![command("new")]).is_err());
        assert_eq!(fs::read(&path).unwrap(), original);
        lock.release().unwrap();
    }

    #[test]
    fn bounded_shortcut_registry_never_recycles_full_or_oversized_entries() {
        let (_directory, context) = fixture();
        let responses = register(
            &context,
            (0..MAX_ACTIONS)
                .map(|number| command(&number.to_string()))
                .collect(),
        )
        .unwrap();
        assert_eq!(responses.len(), MAX_ACTIONS);
        let path = context.component_dir.join(DIRECTORY).join(REGISTRY);
        let before = fs::read(&path).unwrap();
        assert!(register(&context, vec![command("over-limit")]).is_err());
        assert_eq!(fs::read(&path).unwrap(), before);
        let (_other_directory, other) = fixture();
        assert!(register(&other, vec![command(&"x".repeat(MAX_FILE as usize))]).is_err());
        assert!(!other.component_dir.join(DIRECTORY).join(REGISTRY).exists());
    }
}
