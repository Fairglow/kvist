pub(crate) mod command;
pub(crate) mod journal;
mod mcp;
pub(crate) mod profile;
pub(crate) mod queries;

use std::{
    io::{self, IsTerminal},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

use skott::krona::WorkspaceEntry;

use crate::{KvistError, Result, cli::CommandOutput, context::ProjectContext};

pub(crate) fn launch() -> Result<CommandOutput> {
    let directory = resolve(&crate::context::current_dir()?, "resolve Krona directory")?;
    launch_workspace(&directory, None, WorkspaceEntry::Krona)?;
    Ok(CommandOutput::none())
}

pub(crate) fn launch_bark(project: &Path, directory: &Path) -> Result<()> {
    let target = resolve(project, "resolve Bark directory")?;
    let directory = resolve(directory, "resolve workspace directory")?;
    let directory = if directory.starts_with(&target) {
        &directory
    } else {
        &target
    };
    launch_workspace(directory, Some(&target), WorkspaceEntry::Bark)
}

fn launch_workspace(directory: &Path, target: Option<&Path>, entry: WorkspaceEntry) -> Result<()> {
    let executable = std::env::current_exe().map_err(|source| {
        io_error(
            Path::new("kvist"),
            "resolve running Kvist executable",
            source,
        )
    })?;
    let executable = resolve(&executable, "resolve running Kvist executable")?;
    while launch_at(&executable, directory, target, entry)? {}
    Ok(())
}

fn launch_at(
    executable: &Path,
    directory: &Path,
    target: Option<&Path>,
    entry: WorkspaceEntry,
) -> Result<bool> {
    let (diagnostics, _logging) = crate::logging::WorkspaceDiagnostics::enter();
    let project = project_at(target.unwrap_or(directory))?;
    let launch_scope = Project::pin(directory)
        .map_err(|source| io_error(directory, "pin Krona launch directory", source))?;
    let scope = project
        .as_deref()
        .map(Project::pin)
        .transpose()
        .map_err(|source| io_error(directory, "pin Krona project", source))?;
    let decision_scope = scope.clone();
    let init_scope = launch_scope.clone();
    let command_scope = match (&scope, target) {
        (Some(scope), _) => scope.clone(),
        (None, Some(target)) => {
            Project::pin(target).map_err(|source| io_error(target, "pin Bark directory", source))?
        }
        (None, None) => launch_scope.clone(),
    };
    let managed = scope.is_some();
    let host = crate::bark::tui::BarkSession::new(
        command_scope,
        launch_scope.clone(),
        managed,
        diagnostics,
    );
    let exit = skott::krona::run_workspace(
        executable.to_owned(),
        project,
        directory,
        entry,
        || {
            launch_scope.current()?;
            if let Some(scope) = &scope {
                scope.current()?;
            }
            let profile = profile::select(scope.as_ref().map(|scope| scope.root.as_path()))?;
            launch_scope.current()?;
            if let Some(scope) = &scope {
                scope.current()?;
            }
            Ok(profile)
        },
        move |component, plan| {
            let scope = decision_scope.as_ref().ok_or_else(no_project)?;
            prepare_decision(scope, component, plan)
        },
        move || prepare_initialization(&init_scope),
        Box::new(host),
    )
    .map_err(|source| io_error(directory, "run Krona workspace", source))?;
    Ok(matches!(exit, skott::krona::Exit::Initialized))
}

pub(crate) fn project_at(directory: &Path) -> Result<Option<PathBuf>> {
    match ProjectContext::find_root(directory) {
        Ok(path) => resolve(&path, "resolve Krona project").map(Some),
        Err(KvistError::NotInProject { .. }) => Ok(None),
        Err(error) => Err(error),
    }
}

pub(crate) fn serve(root: &Path, expected: Option<&str>) -> Result<CommandOutput> {
    if io::stdin().is_terminal()
        || io::stdout().is_terminal()
        || std::env::var_os(crate::bark::response::SHELL_RESPONSE).is_some_and(|value| value == "1")
    {
        return Err(io_error(
            root,
            "open private Krona MCP connection",
            io::Error::other("MCP requires private stdio; use `kvist` to open the workspace"),
        ));
    }
    if !root.is_absolute() || ProjectContext::find_root(root)? != root {
        return Err(io_error(
            root,
            "pin Krona project",
            io::Error::other("pass the absolute Kvist project root"),
        ));
    }
    mcp::serve(root, expected, io::stdin().lock(), io::stdout().lock())
        .map_err(|source| io_error(root, "serve private Krona MCP", source))?;
    Ok(CommandOutput::none())
}

fn no_project() -> io::Error {
    io::Error::other("No Kvist project is selected")
}

#[derive(Clone)]
pub(crate) struct Project {
    pub(crate) root: PathBuf,
    identity: (u64, u64),
}

impl Project {
    pub(crate) fn pin(root: &Path) -> io::Result<Self> {
        let metadata = crate::file_io::open_directory_no_links(root)?.metadata()?;
        Ok(Self {
            root: root.to_owned(),
            identity: (metadata.dev(), metadata.ino()),
        })
    }

    pub(crate) fn current(&self) -> io::Result<()> {
        let current = match Self::pin(&self.root) {
            Ok(current) => Some(current),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        if current.is_some_and(|project| project.identity == self.identity) {
            Ok(())
        } else {
            Err(io::Error::other(
                "The pinned checkout changed; reopen Krona",
            ))
        }
    }
}

fn prepare_decision(
    scope: &Project,
    component: &str,
    plan: &str,
) -> io::Result<skott::krona::PreparedDecision> {
    use crate::task_commands::decisions;
    scope.current()?;
    let context = ProjectContext {
        project_dir: scope.root.clone(),
    };
    let component = context
        .resolve_component(Some(Path::new(component)))
        .map_err(io::Error::other)?;
    let (preview, approval) =
        decisions::krona_preview(&scope.root, &component, plan).map_err(io::Error::other)?;
    if preview.len() > 256 * 1024 {
        return Err(io::Error::other(
            "Full decision preview exceeds the workspace limit; inspect and apply it in Bark or the CLI",
        ));
    }
    let scope = scope.clone();
    let plan = plan.to_owned();
    Ok(skott::krona::PreparedDecision::new(preview, move || {
        scope.current()?;
        decisions::krona_apply(&scope.root, &component, &plan, &approval).map_err(io::Error::other)
    }))
}

fn prepare_initialization(scope: &Project) -> io::Result<skott::krona::PreparedInitialization> {
    fn check_empty(scope: &Project) -> io::Result<()> {
        scope.current()?;
        match ProjectContext::find_root(&scope.root) {
            Err(KvistError::NotInProject { .. }) => {}
            Ok(_) => {
                return Err(io::Error::other(
                    "This directory is already in a Kvist project",
                ));
            }
            Err(error) => return Err(io::Error::other(error)),
        }
        if scope.root.read_dir()?.next().transpose()?.is_some() {
            return Err(io::Error::other(
                "Krona only initializes empty directories. Use `kvist init` or `kvist doctor` for existing or partial projects.",
            ));
        }
        scope.current()
    }

    check_empty(scope)?;
    let directory = scope
        .root
        .to_str()
        .filter(|path| !path.chars().any(char::is_control))
        .ok_or_else(|| {
            io::Error::other("Cannot safely display the exact directory; use `kvist init`")
        })?;
    let paths = crate::artifacts::root_artifacts()
        .iter()
        .map(|artifact| format!("- `{}`\n", artifact.relative_path))
        .collect::<String>();
    let preview = format!(
        "# Initialize an empty Kvist project\n\n**Directory:**\n\n{}\n\n**Scaffold paths:**\n\n{paths}\n\
        This writes only the new project scaffold. It does not configure a model, start a run, or commit.",
        blad::presentation::fenced(directory, "text"),
    );
    let scope = scope.clone();
    Ok(skott::krona::PreparedInitialization::new(
        preview,
        move || {
            check_empty(&scope)?;
            match crate::init::initialize(&scope.root).map_err(io::Error::other)? {
                crate::init::InitOutcome::Initialized { .. } => Ok(()),
                _ => Err(io::Error::other(
                    "Initialization no longer matched the empty-directory preview",
                )),
            }
        },
    ))
}

fn resolve(path: &Path, operation: &'static str) -> Result<PathBuf> {
    path.canonicalize()
        .map_err(|source| io_error(path, operation, source))
}

fn io_error(path: &Path, operation: &'static str, source: io::Error) -> KvistError {
    KvistError::Io {
        operation,
        path: path.to_owned(),
        source,
    }
}
