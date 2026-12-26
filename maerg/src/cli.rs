//! Command-line contract and dispatch for Kvist.

use std::{
    io::{self, BufRead, IsTerminal, Write},
    path::{Path, PathBuf},
};

use clap::{Parser, Subcommand, ValueEnum};
use serde_json::json;

pub use crate::bark::commands::UtilityCommand;

use crate::{
    KvistError, Result, component_documents, config, context, convert, discovery, help::HelpTopic,
    import, init, model_settings, project_state, prompt_input, repair, reverse_discovery, status,
    task_commands, task_queue::TaskStatus, toolchain, tree, vendor_command, wizard,
};

fn inspect_status(
    target: Option<&Path>,
    project: Option<&Path>,
) -> Result<(project_state::ProjectInspection, bool)> {
    let (project, component) = context::ProjectContext::resolve_status(target, project)?;
    let scoped = component.is_some();
    inspect_selection(&project, component.as_deref(), true).map(|inspection| (inspection, scoped))
}

fn inspect_selection(
    project: &context::ProjectContext,
    component: Option<&Path>,
    operational: bool,
) -> Result<project_state::ProjectInspection> {
    let mut inspection = if operational {
        project_state::inspect(&project.project_dir)?
    } else {
        project_state::inspect_artifacts(&project.project_dir)?
    };
    let Some(component) = component else {
        return Ok(inspection);
    };
    let component = project.resolve_component(Some(component))?;
    if inspection.component_root.is_none() {
        let (root, components, error) = project_state::inspect_components(&project.project_dir)?;
        inspection.component_root = root;
        inspection.components = components;
        inspection.discovery_error = error;
    }
    if let Some(error) = &inspection.discovery_error {
        return Err(KvistError::TaskComponentNotCurrent {
            component,
            state: format!("unavailable because component discovery failed: {error}"),
            hint: "run `kvist doctor` to inspect project and discovery diagnostics".to_owned(),
        });
    }
    if !inspection
        .components
        .iter()
        .any(|entry| entry.path == component)
    {
        return Err(KvistError::TaskComponentNotCurrent {
            hint: context::component_not_found_hint(&component),
            component,
            state: "not discovered".to_owned(),
        });
    }
    inspection
        .components
        .retain(|entry| entry.path == component);
    let directory = project_state::component_relative_dir(&inspection, &component);
    inspection.artifacts.retain(|artifact| {
        project_state::is_global_artifact(&artifact.path)
            || !artifact.is_valid()
            || Path::new(&artifact.path).parent() == Some(directory.as_path())
    });
    Ok(inspection)
}

fn inspect_named(
    path: Option<&Path>,
    component: Option<&Path>,
    operational: bool,
) -> Result<project_state::ProjectInspection> {
    let project = context::ProjectContext::resolve(path)?;
    inspect_selection(&project, component, operational)
}

/// Kvist's top-level command-line interface.
#[derive(Debug, Parser)]
#[command(
    name = "kvist",
    version,
    disable_help_subcommand = true,
    about = "Spec-driven architecture workflow for human-directed AI development",
    long_about = "\
Kvist manages filesystem-native requirements, contracts, designs, task queues, \
and compliance evidence.\n\
\
Typical flow:\n\
  1. kvist                      start the interactive workspace (recommended)\n\
  2. kvist status               where does the project stand, and what is next?\n\
  3. kvist task run             execute the next ready task with a supervised agent\n\
  4. kvist task log / finalize  inspect the run and record your decision\n\
  5. kvist component accept     accept changed intent documents when they go stale\n\
  6. kvist tree / doctor        browse the component tree / check project health\n\
\nCommands work from the directory you are standing in: the project root is \
found by walking upward to the nearest kvist.toml, and component commands act \
on the component containing the current directory unless you name one \
explicitly. Run `kvist <command> --help` for details, and `kvist help` for \
the core concepts, the lifecycle, and the task states with their legal \
transitions."
)]
pub struct Cli {
    /// Output structured JSON instead of Markdown.
    #[arg(long, global = true)]
    pub json: bool,

    /// Command to execute. Omit it for the interactive workspace; redirected
    /// invocation produces a finite overview or help.
    #[command(subcommand)]
    pub command: Option<Command>,
}

/// Recovery targets, each with its own approval and effect boundary.
#[derive(Debug, Subcommand)]
pub enum RecoveryCommand {
    /// Preview or reconcile the component's retained continuous run.
    Run {
        /// Preserve the ledger without publishing its checkpoint.
        #[arg(long, conflicts_with = "keep_work")]
        archive: bool,
        /// Preserve current files and continue at the approved commit frequency.
        #[arg(long)]
        keep_work: bool,
        /// Select a page of changed paths in the keep-work preview (default: 1).
        #[arg(long, requires = "keep_work", conflicts_with = "approve")]
        page: Option<usize>,
        /// Show this many paths per keep-work preview page (default: 50, maximum: 1000).
        #[arg(long, requires = "keep_work", conflicts_with = "approve")]
        paths_per_page: Option<usize>,
        /// Apply the exact displayed recovery preview.
        #[arg(long, value_name = "SHA256")]
        approve: Option<String>,
    },
    /// Preview or repair a verified stale queue entry in the Git index.
    Baseline {
        /// Apply the exact displayed recovery preview.
        #[arg(long, value_name = "SHA256")]
        approve: Option<String>,
    },
    /// Preview or archive unmatched journals of removed tasks without inferring an outcome.
    Attempts {
        /// Apply the exact displayed recovery preview.
        #[arg(long, value_name = "SHA256")]
        approve: Option<String>,
    },
    /// Preview or approve a corrected fixture for a held shared contract suite.
    Contract {
        task_id: String,
        /// Explain the fixture correction and why it preserves the assertions.
        #[arg(long)]
        reason: String,
        /// Apply the exact displayed recovery preview.
        #[arg(long, value_name = "SHA256")]
        approve: Option<String>,
    },
    /// Preview or return unfinished tasks to pending without rolling back files.
    Task {
        #[arg(required_unless_present = "all", conflicts_with = "all")]
        task_id: Option<String>,
        /// Select all unfinished tasks in the component.
        #[arg(long)]
        all: bool,
        /// Apply the exact displayed retry preview.
        #[arg(long, value_name = "SHA256")]
        approve: Option<String>,
        /// Approve the recovery just shown, without asking (scripts).
        #[arg(long, short = 'y', alias = "assume-yes", conflicts_with = "approve")]
        yes: bool,
    },
}

fn recover_request(
    project: &context::ProjectContext,
    component_dir: Option<&Path>,
    command: Option<&RecoveryCommand>,
    all: bool,
    approve: Option<&str>,
    yes: bool,
) -> Result<task_commands::RecoveryReport> {
    let (component_dir, command) = match (component_dir, command, all, approve) {
        (None, None, true, approve) => {
            let project_dir = project.project_dir.clone();
            return confirm_recovery_preview(
                task_commands::recover_project(&project_dir, approve),
                yes,
                "kvist recover --all",
                move |token| task_commands::recover_project(&project_dir, Some(token)),
            );
        }
        (Some(component_dir), Some(command), false, None) => (component_dir, command),
        _ => return Err(usage_error(
            "use `kvist recover --all [--approve SHA256]` or `kvist recover COMPONENT OPERATION`"
                .into(),
        )),
    };
    let component = project.resolve_component(Some(component_dir))?;
    match command {
        RecoveryCommand::Run {
            keep_work: true,
            approve,
            page,
            paths_per_page,
            ..
        } => task_commands::keep_run_work(
            &project.project_dir,
            &component,
            approve.as_deref(),
            page.unwrap_or(1),
            paths_per_page.unwrap_or(50),
        ),
        RecoveryCommand::Run {
            archive, approve, ..
        } => task_commands::recover_run(
            &project.project_dir,
            &component,
            *archive,
            approve.as_deref(),
        ),
        RecoveryCommand::Baseline { approve } => {
            task_commands::recover_baseline(&project.project_dir, &component, approve.as_deref())
        }
        RecoveryCommand::Attempts { approve } => task_commands::recover_retired_attempts(
            &project.project_dir,
            &component,
            approve.as_deref(),
        ),
        RecoveryCommand::Contract {
            task_id,
            reason,
            approve,
        } => task_commands::recover_contract_suite(
            &project.project_dir,
            &component,
            task_id,
            reason,
            approve.as_deref(),
        ),
        RecoveryCommand::Task {
            task_id: Some(task_id),
            approve,
            yes,
            ..
        } => {
            let project_dir = project.project_dir.clone();
            let component = component.clone();
            let task_id = task_id.clone();
            confirm_recovery_preview(
                task_commands::recover_task_retry(
                    &project_dir,
                    &component,
                    &task_id,
                    approve.as_deref(),
                ),
                *yes,
                &format!(
                    "kvist recover {} task {task_id}",
                    crate::task_commands::decisions::component_argument(&component)
                ),
                move |token| {
                    task_commands::recover_task_retry(
                        &project_dir,
                        &component,
                        &task_id,
                        Some(token),
                    )
                },
            )
        }
        RecoveryCommand::Task {
            all: true,
            approve,
            yes,
            ..
        } => {
            let project_dir = project.project_dir.clone();
            let component = component.clone();
            confirm_recovery_preview(
                task_commands::recover_all_task_retries(
                    &project_dir,
                    &component,
                    approve.as_deref(),
                ),
                *yes,
                &format!(
                    "kvist recover {} task --all",
                    crate::task_commands::decisions::component_argument(&component)
                ),
                move |token| {
                    task_commands::recover_all_task_retries(&project_dir, &component, Some(token))
                },
            )
        }
        RecoveryCommand::Task { .. } => Err(KvistError::TaskQueueUnavailable {
            path: component,
            reason: "task recovery requires TASK_ID or --all".into(),
        }),
    }
}

/// Confirms a recovery preview before applying it.
///
/// A preview that carries no approval (nothing to recover, already pending,
/// a no-op baseline) is returned as-is. Otherwise: `--yes` approves the shown
/// plan; on an interactive terminal the operator answers a y/N question and a
/// "no" is a clean cancellation; in a non-interactive context (a script, or a
/// shell child with piped stdin) the preview is returned unchanged so nothing
/// is applied without an explicit `--yes` answer or `--approve SHA256`.
///
/// Applying always re-runs the same locked operation that produced the
/// preview, with the exact approval, so the plan is revalidated against the
/// live state before anything is written.
fn confirm_recovery_preview(
    preview: Result<task_commands::RecoveryReport>,
    yes: bool,
    command: &str,
    reapply: impl FnOnce(&str) -> Result<task_commands::RecoveryReport>,
) -> Result<task_commands::RecoveryReport> {
    let preview = preview?;
    let Some(token) = preview.approval.clone() else {
        return Ok(preview);
    };
    if yes {
        return reapply(&token);
    }
    if io::stdin().is_terminal() && io::stderr().is_terminal() {
        if !crate::bark::confirm(&format!(
            "Apply the `{command}` recovery just shown? [y/N] "
        )) {
            return Ok(task_commands::RecoveryReport::cancelled(
                "Recovery was not applied; nothing changed. Rerun with `--yes` (or answer `y`) to apply the preview.".into(),
            ));
        }
        return reapply(&token);
    }
    Ok(preview)
}

/// Commands that form Kvist's public CLI contract.
#[derive(Debug, Subcommand)]
pub enum Command {
    /// Open a workspace for an explicit project (bare `kvist` uses this project).
    Shell {
        /// Project directory; defaults to the nearest Kvist project at or
        /// above the current directory.
        #[arg(value_name = "PROJECT_DIR")]
        path: Option<PathBuf>,
    },
    /// Initialize a project with Kvist's root artifacts.
    Init {
        /// Project directory; defaults to the current directory.
        #[arg(value_name = "PROJECT_DIR")]
        path: Option<PathBuf>,
    },
    /// Convert an existing Rust project into a Kvist-managed component.
    Convert {
        /// Existing Rust project directory.
        #[arg(value_name = "PROJECT_DIR")]
        project_dir: PathBuf,
    },
    /// Populate and enforce offline vendored dependencies so Rust builds and
    /// tests run with the sandbox network denied (ADR-0011).
    Vendor {
        /// Project directory containing `Cargo.lock`; defaults to the nearest
        /// Kvist project at or above the current directory.
        #[arg(value_name = "PROJECT_DIR")]
        project_dir: Option<PathBuf>,
        /// Use this directory as the vendored registry instead of the default
        /// `<project>/.kvist/vendored`.
        #[arg(long, value_name = "PATH")]
        vendored_dir: Option<PathBuf>,
        /// Explicitly rebuild otherwise reusable Rust material.
        #[arg(long)]
        force: bool,
    },
    /// Provision the project's pinned Rust toolchain on the host, outside the
    /// sandbox (ADR-0012).
    Toolchain {
        /// Project directory containing `rust-toolchain.toml` when pinned;
        /// defaults to the nearest Kvist project at or above the current
        /// directory.
        #[arg(value_name = "PROJECT_DIR")]
        project_dir: Option<PathBuf>,
    },
    /// Import Kvist artifacts from a Git repository.
    Import {
        /// Git repository URL to clone.
        #[arg(value_name = "REPO_URL")]
        repo_url: String,
        /// Git branch to use; defaults to the main branch.
        #[arg(long, default_value = "main")]
        branch: String,
        /// Component directory inside the cloned repository; if omitted, the root is used.
        #[arg(long)]
        component: Option<PathBuf>,
        /// Local destination directory; defaults to the current directory.
        #[arg(value_name = "DEST_DIR", default_value = ".")]
        dest_dir: PathBuf,
    },
    /// Render the component tree for a Kvist project.
    Tree {
        /// Project directory; defaults to the nearest Kvist project at or
        /// above the current directory.
        #[arg(value_name = "PROJECT_DIR")]
        path: Option<PathBuf>,
    },
    /// Inspect detailed workflow and recovery diagnostics without changing the project.
    Doctor {
        /// Project directory; defaults to the nearest Kvist project at or
        /// above the current directory.
        #[arg(value_name = "PROJECT_DIR")]
        path: Option<PathBuf>,
        /// Limit component diagnostics to this exact component (`.` for the root).
        #[arg(long, value_name = "COMPONENT_DIR")]
        component: Option<PathBuf>,
    },
    /// Rigorously validate every root and component artifact, naming each
    /// artifact's state. This is the exhaustive artifact listing that
    /// `status` deliberately omits in favor of work needing attention.
    Validate {
        /// Project directory; defaults to the nearest Kvist project at or
        /// above the current directory.
        #[arg(value_name = "PROJECT_DIR")]
        path: Option<PathBuf>,
        /// Validate this exact component (`.` for the root) and global artifacts.
        #[arg(long, value_name = "COMPONENT_DIR")]
        component: Option<PathBuf>,
    },
    /// Run lint, build, and tests for the whole project in one pass.
    ///
    /// This is a project-wide *operation*, not a queue: per-component
    /// `TODOS.yaml` queues stay the reviewed authority, and no task is
    /// created, moved, or completed here. With `--fix`, the project's
    /// own tools run first — `cargo clippy --fix`, then `cargo fmt` —
    /// in one staged pass over every component's `src/` and `tests/`.
    /// Intent documents (`REQUIREMENTS.md`, `CONTRACT.md`, `DESIGN.md`,
    /// `TODOS.yaml`) are never touched; a failure that can only be fixed
    /// by changing intent needs a component task. A green run records
    /// the result against unchanged inputs, so completed tasks in
    /// components that have not changed need no further work and can be
    /// expedited first.
    Verify {
        /// Project directory; defaults to the nearest Kvist project at or
        /// above the current directory.
        #[arg(value_name = "PROJECT_DIR")]
        path: Option<PathBuf>,
        /// Apply the project's own lint and format fixes (clippy first,
        /// then fmt) before rechecking. Never schedules model work and
        /// never edits tests to make them pass.
        #[arg(long)]
        fix: bool,
        /// After the mechanical fixers, run one bounded
        /// cross-component repair session for a stage that is still
        /// red: whole-workspace source and test write access (including
        /// the external blackbox suites), intent read-only. A fix that
        /// needs intent, a public API, or a dependency is escalated and
        /// staged as a component task instead. Implies `--fix`.
        #[arg(long)]
        cross_component: bool,
        /// Which tests the test stage runs. `unit` runs only the
        /// `#[cfg(test)]` modules inside `src/` (whitebox, in-crate);
        /// `integration` runs only integration-target files (`tests/`
        /// inside a component, plus the external blackbox
        /// `tests/<member>/` suites); `both` runs each exactly once.
        /// Defaults to `both`.
        #[arg(long, value_enum, default_value_t = VerifyTestsArgument::default())]
        tests: VerifyTestsArgument,
    },
    /// Diagnose or recover retained workflow state.
    Recover {
        #[arg(
            value_name = "COMPONENT_DIR",
            required_unless_present = "all",
            conflicts_with = "all"
        )]
        component_dir: Option<PathBuf>,
        /// Preview batch recovery across the project: reconcile each
        /// retained run and return unfinished tasks to ready. Stale
        /// component operation locks (dead owners) are released
        /// automatically; live locks are left alone.
        #[arg(long)]
        all: bool,
        /// Apply the exact project-wide recovery preview.
        #[arg(
            long,
            value_name = "SHA256",
            requires = "all",
            conflicts_with = "component_dir"
        )]
        approve: Option<String>,
        /// Approve the recovery just shown, without asking (scripts).
        #[arg(long, short = 'y', alias = "assume-yes", conflicts_with = "approve")]
        yes: bool,
        #[command(subcommand)]
        command: Option<RecoveryCommand>,
    },
    /// Recover artifacts with backups, without removing tasks.
    Repair {
        /// Project directory; defaults to the nearest Kvist project at or
        /// above the current directory.
        #[arg(value_name = "PROJECT_DIR")]
        path: Option<PathBuf>,
        /// Preview without changing artifacts or creating backups.
        #[arg(long)]
        dry_run: bool,
        /// Explicitly request default salvage planning; destructive changes require approval.
        #[arg(long, default_value_t = true)]
        salvage: bool,
        /// Propose a native draft; existing task queues must be provably empty.
        #[arg(long, value_name = "PATH")]
        reset: Vec<PathBuf>,
        /// Propose fresh drafts and archive workflow state only when no tasks would be lost.
        #[arg(long)]
        clean_slate: bool,
        /// Apply the exact displayed proposal, bound to its inputs and changes.
        #[arg(long, value_name = "SHA256")]
        approve: Option<String>,
        /// Alternate private backup storage when the default is unusable.
        #[arg(long, value_name = "PATH")]
        backup_dir: Option<PathBuf>,
        /// Component tree for a reset configuration; defaults to ".".
        #[arg(long, value_name = "PATH")]
        component_root: Option<PathBuf>,
        /// Stage bounded tool-free recovery with this native shared-registry profile.
        #[arg(long, value_name = "PROFILE")]
        ai: Option<String>,
        /// New AI staging file, or a frozen proposal to preview/apply without inference.
        #[arg(long, value_name = "PATH")]
        proposal: Option<PathBuf>,
    },
    /// Reverse-discover and generate Kvist artifacts from an existing implementation.
    ReverseDiscover {
        /// Path to the existing implementation directory.
        #[arg(value_name = "PATH")]
        path: PathBuf,
    },
    /// Execute a custom prompt under supervision.
    Prompt {
        /// Custom prompt text. Conflicts with --file and --editor.
        #[arg(value_name = "PROMPT", conflicts_with_all = ["file", "editor", "task"])]
        prompt: Option<String>,
        /// Read the prompt from a UTF-8 file; use `-` for standard input.
        /// Read operator-authored text from stdin (`-`); files are not attached.
        #[arg(short, long, value_name = "-", conflicts_with_all = ["prompt", "editor", "task"])]
        file: Option<PathBuf>,
        /// Author the prompt in VISUAL, EDITOR, or vi.
        #[arg(long, conflicts_with_all = ["prompt", "file", "task"])]
        editor: bool,
        /// Author and review a prompt seeded from a task's context.
        #[arg(long, value_name = "TASK_ID")]
        task: Option<String>,
        /// The role profile context to use (developer, architect, security-reviewer).
        #[arg(long, default_value = "developer")]
        role: String,
        /// Select one configured model from the chosen role for this prompt.
        #[arg(long, value_name = "NAME")]
        model: Option<String>,
        /// Apply a supported reasoning effort through the selected command template.
        #[arg(long, value_enum)]
        reasoning_effort: Option<ReasoningEffortArgument>,
        /// Run the agent on the host, bypassing the Bubblewrap sandbox. Meaningful
        /// only for interactive execution (the terminal shell shows the
        /// host-execution warning); non-interactive headless execution is
        /// sandbox-only and rejects this flag. Never the default.
        #[arg(long)]
        allow_host_execution: bool,
        /// Allow the agent to work across multiple model turns. Meaningful only with
        /// --allow-host-execution, where host execution is single-turn by default;
        /// sandboxed work is multi-turn by default.
        #[arg(long)]
        multi_turn: bool,
    },
    /// Answer "where do I stand?": project and component states, task
    /// progress, and the exact next action for anything that needs it.
    /// Defaults to the human-friendly report; `--format text|json` gives
    /// the stable report forms for scripts.
    #[command(visible_alias = "overview")]
    Status {
        /// Component to summarize, or a project directory to inspect.
        /// Literal `.` selects the root component.
        #[arg(value_name = "COMPONENT_DIR")]
        path: Option<PathBuf>,
        /// Explicit project directory; otherwise find the nearest Kvist project.
        #[arg(long, value_name = "PROJECT_DIR")]
        project: Option<PathBuf>,
        /// Show full details instead of the compact project table.
        #[arg(long)]
        details: bool,
        /// Report representation: human overview (default), stable text, or JSON.
        #[arg(long, value_enum, default_value_t = status::StatusFormat::Overview)]
        format: status::StatusFormat,
        /// Show only requirements, contract, and design artifacts plus revalidation details.
        #[arg(long)]
        only_documents: bool,
        /// Filter report to show only implementation artifacts (IMPL.md).
        #[arg(long)]
        only_impls: bool,
        /// Show non-current components and current components with incomplete tasks.
        #[arg(long)]
        unfinished: bool,
    },
    /// Select or transition component tasks.
    Task {
        /// Task operation to execute from the current project root.
        #[command(subcommand)]
        command: TaskCommand,
    },
    /// Inspect, discuss, stage and deterministically apply human decisions.
    Decision {
        /// Explicit component, editable when prefilled by the shell.
        #[arg(value_name = "COMPONENT_DIR")]
        component_dir: PathBuf,
        #[command(subcommand)]
        command: Option<task_commands::decisions::Action>,
    },
    /// Create, validate, or accept component intent documents.
    Component {
        /// Component-document operation to execute.
        #[command(subcommand)]
        command: ComponentCommand,
    },
    /// Manage Forma architectural proposals in `.kvist/proposals/RFC-XXXX/`.
    Proposal {
        /// Forma proposal lifecycle operation to execute.
        #[command(subcommand)]
        command: ProposalCommand,
    },
    /// Manage AI agent model profiles and role assignments.
    Agent {
        /// Agent setup/management operation to execute.
        #[command(subcommand)]
        command: AgentCommand,
    },
    /// Run ready work; shorthand for `task run`.
    Run(RunArguments),
    #[command(flatten)]
    Utility(UtilityCommand),
    /// Generate shell completion scripts on stdout.
    Completions {
        /// Target shell for completion generation.
        #[arg(value_name = "SHELL", value_enum)]
        shell: SupportedShell,
    },
    /// Guided help: the 30-second tour, or one of the concepts, lifecycle, or
    /// task-states topics.
    Help {
        /// Help topic; omitted renders the guided tour.
        #[arg(value_name = "TOPIC", value_enum)]
        topic: Option<HelpTopic>,
    },
    /// Apply one staged authoring effect inside the effect sandbox.
    ///
    /// Internal effect-applier entry point, invoked by the supervised effect
    /// loop from inside the sandbox against a read-only staged-intent mount.
    /// It is hidden from help because it is not part of the interactive CLI.
    #[command(hide = true)]
    AuthoringApply {
        /// Component directory the effect destination is relative to.
        #[arg(long, value_name = "COMPONENT_DIR")]
        component: PathBuf,
        /// Read-only staged intent file to apply.
        #[arg(long, value_name = "INTENT_FILE")]
        intent_file: PathBuf,
        /// Restrict effects to immediate files in the contract suite.
        #[arg(long)]
        flat_suite: bool,
    },
}

/// Supported shells for shell completion generation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
#[clap(rename_all = "lower")]
pub enum SupportedShell {
    Bash,
    Zsh,
    Fish,
    Powershell,
}

impl From<SupportedShell> for clap_complete::Shell {
    fn from(shell: SupportedShell) -> Self {
        match shell {
            SupportedShell::Bash => Self::Bash,
            SupportedShell::Zsh => Self::Zsh,
            SupportedShell::Fish => Self::Fish,
            SupportedShell::Powershell => Self::PowerShell,
        }
    }
}

/// Forma proposal lifecycle operations.
#[derive(Debug, Subcommand)]
pub enum ProposalCommand {
    /// Create a new Forma draft proposal under `.kvist/proposals/RFC-XXXX/`.
    New {
        /// Proposal title.
        #[arg(value_name = "TITLE")]
        title: String,
        /// Proposal classification.
        #[arg(long, value_enum, default_value_t = crate::forma::ProposalKind::DirectionChange)]
        kind: crate::forma::ProposalKind,
        /// Target component path(s); repeat for multi-component proposals.
        #[arg(long = "target", value_name = "COMPONENT")]
        targets: Vec<String>,
        /// Optional explicit canonical ID (`RFC-NNNN`).
        #[arg(long, value_name = "RFC-NNNN")]
        id: Option<String>,
        /// Project directory override.
        #[arg(long, value_name = "PROJECT_DIR")]
        project: Option<PathBuf>,
    },
    /// List Forma proposals with live drift status.
    List {
        /// Filter by governance status.
        #[arg(long, value_enum)]
        status: Option<crate::forma::ProposalStatus>,
        /// Filter by target component.
        #[arg(long, value_name = "COMPONENT")]
        component: Option<String>,
        /// Include closed/terminal proposals (`delivered`, `rejected`, `withdrawn`, `superseded`).
        #[arg(long)]
        all: bool,
        /// Project directory override.
        #[arg(long, value_name = "PROJECT_DIR")]
        project: Option<PathBuf>,
    },
    /// Show a Forma proposal's metadata, reviews, drift status, and narrative.
    Show {
        /// Canonical proposal ID (`RFC-NNNN`).
        #[arg(value_name = "ID")]
        id: String,
        /// Project directory override.
        #[arg(long, value_name = "PROJECT_DIR")]
        project: Option<PathBuf>,
    },
    /// Reconcile direct edits to `proposal.md` into a new user-authored revision.
    Sync {
        /// Canonical proposal ID (`RFC-NNNN`).
        #[arg(value_name = "ID")]
        id: String,
        /// Optional updated proposal title.
        #[arg(long)]
        title: Option<String>,
        /// Optional updated target component list.
        #[arg(long = "target", value_name = "COMPONENT")]
        targets: Vec<String>,
        /// Project directory override.
        #[arg(long, value_name = "PROJECT_DIR")]
        project: Option<PathBuf>,
    },
    /// Adopt an external Markdown file as a new proposal or a new revision.
    Import {
        /// Path to the external Markdown file (never modified).
        #[arg(value_name = "FILE")]
        file: PathBuf,
        /// Import as a new revision of an existing proposal ID (`RFC-NNNN`).
        #[arg(long, value_name = "ID")]
        into: Option<String>,
        /// Proposal title (optional if Markdown starts with `# Heading`).
        #[arg(long)]
        title: Option<String>,
        /// Proposal classification (used when creating a new proposal).
        #[arg(long, value_enum, default_value_t = crate::forma::ProposalKind::DirectionChange)]
        kind: crate::forma::ProposalKind,
        /// Target component path(s).
        #[arg(long = "target", value_name = "COMPONENT")]
        targets: Vec<String>,
        /// Project directory override.
        #[arg(long, value_name = "PROJECT_DIR")]
        project: Option<PathBuf>,
    },
    /// Freeze a zero-drift draft (`draft` -> `in_review`) for advisory review.
    Submit {
        /// Canonical proposal ID (`RFC-NNNN`).
        #[arg(value_name = "ID")]
        id: String,
        /// Project directory override.
        #[arg(long, value_name = "PROJECT_DIR")]
        project: Option<PathBuf>,
    },
    /// Record an advisory review receipt bound to the exact `(revision, digest)`.
    Review {
        /// Canonical proposal ID (`RFC-NNNN`).
        #[arg(value_name = "ID")]
        id: String,
        /// Reviewer role.
        #[arg(long, value_enum)]
        role: crate::forma::ReviewRole,
        /// Reviewer identity or profile name.
        #[arg(long, default_value = "operator")]
        reviewer: String,
        /// Nonbinding advisory verdict.
        #[arg(long, value_enum, default_value_t = crate::forma::ReviewVerdict::Ready)]
        verdict: crate::forma::ReviewVerdict,
        /// Number of recorded findings.
        #[arg(long, default_value_t = 0)]
        findings: u32,
        /// Optional concise review summary.
        #[arg(long)]
        summary: Option<String>,
        /// Project directory override.
        #[arg(long, value_name = "PROJECT_DIR")]
        project: Option<PathBuf>,
    },
    /// Operator-only acceptance of proposal direction bound to `(revision, digest)`.
    Accept {
        /// Canonical proposal ID (`RFC-NNNN`).
        #[arg(value_name = "ID")]
        id: String,
        /// Exact proposal revision being accepted.
        #[arg(long)]
        revision: u32,
        /// Exact canonical subject digest (`sha256:...`).
        #[arg(long)]
        digest: String,
        /// Operator rationale for accepting direction.
        #[arg(long)]
        rationale: String,
        /// Optional explicit exception rationale.
        #[arg(long)]
        exception: Option<String>,
        /// Project directory override.
        #[arg(long, value_name = "PROJECT_DIR")]
        project: Option<PathBuf>,
    },
    /// Operator-only rejection of proposal direction (immutable archive).
    Reject {
        /// Canonical proposal ID (`RFC-NNNN`).
        #[arg(value_name = "ID")]
        id: String,
        /// Exact proposal revision being rejected.
        #[arg(long)]
        revision: u32,
        /// Exact canonical subject digest (`sha256:...`).
        #[arg(long)]
        digest: String,
        /// Operator rationale for rejecting direction.
        #[arg(long)]
        rationale: String,
        /// Project directory override.
        #[arg(long, value_name = "PROJECT_DIR")]
        project: Option<PathBuf>,
    },
    /// Operator-only withdrawal of an active proposal (immutable archive).
    Withdraw {
        /// Canonical proposal ID (`RFC-NNNN`).
        #[arg(value_name = "ID")]
        id: String,
        /// Operator rationale for withdrawing.
        #[arg(long)]
        rationale: String,
        /// Project directory override.
        #[arg(long, value_name = "PROJECT_DIR")]
        project: Option<PathBuf>,
    },
    /// Operator-only superseding of an accepted proposal by a newer accepted proposal.
    Supersede {
        /// Proposal ID being superseded (`RFC-NNNN`).
        #[arg(value_name = "ID")]
        id: String,
        /// Accepted successor proposal ID (`RFC-YYYY`).
        #[arg(long, value_name = "RFC-YYYY")]
        by: String,
        /// Operator rationale for superseding.
        #[arg(long)]
        rationale: String,
        /// Project directory override.
        #[arg(long, value_name = "PROJECT_DIR")]
        project: Option<PathBuf>,
    },
    /// Operator-only closure marking an accepted proposal delivered (immutable archive).
    Close {
        /// Canonical proposal ID (`RFC-NNNN`).
        #[arg(value_name = "ID")]
        id: String,
        /// Verification and closure summary.
        #[arg(long)]
        summary: String,
        /// Project directory override.
        #[arg(long, value_name = "PROJECT_DIR")]
        project: Option<PathBuf>,
    },
}

/// Component intent-document operations.
#[derive(Debug, Subcommand)]
pub enum ComponentCommand {
    /// Create REQUIREMENTS.md, CONTRACT.md, and DESIGN.md templates.
    New {
        /// Component directory that will contain the generated documents.
        #[arg(value_name = "COMPONENT_DIR")]
        component_dir: PathBuf,
    },
    /// Validate a component's three intent documents.
    ///
    /// Give more than one COMPONENT_DIR to validate each in turn; the
    /// command fails only when every named component was checked.
    Validate {
        /// Component directories containing the documents; defaults to
        /// the component containing the current directory.
        #[arg(value_name = "COMPONENT_DIR")]
        component_dirs: Vec<PathBuf>,
    },
    /// Accept the component's intent documents: structurally validate them and
    /// record their revisions in TODOS.yaml as the new baseline.
    ///
    /// Give more than one COMPONENT_DIR to accept each in turn; the
    /// command fails only when every named component was checked.
    Accept {
        /// Component directories containing the intent documents; defaults
        /// to the component containing the current directory.
        #[arg(value_name = "COMPONENT_DIR")]
        component_dirs: Vec<PathBuf>,
        /// Create a local Git commit containing exactly the accepted changes.
        #[arg(long)]
        commit: bool,
        /// Explicit commit message when --commit is used.
        #[arg(long)]
        message: Option<String>,
        /// Acknowledge the exact receipt ID printed by component review.
        #[arg(long, value_name = "RECEIPT_ID", conflicts_with = "review_exception")]
        review_ack: Option<String>,
        /// Record an explicit exception for this bundle instead of a review.
        #[arg(long, value_name = "REASON")]
        review_exception: Option<String>,
    },
    /// (Re)perform the isolated index commit for a pending acceptance.
    ///
    /// Use this when `component accept --commit` recorded the acceptance but
    /// the Git commit could not be created; the pending state is reported in
    /// that failure message.
    Commit {
        /// Unique identifier of the pending acceptance state.
        #[arg(value_name = "ACCEPTANCE_ID")]
        acceptance_id: String,
    },
    /// Run a bounded advisory review of the component's intent bundle.
    ///
    /// Reviews REQUIREMENTS.md, CONTRACT.md, DESIGN.md, and the canonical
    /// task definition projection from TODOS.yaml. Includes ROOT_CONTRACT.md
    /// and the immediate parent CONTRACT.md as bounded context. Writes a
    /// versioned receipt to .kvist/reviews/ and returns the report.
    ///
    /// Review findings are nonbinding; no severity threshold blocks acceptance.
    Review {
        /// Component directory containing the intent documents; defaults to
        /// the component containing the current directory.
        #[arg(value_name = "COMPONENT_DIR")]
        component_dir: Option<PathBuf>,
    },
}

/// Explicit human disposition for a task attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, ValueEnum)]
pub enum FinalizeDispositionArgument {
    /// Accepted attempt; the `Default` placeholder for parsed forms.
    #[default]
    Accept,
    Block,
    /// Discard the attempt's effects and return the task to pending.
    Reset,
}

/// Role assignment operations for model profiles.
#[derive(Debug, Subcommand)]
pub enum AgentRoleCommand {
    /// List current role assignments and available model profiles.
    List,
    /// Assign a model profile to a role.
    Set {
        /// Role to assign: developer, architect, or security-reviewer.
        #[arg(value_name = "ROLE")]
        role: String,
        /// Name of the model profile to assign.
        #[arg(value_name = "MODEL_NAME")]
        model: String,
        /// Optional thinking effort for this role: none, minimal, low, medium, high, xhigh, max.
        #[arg(long, value_name = "EFFORT")]
        thinking_effort: Option<String>,
        /// Remove only this role's effort override, inheriting the profile baseline.
        #[arg(long, conflicts_with = "thinking_effort")]
        inherit_effort: bool,
        /// Refuse a stale inspected role-configuration revision.
        #[arg(long, value_name = "DIGEST")]
        expected_revision: Option<String>,
        /// Pin the selected model definition's source without changing that source.
        #[arg(long, value_name = "PATH", requires = "profile_revision")]
        profile_source: Option<PathBuf>,
        #[arg(long, value_name = "DIGEST", requires = "profile_source")]
        profile_revision: Option<String>,
        /// Update global user configuration instead of project configuration.
        #[arg(long)]
        global: bool,
    },
    /// Clear role assignment(s).
    Clear {
        /// Role to clear: developer, architect, or security-reviewer.
        #[arg(value_name = "ROLE", required_unless_present = "all")]
        role: Option<String>,
        /// Clear assignments for all roles.
        #[arg(long)]
        all: bool,
        /// Update global user configuration instead of project configuration.
        #[arg(long)]
        global: bool,
        /// Refuse a stale inspected configuration before clearing its binding.
        #[arg(long, value_name = "DIGEST")]
        expected_revision: Option<String>,
    },
}

/// Agent setup, profile management, and role assignment operations.
#[derive(Debug, Subcommand)]
pub enum AgentCommand {
    /// Discover, qualify, and save a new model profile (interactive wizard).
    Setup {
        /// Save a profile even when mandatory live qualification fails.
        #[arg(long)]
        force: bool,
    },
    /// List configured model profiles and their role assignments.
    List,
    /// Inspect model metadata without executing commands or contacting providers.
    Show {
        #[arg(value_name = "MODEL_NAME")]
        name: String,
        /// Explicit source overlay; otherwise use the effective configuration.
        #[arg(long, value_name = "PATH")]
        registry: Option<PathBuf>,
    },
    /// Enable a definition in an explicitly acknowledged registry source.
    Enable {
        #[arg(value_name = "MODEL_NAME")]
        name: String,
        #[arg(long, value_name = "PATH")]
        registry: PathBuf,
        #[arg(long, value_name = "DIGEST")]
        expected_revision: String,
        /// Explicitly acknowledge user scope (the registry path remains exact).
        #[arg(long)]
        global: bool,
    },
    /// Disable an unreferenced definition in an acknowledged registry source.
    Disable {
        #[arg(value_name = "MODEL_NAME")]
        name: String,
        #[arg(long, value_name = "PATH")]
        registry: PathBuf,
        #[arg(long, value_name = "DIGEST")]
        expected_revision: String,
        #[arg(long)]
        global: bool,
    },
    /// Remove configured model profile(s).
    Remove {
        /// Name of the model profile to remove.
        #[arg(value_name = "MODEL_NAME", required_unless_present = "all")]
        name: Option<String>,
        /// Remove all configured model profiles and reset agent configuration.
        #[arg(long)]
        all: bool,
        /// Remove from global user configuration instead of project configuration.
        #[arg(long)]
        global: bool,
        /// Acknowledge the exact registry source to edit, not a local role alias.
        #[arg(
            long,
            value_name = "PATH",
            conflicts_with = "all",
            requires = "expected_revision"
        )]
        registry: Option<PathBuf>,
        /// Exact revision displayed by `agent show`; mandatory for registry edits.
        #[arg(long, value_name = "DIGEST", conflicts_with = "all")]
        expected_revision: Option<String>,
    },
    /// Live-verify that configured model profiles are reachable and working.
    Check {
        /// Check profiles in the global user configuration instead of the project configuration.
        #[arg(long)]
        global: bool,
    },
    /// Manage role bindings to model profiles (list, set, clear).
    Role {
        #[command(subcommand)]
        command: Option<AgentRoleCommand>,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum ReasoningEffortArgument {
    None,
    Minimal,
    Low,
    Medium,
    High,
    Xhigh,
    Max,
}

impl From<ReasoningEffortArgument> for sav::ReasoningEffort {
    fn from(value: ReasoningEffortArgument) -> Self {
        match value {
            ReasoningEffortArgument::None => Self::None,
            ReasoningEffortArgument::Minimal => Self::Minimal,
            ReasoningEffortArgument::Low => Self::Low,
            ReasoningEffortArgument::Medium => Self::Medium,
            ReasoningEffortArgument::High => Self::High,
            ReasoningEffortArgument::Xhigh => Self::Xhigh,
            ReasoningEffortArgument::Max => Self::Max,
        }
    }
}

/// Task selection and state-transition operations.
#[derive(Debug, Subcommand)]
pub enum TaskCommand {
    /// Draft and review new component work; scheduling requires separate approval.
    Plan {
        #[arg(value_name = "COMPONENT_DIR")]
        component_dir: PathBuf,
        /// Describe the desired result for the architect model.
        #[arg(long, required_unless_present = "import", conflicts_with = "import")]
        idea: Option<String>,
        /// Read a manually prepared v1 JSON work-item draft.
        #[arg(long, value_name = "FILE")]
        import: Option<PathBuf>,
        /// Deliberately skip advisory review for this exact plan.
        #[arg(long, value_name = "REASON")]
        review_exception: Option<String>,
    },
    /// Schedule one reviewed plan using its exact approval; do not run it.
    Apply {
        #[arg(value_name = "COMPONENT_DIR")]
        component_dir: PathBuf,
        plan_id: String,
        #[arg(long, value_name = "SHA256")]
        approve: String,
    },
    /// Print the first ready task without changing durable state.
    ///
    /// Give more than one COMPONENT_DIR to report the next ready task of
    /// each, in the order given. With no COMPONENT_DIR from the project
    /// root, every discovered component's next task is reported.
    Next {
        /// Component directories; defaults to the component containing
        /// the current directory.
        #[arg(value_name = "COMPONENT_DIR")]
        component_dirs: Vec<PathBuf>,
    },
    /// Persist one legal task status transition and audit attempt.
    ///
    /// Form: `kvist task transition [COMPONENT_DIR] TASK_ID... STATUS`
    /// where COMPONENT_DIR defaults to the component containing the
    /// current directory. Several task IDs transition to the same status,
    /// in the order given; each is audited separately and the first
    /// failure stops the rest.
    Transition {
        /// Optional component directory, then TASK_ID... and STATUS.
        #[arg(value_name = "ARG", num_args = 0..)]
        args: Vec<String>,
        /// Resolved component directory (filled during normalization).
        #[arg(skip)]
        component_dir: Option<PathBuf>,
        /// Task IDs (the trailing positional arguments before STATUS).
        #[arg(skip)]
        task_ids: Vec<String>,
        /// Requested durable task status.
        #[arg(skip)]
        status: TaskStatusArgument,
        /// Required nonblank explanation when STATUS is `blocked` or `awaiting-decision`.
        #[arg(long)]
        reason: Option<String>,
        #[doc(hidden)]
        #[arg(skip)]
        _unparsed: std::marker::PhantomData<()>,
    },
    /// Run an external AI agent to execute a task, tracking progress and token usage.
    ///
    /// One or more exact public TASK_IDs run all remaining phases of each
    /// named task in queue order. Phase IDs are not selectors. Without a
    /// task ID, execute ready tasks continuously with the configured
    /// checkpoint policy. One or more COMPONENT_DIRs run only those
    /// components' ready work. `--stop-after-one` stops after the first
    /// task actually executed. Decisions hold dependent work, not
    /// independent ready tasks. No confirmation is needed.
    Run(RunArguments),
    /// View the raw execution log of an agent task attempt.
    ///
    /// Form: `kvist task log [COMPONENT_DIR] TASK_ID [PHASE]` where
    /// COMPONENT_DIR defaults to the component containing the current
    /// directory. Without PHASE, the most recent attempt's log is
    /// shown; with PHASE (a queue phase id, e.g.
    /// `verification-syntax-recovery-write-tests`), that phase's most
    /// recent log is shown instead.
    Log {
        /// Optional component directory, then TASK_ID, then PHASE.
        #[arg(value_name = "ARG", num_args = 0..=3)]
        args: Vec<String>,
        /// Resolved component directory (filled during normalization).
        #[arg(skip)]
        component_dir: Option<PathBuf>,
        /// Queue-local task identifier.
        #[arg(skip)]
        task_id: String,
        /// Optional phase id selecting one attempt's log.
        #[arg(skip)]
        phase: Option<String>,
        #[doc(hidden)]
        #[arg(skip)]
        _unparsed: std::marker::PhantomData<()>,
    },
    /// Replay an agent execution session from a structured JSONL journal file.
    Replay {
        /// Path to the session JSONL journal file.
        #[arg(value_name = "SESSION_JSONL")]
        session_file: PathBuf,
        /// Maximum turn to step through (optional).
        #[arg(long)]
        max_turns: Option<usize>,
    },
    /// Approve the current test-command policy.
    ApprovePolicy {
        /// Project directory; defaults to the nearest Kvist project at or
        /// above the current directory.
        #[arg(value_name = "PROJECT_DIR")]
        path: Option<PathBuf>,
    },
    /// Unlock a locked component directory.
    Unlock {
        /// Component directory; defaults to the component containing the
        /// current directory.
        #[arg(value_name = "COMPONENT_DIR")]
        component_dir: Option<PathBuf>,
        /// Force unlocking without prompting for confirmation.
        #[arg(long)]
        force: bool,
    },
    /// Reconcile one fenced attempt only when durable host evidence proves no execution began.
    ///
    /// Form: `kvist task recover [COMPONENT_DIR] TASK_ID ATTEMPT_ID
    /// --disposition execution-did-not-start` where COMPONENT_DIR defaults to
    /// the component containing the current directory.
    Recover {
        /// Optional component directory, then TASK_ID and ATTEMPT_ID.
        #[arg(value_name = "ARG", num_args = 0..=3)]
        args: Vec<String>,
        /// Resolved component directory (filled during normalization).
        #[arg(skip)]
        component_dir: Option<PathBuf>,
        /// Queue-local task identifier.
        #[arg(skip)]
        task_id: String,
        /// Stable identity of the fenced attempt.
        #[arg(skip)]
        attempt_id: String,
        /// Explicit human disposition for the exact fenced attempt.
        #[arg(long, value_enum)]
        disposition: RecoveryDispositionArgument,
        #[doc(hidden)]
        #[arg(skip)]
        _unparsed: std::marker::PhantomData<()>,
    },
    /// Finalize a completed task attempt with explicit human disposition.
    ///
    /// Form: `kvist task finalize [COMPONENT_DIR] TASK_ID ATTEMPT_ID
    /// accept|block|reset` where COMPONENT_DIR defaults to the component
    /// containing the current directory.
    Finalize {
        /// Optional component directory, then TASK_ID, ATTEMPT_ID, and
        /// DISPOSITION.
        #[arg(value_name = "ARG", num_args = 0..=4)]
        args: Vec<String>,
        /// Resolved component directory (filled during normalization).
        #[arg(skip)]
        component_dir: Option<PathBuf>,
        /// Queue-local task identifier.
        #[arg(skip)]
        task_id: String,
        /// Stable identity of the completed attempt.
        #[arg(skip)]
        attempt_id: String,
        /// Explicit human disposition for the exact completed attempt.
        #[arg(skip)]
        disposition: FinalizeDispositionArgument,
        /// Create a local Git commit containing exactly the accepted changes.
        #[arg(long)]
        commit: bool,
        /// Required nonblank blocker explanation only when DISPOSITION is `block`.
        #[arg(long)]
        reason: Option<String>,
        #[doc(hidden)]
        #[arg(skip)]
        _unparsed: std::marker::PhantomData<()>,
    },
}

/// The limited recovery disposition supported by the pre-spawn recovery tier.
#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum RecoveryDispositionArgument {
    ExecutionDidNotStart,
}

/// Command-line spelling of a queue task status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, ValueEnum)]
pub enum TaskStatusArgument {
    /// Initial queue state; the `Default` placeholder for parsed forms.
    #[default]
    Pending,
    InProgress,
    Blocked,
    AwaitingDecision,
    Completed,
}

/// Command-line spelling of the `kvist verify` test selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, ValueEnum)]
pub enum VerifyTestsArgument {
    /// Unit tests only: the `#[cfg(test)]` modules inside `src/`.
    Unit,
    /// Integration tests only: integration-target files, including
    /// the external blackbox `tests/<member>/` suites.
    Integration,
    /// Unit and integration tests. The default.
    #[default]
    Both,
}

impl From<VerifyTestsArgument> for task_commands::verify::TestSelection {
    fn from(selection: VerifyTestsArgument) -> Self {
        match selection {
            VerifyTestsArgument::Unit => Self::UnitOnly,
            VerifyTestsArgument::Integration => Self::IntegrationOnly,
            VerifyTestsArgument::Both => Self::Both,
        }
    }
}

impl From<TaskStatusArgument> for TaskStatus {
    fn from(status: TaskStatusArgument) -> Self {
        match status {
            TaskStatusArgument::Pending => Self::Pending,
            TaskStatusArgument::InProgress => Self::InProgress,
            TaskStatusArgument::Blocked => Self::Blocked,
            TaskStatusArgument::AwaitingDecision => Self::AwaitingDecision,
            TaskStatusArgument::Completed => Self::Completed,
        }
    }
}

/// Successful command output written by the binary at the process boundary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandOutput {
    text: String,
    native: bool,
}

impl CommandOutput {
    pub(crate) fn json(value: serde_json::Value) -> Self {
        Self {
            text: value.to_string(),
            native: true,
        }
    }

    pub(crate) fn message(message: impl Into<String>) -> Self {
        Self {
            text: message.into(),
            native: false,
        }
    }

    pub(crate) fn none() -> Self {
        Self::message("")
    }

    /// Returns whether dispatch produced no response to write.
    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// Writes the response to stdout. Explicit machine output stays native;
    /// human output is rendered by Blad.
    ///
    /// # Errors
    ///
    /// Propagates output and rendering errors.
    pub fn print(&self) -> io::Result<()> {
        if self.is_empty() {
            return Ok(());
        }
        if self.native {
            writeln!(io::stdout().lock(), "{}", self.text)
        } else {
            blad::presentation::write_stdout(&self.text, crate::bark::response::MARKDOWN_FIELDS)
        }
    }
}

impl std::fmt::Display for CommandOutput {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.text)
    }
}

/// Executes a parsed command.
///
/// This dispatch layer deliberately contains no process handling; callers can
/// test command behavior and choose how errors are presented.
pub fn execute(command: Option<Command>, json: bool) -> Result<CommandOutput> {
    let command = command.map(normalize_run_alias);
    let json_agent_command = if json {
        match &command {
            Some(Command::Agent { command }) => Some(match command {
                AgentCommand::Show { .. } => "agent-show",
                AgentCommand::Enable { .. } => "agent-enable",
                AgentCommand::Disable { .. } => "agent-disable",
                AgentCommand::Remove { .. } => "agent-remove",
                AgentCommand::Role { command } => match command {
                    Some(AgentRoleCommand::Set { .. }) => "agent-role-set",
                    Some(AgentRoleCommand::Clear { .. }) => "agent-role-clear",
                    _ => "agent-role-list",
                },
                AgentCommand::List => "agent-list",
                AgentCommand::Setup { .. } => "agent-setup",
                AgentCommand::Check { .. } => "agent-check",
            }),
            _ => None,
        }
    } else {
        None
    };
    let native = json
        || matches!(
            &command,
            Some(Command::Completions { .. } | Command::AuthoringApply { .. })
                | Some(Command::Utility(UtilityCommand::Cd { .. }))
                | Some(Command::Status {
                    format: status::StatusFormat::Text | status::StatusFormat::Json,
                    ..
                })
        );
    let title = match &command {
        Some(Command::Status { .. }) | None => "Project Status",
        Some(Command::Doctor { .. }) => "Project Inspection",
        Some(Command::Validate { .. }) => "Artifact Validation",
        Some(Command::Verify { .. }) => "Project Verification",
        Some(Command::Tree { .. }) => "Component Tree",
        Some(Command::Help { .. }) => "Kvist Help",
        Some(Command::Task { .. }) => "Task Result",
        Some(Command::Component { .. }) => "Component Result",
        Some(Command::Proposal { .. }) => "Forma Proposal",
        Some(Command::Decision { .. }) => "Decision",
        Some(Command::Repair { .. }) => "Artifact Recovery",
        Some(Command::Recover { .. }) => "Run Recovery",
        Some(Command::Agent { .. }) => "Agent Configuration",
        _ => "Kvist",
    };
    let literal_format = match &command {
        Some(Command::Tree { .. } | Command::Help { .. }) => Some("text"),
        Some(Command::Task {
            command: TaskCommand::Log { .. },
        }) => Some("log"),
        _ => None,
    };
    let output = execute_raw(command, json).map_err(|error| {
        if let Some(command) = json_agent_command {
            KvistError::JsonCommandFailure {
                output: serde_json::json!({
                    "status": "error", "command": command, "error": error.to_string(),
                })
                .to_string(),
            }
        } else {
            error
        }
    })?;
    if native
        || output.is_empty()
        || (literal_format.is_none()
            && (output.text.starts_with("# ")
                || blad::presentation::json_value(&output.text).is_some()))
    {
        return Ok(CommandOutput { native, ..output });
    }
    let body = literal_format.map_or_else(
        || crate::presentation::legacy_report(&output.text),
        |format| crate::presentation::fence(&output.text, format),
    );
    Ok(CommandOutput::message(crate::presentation::document(
        title, &body,
    )))
}

pub(crate) fn execute_for_shell(cli: Cli) -> Result<CommandOutput> {
    match cli.command {
        Some(Command::Status {
            path,
            project,
            format: status::StatusFormat::Overview,
            details: false,
            only_documents: false,
            only_impls: false,
            unfinished,
        }) if !cli.json => Ok(CommandOutput::json(json!({
            "status": "success",
            "command": "status",
            "report": compact_status(path.as_deref(), project.as_deref(), unfinished)?,
        }))),
        command => execute(command, true),
    }
}

fn compact_status(path: Option<&Path>, project: Option<&Path>, unfinished: bool) -> Result<String> {
    let (inspection, scoped) = inspect_status(path, project)?;
    let explicit_project = project.is_some() || path.is_some_and(|p| !scoped || p.is_absolute());
    Ok(crate::status_markdown::render_summary(
        &inspection,
        unfinished,
        scoped,
        explicit_project,
    ))
}

fn validation_output(
    path: Option<&Path>,
    component: Option<&Path>,
    json: bool,
) -> Result<CommandOutput> {
    let inspection = inspect_named(path, component, false)?;
    let report = crate::validate::validate(&inspection, component.is_some())?;
    let output = if json {
        report.to_json()
    } else {
        report.to_markdown()
    };
    if report.is_valid() {
        Ok(CommandOutput::message(output))
    } else {
        Err(KvistError::JsonCommandFailure { output })
    }
}

fn execute_raw(command: Option<Command>, json: bool) -> Result<CommandOutput> {
    let Some(command) = command else {
        return bare_invocation(json);
    };
    // The in-sandbox effect applier is internal plumbing, not a user-facing
    // command: dispatch it before any presentation handling so it always
    // returns the applier's bounded result verbatim.
    if let Command::AuthoringApply {
        component,
        intent_file,
        flat_suite,
    } = &command
    {
        return crate::authoring::apply::apply_scoped_intent(component, intent_file, *flat_suite)
            .map(CommandOutput::message);
    }
    let command = normalize_task_positionals(command)?;
    if io::stdin().is_terminal()
        && io::stderr().is_terminal()
        && let Some(action) = crate::bark::destructive_gate(&command)
        && !crate::bark::confirm(&format!("confirm {action}? [y/N] "))
    {
        return Ok(CommandOutput::message(if json {
            cancelled_response().to_string()
        } else {
            "Operation cancelled.".into()
        }));
    }
    if json {
        match command {
            Command::Convert { project_dir } => convert::convert(&project_dir).map(|outcome| {
                let created = matches!(outcome, convert::ConvertOutcome::Converted { .. });
                CommandOutput::json(json!({
                    "status": "success", "command": "convert",
                    "project_dir": project_dir.to_string_lossy(), "created": created,
                    "guidance": "Review and accept the draft intent and queue before task execution."
                }))
            }),
            Command::Vendor {
                project_dir,
                vendored_dir,
                force,
            } => {
                let project = context::ProjectContext::resolve(project_dir.as_deref())?;
                // When the project has a sandbox configured, `kvist vendor`
                // provisions a stale registry via the in-sandbox acquisition
                // phase (network-allow `cargo fetch`) before the effect sandbox
                // runs; otherwise the classic host `cargo vendor` pass is used.
                let sandbox = vendor_command::configured_sandbox(&project.project_dir)?;
                vendor_command::vendor_project(
                    &project.project_dir,
                    vendor_command::VendorOptions {
                        vendored_dir,
                        populate: true,
                        force,
                        sandbox,
                    },
                )
                .map(|report| CommandOutput::json(json!({
                    "status": "success", "command": "vendor",
                    "ready": report.ready(), "report": report,
                })))
            }
        Command::Toolchain { project_dir } => {
            let project = context::ProjectContext::resolve(project_dir.as_deref())?;
            toolchain::ensure_toolchain(&project.project_dir, "toolchain").map(|manifest|
                CommandOutput::json(json!({
                    "status": "success", "command": "toolchain", "project_dir": project.project_dir.to_string_lossy(),
                    "channel": manifest.channel, "toolchain_root": manifest.toolchain_root,
                }))
            )
        }
        Command::Import {
                repo_url,
                branch,
                component,
                dest_dir,
            } => {
                let outcome = import::import(&repo_url, &branch, component.as_deref(), &dest_dir)?;
                let (dest_dir, artifacts) = match outcome {
                    import::ImportOutcome::ImportedWithExistingArtifacts { dest_dir } => (dest_dir, "existing"),
                    import::ImportOutcome::ImportedAndConverted { dest_dir } => (dest_dir, "draft-conversion"),
                    import::ImportOutcome::ImportedAndInitialized { dest_dir } => (dest_dir, "initialized"),
                };
                Ok(CommandOutput::json(json!({
                    "status": "success", "command": "import", "dest_dir": dest_dir.to_string_lossy(), "artifacts": artifacts,
                })))
            },
            Command::ReverseDiscover { path } => {
                let reverse_discovery::ReverseDiscoverOutcome::Discovered { path } =
                    reverse_discovery::reverse_discover(&path)?;
                Ok(CommandOutput::json(json!({
                    "status": "success", "command": "reverse-discover", "path": path.to_string_lossy(),
                    "guidance": "Review the generated draft artifacts before accepting them."
                })))
            },
            Command::Prompt {
                prompt,
                file,
                editor,
                task,
                role,
                model,
                reasoning_effort,
                allow_host_execution,
                ..
            } => {
                let resolved_prompt = resolve_prompt_input(prompt, file.as_deref(), editor, task)?;
                // `--json` runs the standalone skott in headless mode; the
                // NDJSON event stream is the complete machine-readable output of
                // the run.
                run_headless_prompt(
                    &resolved_prompt,
                    &role,
                    model.as_deref(),
                    reasoning_effort.map(Into::into),
                    allow_host_execution,
                    true,
                )?;
                Ok(CommandOutput::none())
            },
            Command::Agent {
                command: AgentCommand::Role { command },
            } => {
                let (current_dir, fallback_global) = agent_scope()?;
                match command.unwrap_or(AgentRoleCommand::List) {
                    AgentRoleCommand::List => {
                        let inspection = model_settings::inspect(&current_dir)?;
                        Ok(CommandOutput::message(serde_json::json!({
                            "status": "success", "command": "agent-role-list",
                            "inspection": inspection,
                        }).to_string()))
                    }
                    AgentRoleCommand::Set {
                        role,
                        model,
                        thinking_effort,
                        inherit_effort,
                        expected_revision,
                        profile_source,
                        profile_revision,
                        global,
                    } => {
                        let global = global || fallback_global;
                        let config_path = agent_config_path(&current_dir, global)?;
                        let effort = match thinking_effort {
                            Some(s) => Some(sav::ReasoningEffort::parse_effort(&s).ok_or_else(|| {
                                KvistError::AgentSetupFailed {
                                    reason: format!("invalid reasoning effort `{s}`: expected none, minimal, low, medium, high, xhigh, or max"),
                                }
                            })?),
                            None => None,
                        };
                        let msg = wizard::set_role_model_pinned(&config_path, &current_dir, !global, &role, &model, effort, inherit_effort, expected_revision.as_deref(), model_settings::ProfilePin { source: profile_source.as_deref(), revision: profile_revision.as_deref() })?;
                        Ok(CommandOutput::json(json!({
                            "status": "success", "command": "agent-role-set", "message": msg,
                        })))
                    }
                    AgentRoleCommand::Clear { role, all, global, expected_revision } => {
                        let global = global || fallback_global;
                        let config_path = agent_config_path(&current_dir, global)?;
                        let msg = wizard::clear_role_with_revision(&config_path, &current_dir, !global, role.as_deref(), all, expected_revision.as_deref())?;
                        Ok(CommandOutput::json(json!({
                            "status": "success", "command": "agent-role-clear", "message": msg,
                        })))
                    }
                }
            }
            Command::Agent {
                command: AgentCommand::Setup { force },
            } => {
                let (current_dir, _) = agent_scope()?;
                let mut reader = crate::interruptible_stdin::interruptible_reader();
                let mut writer = std::io::BufWriter::new(blad::presentation::StderrLog);
                match wizard::run_wizard_with_force(
                    &mut reader,
                    &mut writer,
                    &current_dir,
                    force,
                ) {
                    Ok(()) => Ok(CommandOutput::message(
                        r#"{"status":"success","command":"agent-setup","message":"agent setup wizard complete"}"#.to_owned()
                    )),
                    Err(KvistError::AgentSetupCancelled) => Ok(CommandOutput::message(
                        r#"{"status":"cancelled","command":"agent-setup","message":"agent setup cancelled"}"#.to_owned()
                    )),
                    Err(source) => Err(source),
                }
            },
            Command::Agent {
                command: AgentCommand::List,
            } => {
                let (current_dir, _) = agent_scope()?;
                let inspection = model_settings::inspect(&current_dir)?;
                Ok(CommandOutput::json(json!({
                    "status": "success", "command": "agent-list",
                    "profiles": inspection.profiles,
                })))
            }
            Command::Agent {
                command: command @ (AgentCommand::Show { .. } | AgentCommand::Enable { .. } | AgentCommand::Disable { .. }),
            } => execute_model_settings(&command, true),
            Command::Agent {
                command: AgentCommand::Remove { name, all, global, registry, expected_revision },
            } => {
                let (current_dir, fallback_global) = agent_scope()?;
                let global = global || fallback_global;
                let config_path = agent_config_path(&current_dir, global)?;
                if let Some(registry) = registry {
                    let model_name = name.ok_or_else(|| model_settings::failure("specify a model name for registry removal"))?;
                    let revision = expected_revision.ok_or_else(|| model_settings::failure("registry removal requires --expected-revision from `agent show`"))?;
                    return registry_mutation_output(&current_dir, &registry, &model_name, &revision, model_settings::RegistryChange::Remove, true);
                }
                let msg = remove_agent_models(&config_path, &current_dir, !global, name.as_deref(), all, expected_revision.as_deref())?;
                Ok(CommandOutput::json(json!({
                    "status": "success", "command": "agent-remove", "message": msg,
                })))
            },
            Command::Agent { command: AgentCommand::Check { global } } => {
                let (current_dir, fallback_global) = agent_scope()?;
                let global = global || fallback_global;
                let mut reader = crate::interruptible_stdin::interruptible_reader();
                let mut writer = std::io::BufWriter::new(blad::presentation::StderrLog);
                match wizard::check_agents(&mut reader, &mut writer, &current_dir, global) {
                    Ok(()) => Ok(CommandOutput::message(
                        r#"{"status":"success","command":"agent-check","message":"agent check complete"}"#.to_owned()
                    )),
                    Err(KvistError::AgentSetupCancelled) => Ok(CommandOutput::message(
                        r#"{"status":"cancelled","command":"agent-check","message":"agent check cancelled"}"#.to_owned()
                    )),
                    Err(source) => Err(source),
                }
            },
            Command::Shell { .. } => Err(KvistError::SandboxUnavailable {
                runner: "shell".to_owned(),
                reason: "interactive shell is not supported in JSON mode".to_owned(),
            }),
            Command::Init { path } => {
                let dir = path.unwrap_or_else(|| PathBuf::from("."));
                let (project_path, outcome, guidance) = match init::initialize(&dir)? {
                    init::InitOutcome::Initialized { project_dir } => (project_dir, "initialized", None),
                    init::InitOutcome::AlreadyInitialized { project_dir } => (project_dir, "already-initialized", None),
                    init::InitOutcome::ConvertedExistingRustProject { project_dir } => (
                        project_dir, "draft-conversion", Some("Review and accept the `.kvist` component intent and queue before task execution.")
                    ),
                    init::InitOutcome::AlreadyConvertedExistingRustProject { project_dir } => (
                        project_dir, "already-converted", None
                    ),
                };
                Ok(CommandOutput::json(json!({
                    "status": "success", "command": "init", "project_path": project_path.to_string_lossy(),
                    "outcome": outcome, "guidance": guidance,
                })))
            }
            Command::Decision { component_dir, command } => {
                let project = context::ProjectContext::resolve(None)?;
                let component = project.resolve_component(Some(&component_dir))?;
                let result = task_commands::decisions::execute(
                    &project.project_dir, &component, command,
                ).map_err(|error| KvistError::JsonCommandFailure {
                    output: serde_json::json!({"status":"error","command":"decision","error":error.to_string()}).to_string(),
                })?;
                Ok(CommandOutput::message(serde_json::json!({
                    "status":"success","command":"decision",
                    "component_dir": component.to_string_lossy(), "result":result.response(),
                }).to_string()))
            }
            Command::Recover { component_dir, command, all, approve, yes } => {
                let project = context::ProjectContext::resolve(None)?;
                let result = recover_request(&project, component_dir.as_deref(), command.as_ref(), all, approve.as_deref(), yes).map_err(|error| {
                    KvistError::JsonCommandFailure {
                        output: serde_json::json!({"status":"error","command":"recover","error":error.to_string()}).to_string(),
                    }
                })?;
                let output = serde_json::json!({
                    "status": if result.is_partial() { "error" } else { "success" },
                    "command":"recover","result":result,
                }).to_string();
                if result.is_partial() {
                    Err(KvistError::JsonCommandFailure { output })
                } else {
                    Ok(CommandOutput::message(output))
                }
            }
            Command::Tree { path } => {
                let project = context::ProjectContext::resolve(path.as_deref())?;
                let configuration = config::load(&project.project_dir)?;
                let discovery = discovery::discover_with_limits(
                    &project.project_dir.join(&configuration.component_root),
                    configuration.discovery,
                )?;
                let components = discovery
                    .components
                    .iter()
                    .map(|component| {
                        serde_json::json!({
                            "path": component.relative_path.to_string_lossy(),
                            "state": format!("{:?}", component.status()),
                        })
                    })
                    .collect::<Vec<_>>();
                Ok(CommandOutput::message(
                    serde_json::json!({
                        "status": "success",
                        "command": "tree",
                        "component_root": configuration.component_root.to_string_lossy(),
                        "components": components,
                    })
                    .to_string(),
                ))
            }
            Command::Doctor { path, component } => {
                let inspection = inspect_named(path.as_deref(), component.as_deref(), true)?;
                let status_json =
                    status::render(&inspection, status::StatusFormat::Json, false, false, false);
                Ok(CommandOutput::message(format!(
                    "{{\"status\":\"success\",\"command\":\"doctor\",\"inspection\":{status_json}}}"
                )))
            }
            Command::Validate { path, component } =>
                validation_output(path.as_deref(), component.as_deref(), true),
            Command::Verify { path, fix, tests, cross_component } => {
                let project = context::ProjectContext::resolve(path.as_deref())?;
                let report = task_commands::verify::run_with_options(&project, fix || cross_component, tests.into(), cross_component)
                    .map_err(|error| KvistError::JsonCommandFailure {
                        output: serde_json::json!({
                            "status": "error", "command": "verify", "error": error.to_string(),
                        })
                        .to_string(),
                    })?;
                let response = report.to_json().to_string();
                if report.green() {
                    Ok(CommandOutput::message(response))
                } else {
                    Err(KvistError::JsonCommandFailure { output: response })
                }
            }
            Command::Repair { path, dry_run, salvage, reset, clean_slate, approve, backup_dir, component_root, ai, proposal } => {
                let project = context::ProjectContext::resolve(path.as_deref())?;
                let report = repair::repair_with_options(&project.project_dir, &repair::RepairOptions {
                    dry_run, salvage, reset, clean_slate, approve, backup_dir, component_root, ai, proposal,
                }).map_err(|error| KvistError::JsonCommandFailure {
                    output: serde_json::json!({"status":"error","command":"repair","error":error.to_string()}).to_string(),
                })?;
                let queues_json = report
                    .queues
                    .iter()
                    .map(|queue| {
                        serde_json::json!({
                            "path": queue.path,
                            "outcome": queue.outcome,
                            "detail": queue.detail,
                        })
                    })
                    .collect::<Vec<_>>();
                let remaining_json = report
                    .remaining
                    .iter()
                    .map(|(path, status)| {
                        serde_json::json!({
                            "path": path,
                            "status": status,
                        })
                    })
                    .collect::<Vec<_>>();
                let response = serde_json::json!({
                    "status": if report.complete() { "success" } else { "error" },
                    "command": "repair",
                    "project_dir": project.project_dir,
                    "dry_run": dry_run,
                    "state_before": report.state_before.name(),
                    "state_after": report.state_after.name(),
                    "queues": queues_json,
                    "remaining": remaining_json,
                    "blockers": report.blockers.iter().map(|(path, reason)| {
                        serde_json::json!({"path": path, "reason": reason})
                    }).collect::<Vec<_>>(),
                    "plan": report.plan,
                    "approval": report.approval,
                    "backup": report.backup,
                    "proposal": report.proposal,
                })
                .to_string();
                if report.complete() {
                    Ok(CommandOutput::message(response))
                } else {
                    Err(KvistError::JsonCommandFailure { output: response })
                }
            }
            Command::Status {
                path,
                project,
                format: _,
                only_documents,
                only_impls,
                unfinished,
                ..
            } => {
                let (inspection, _) = inspect_status(path.as_deref(), project.as_deref())?;
                Ok(CommandOutput::message(status::render(
                    &inspection,
                    status::StatusFormat::Json,
                    only_documents,
                    only_impls,
                    unfinished,
                )))
            }
            Command::Task {
                command: TaskCommand::Next { component_dirs },
            } => {
                let project = context::ProjectContext::resolve(None)?;
                let mut results = Vec::new();
                for raw in component_dirs_first(&component_dirs) {
                    // From the project root there is no containing
                    // component; report every discovered component
                    // instead of failing.
                    let components = match raw {
                        Some(_) => vec![project.resolve_component(raw)?],
                        None => match project.resolve_component(None) {
                            Ok(component) => vec![component],
                            Err(_) => {
                                let inspection = crate::project_state::inspect_artifacts(
                                    &project.project_dir,
                                )?;
                                inspection
                                    .components
                                    .iter()
                                    .map(|component| component.path.clone())
                                    .collect()
                            }
                        },
                    };
                    for component in components {
                        let ready_task =
                            task_commands::next_task_id(&project.project_dir, &component)?;
                        results.push(serde_json::json!({
                            "component_dir": component.to_string_lossy(),
                            "ready_task_id": ready_task,
                        }));
                    }
                }
                Ok(CommandOutput::json(json!({
                    "status": "success", "command": "task-next",
                    "component_dir": results.first().and_then(|entry| entry["component_dir"].as_str()),
                    "ready_task_id": results.first().and_then(|entry| entry["ready_task_id"].as_str()),
                })))
            }
            Command::Task { command: TaskCommand::Plan { component_dir, idea, import, review_exception } } => {
                task_planning_output(&component_dir, |project, component| task_commands::decisions::planning::stage(
                    project, component, idea.as_deref(), import.as_deref(), review_exception.as_deref()), true)
            }
            Command::Task { command: TaskCommand::Apply { component_dir, plan_id, approve } } => {
                task_planning_output(&component_dir, |project, component| task_commands::decisions::planning::apply(
                    project, component, &plan_id, &approve), true)
            }
            Command::Task {
                command: TaskCommand::Transition {
                    component_dir,
                    task_ids,
                    status,
                    reason,
                    ..
                },
            } => {
                let project = context::ProjectContext::resolve(None)?;
                let component = project.resolve_component(component_dir.as_deref())?;
                let mut results = Vec::new();
                for task_id in &task_ids {
                    task_commands::transition(
                        &project.project_dir,
                        &component,
                        task_id,
                        status.into(),
                        reason.as_deref(),
                    )?;
                    results.push(task_id.clone());
                }
                Ok(CommandOutput::json(json!({
                    "status": "success", "command": "task-transition",
                    "component_dir": component.to_string_lossy(), "task_id": task_ids.first().cloned(),
                    "task_ids": results,
                    "target_status": task_status_name(status.into()), "reason": reason,
                })))
            }
            Command::Task {
                command: TaskCommand::Run(run),
            } => {
                let project = context::ProjectContext::resolve(None)?;
                let outcome = task_commands::run_selection_multi(
                    &project,
                    run.component_dirs_ref(),
                    run.task_ids_ref(),
                    run.stream,
                    run.allow_control,
                    run.stop_after_one,
                )?;
                // The shell renders `message` as Markdown, so the
                // verification stage summaries ride along there (the
                // human path uses `RunSelectionReport::markdown`, which
                // renders the same section from `stage_summaries`).
                let message = if outcome.stage_summaries.is_empty() {
                    outcome.message
                } else {
                    format!(
                        "{}\n\n## Verification\n\n{}",
                        outcome.message,
                        outcome.stage_summaries.join("\n")
                    )
                };
                Ok(CommandOutput::message(serde_json::json!({
                    "status": "success",
                    "command": "task-run",
                    "component_dir": outcome.component.as_deref().map(Path::to_string_lossy),
                    "component_dirs": run.component_dirs.iter().map(|path| path.to_string_lossy()).collect::<Vec<_>>(),
                    "task_id": run.task_id(),
                    "task_ids": run.task_ids.clone(),
                    "stop_after_one": run.stop_after_one,
                    "message": message,
                    "remaining": outcome.workspace,
                }).to_string()))
            }
            Command::Task {
                command: TaskCommand::Log {
                    component_dir,
                    task_id,
                    phase,
                    ..
                },
            } => {
                let project = context::ProjectContext::resolve(None)?;
                let component = project.resolve_component(component_dir.as_deref())?;
                let log_content = task_commands::task_log(
                    &project.project_dir,
                    &component,
                    &task_id,
                    phase.as_deref(),
                )?;
                Ok(CommandOutput::json(json!({
                    "status": "success", "command": "task-log",
                    "component_dir": component.to_string_lossy(), "task_id": task_id,
                    "log_content": log_content,
                })))
            }
            Command::Task {
                command: TaskCommand::Replay {
                    session_file,
                    max_turns,
                },
            } => {
                let replay = sav::replay_trajectory(&session_file, max_turns).map_err(KvistError::Sav)?;
                Ok(CommandOutput::json(json!({
                    "status": "success", "command": "task-replay",
                    "session_file": session_file.to_string_lossy(), "replay": replay,
                })))
            }
            Command::Task {
                command: TaskCommand::ApprovePolicy { path },
            } => {
                let project = context::ProjectContext::resolve(path.as_deref())?;
                let approval = task_commands::approve_policy_digest(&project.project_dir)?;
                Ok(CommandOutput::json(json!({
                    "status": "success", "command": "task-approve-policy",
                    "project_dir": project.project_dir.to_string_lossy(), "approval": approval,
                    "guidance": "Use `kvist task run` to start approved work.",
                })))
            }
            Command::Task {
                command: TaskCommand::Unlock {
                    component_dir,
                    force,
                },
            } => {
                let project = context::ProjectContext::resolve(None)?;
                let component = project.resolve_component(component_dir.as_deref())?;
                let message = task_commands::unlock(&project.project_dir, &component, force)?;
                Ok(CommandOutput::json(json!({
                    "status": "success", "command": "task-unlock", "message": message,
                })))
            }
            Command::Task {
                command:
                    TaskCommand::Recover {
                        component_dir,
                        task_id,
                        attempt_id,
                        disposition,
                        ..
                    },
            } => {
                let project = context::ProjectContext::resolve(None)?;
                let component = project.resolve_component(component_dir.as_deref())?;
                let message = task_commands::recover(
                    &project.project_dir,
                    &component,
                    &task_id,
                    &attempt_id,
                    disposition,
                )?;
                Ok(CommandOutput::json(json!({
                    "status": "success", "command": "task-recover", "message": message,
                    "component_dir": component.to_string_lossy(), "task_id": task_id, "attempt_id": attempt_id,
                })))
            }
            Command::Task {
                command:
                    TaskCommand::Finalize {
                        component_dir,
                        task_id,
                        attempt_id,
                        disposition,
                        commit,
                        reason,
                        ..
                    },
            } => {
                let project = context::ProjectContext::resolve(None)?;
                let component = project.resolve_component(component_dir.as_deref())?;
                let response = task_commands::finalize(
                    &project.project_dir,
                    &component,
                    &task_id,
                    &attempt_id,
                    disposition,
                    commit,
                    reason.as_deref(),
                    true,
                )?;
                Ok(CommandOutput::message(response))
            }
            Command::Component {
                command: ComponentCommand::New { component_dir },
            } => {
                let generated = component_documents::create(&component_dir)?;
                let paths = generated.paths.iter().map(|path| path.to_string_lossy()).collect::<Vec<_>>();
                Ok(CommandOutput::json(json!({
                    "status": "success", "command": "component-new", "document_paths": paths,
                })))
            }
            Command::Component {
                command: ComponentCommand::Validate { component_dirs },
            } => {
                let project = context::ProjectContext::resolve(None)?;
                let mut components = Vec::new();
                for raw in component_dirs_first(&component_dirs) {
                    let component = project.resolve_component(raw)?;
                    let component_path = project.component_path(&component)?;
                    components.push((component, validate_component_documents(&component_path)?));
                }
                let valid = components.iter().all(|(_, validations)| {
                    validations
                        .iter()
                        .all(|(_, validation)| validation.is_valid())
                });
                let mut diagnostics = Vec::new();
                let mut blockers = Vec::new();
                for (component, validations) in &components {
                    for (path, validation) in validations {
                        for diagnostic in &validation.diagnostics {
                            diagnostics.push(serde_json::json!({
                                "component_dir": component.to_string_lossy(),
                                "document": path,
                                "kind": format!("{:?}", diagnostic.kind),
                                "line": diagnostic.line,
                                "column": diagnostic.column,
                                "message": component_documents::diagnostic_message(&diagnostic.kind),
                            }));
                        }
                        for reason in &validation.recovery_blockers {
                            blockers.push(serde_json::json!({
                                "component_dir": component.to_string_lossy(),
                                "document": path,
                                "reason": reason,
                            }));
                        }
                    }
                }
                let response = serde_json::json!({
                    "status": if valid { "success" } else { "error" },
                    "command": "component-validate",
                    "valid": valid,
                    "component_dir": components.first().map(|(component, _)| component.to_string_lossy()),
                    "component_dirs": components.iter().map(|(component, _)| component.to_string_lossy()).collect::<Vec<_>>(),
                    "diagnostics": diagnostics,
                    "blocked": !blockers.is_empty(),
                    "blockers": blockers,
                })
                .to_string();
                if valid {
                    Ok(CommandOutput::message(response))
                } else {
                    Err(KvistError::JsonCommandFailure { output: response })
                }
            }
            Command::Component {
                command: ComponentCommand::Accept {
                    component_dirs,
                    commit,
                    message,
                    review_ack,
                    review_exception,
                },
            } => {
                let project = context::ProjectContext::resolve(None)?;
                let mut responses = Vec::new();
                for raw in component_dirs_first(&component_dirs) {
                    let component = project.resolve_component(raw)?;
                    responses.push(task_commands::accept(
                        &project.project_dir,
                        &component,
                        commit,
                        message.as_deref(),
                        review_ack.as_deref(),
                        review_exception.as_deref(),
                        true,
                    )?);
                }
                Ok(CommandOutput::message(responses.join("\n")))
            }
            Command::Component {
                command: ComponentCommand::Commit { acceptance_id },
            } => {
                let project = context::ProjectContext::resolve(None)?;
                let response = task_commands::commit_accepted(&project.project_dir, &acceptance_id, true)?;
                Ok(CommandOutput::message(response))
            }
            Command::Component {
                command: ComponentCommand::Review { component_dir },
            } => {
                component_review_output(component_dir.as_deref(), true)
            }
            Command::Proposal { command } => execute_proposal(command, true),
            Command::Completions { shell } => {
                use clap::CommandFactory;
                let mut cmd = Cli::command();
                let mut buffer = Vec::new();
                let generator: clap_complete::Shell = shell.into();
                clap_complete::generate(generator, &mut cmd, "kvist", &mut buffer);
                // Generated scripts are ASCII; a lossy conversion can only
                // ever replace bytes that would not round-trip, and it never
                // panics on a truncated or otherwise malformed buffer.
                let script = String::from_utf8_lossy(&buffer);
                Ok(CommandOutput::json(json!({
                    "status": "success", "command": "completions", "shell": format!("{shell:?}"),
                    "script": script,
                })))
            }
            Command::Help { topic } => {
                let text = crate::help::render(topic);
                Ok(CommandOutput::json(json!({
                    "status": "success", "command": "help", "topic": topic.map(|topic| topic.name()),
                    "text": text,
                })))
            }
            Command::Utility(command) => crate::bark::commands::execute(command, true),
            // `Run` is normalized to `Task` by `normalize_run_alias` in
            // `execute`; an unnormalized alias reaching here is a bug in
            // that normalization, reported as an error rather than a panic.
            Command::Run(_) => Err(usage_error(
                "the `run` alias reached dispatch unnormalized".to_owned(),
            )),
            // Dispatched above before presentation handling; retained so the
            // match stays total and the JSON branch never sees it.
            Command::AuthoringApply {
                component,
                intent_file,
                flat_suite,
            } => crate::authoring::apply::apply_scoped_intent(&component, &intent_file, flat_suite)
                .map(CommandOutput::message),
        }
    } else {
        match command {
            Command::Recover {
                component_dir,
                command,
                all,
                approve,
                yes,
            } => {
                let project = context::ProjectContext::resolve(None)?;
                let report = recover_request(
                    &project,
                    component_dir.as_deref(),
                    command.as_ref(),
                    all,
                    approve.as_deref(),
                    yes,
                )?;
                if report.is_partial() {
                    Err(KvistError::VcsCommitFailed {
                        reason: report.markdown(),
                    })
                } else {
                    Ok(CommandOutput::message(report.markdown()))
                }
            }
            Command::Decision {
                component_dir,
                command,
            } => {
                let project = context::ProjectContext::resolve(None)?;
                let component = project.resolve_component(Some(&component_dir))?;
                task_commands::decisions::execute(&project.project_dir, &component, command)
                    .map(|output| CommandOutput::message(output.markdown(&component)))
            }
            Command::Convert { project_dir } => convert::convert(&project_dir)
                .map(|outcome| CommandOutput::message(outcome.to_string())),
            Command::Vendor {
                project_dir,
                vendored_dir,
                force,
            } => {
                let project = context::ProjectContext::resolve(project_dir.as_deref())?;
                let sandbox = vendor_command::configured_sandbox(&project.project_dir)?;
                vendor_command::vendor_project(
                    &project.project_dir,
                    vendor_command::VendorOptions {
                        vendored_dir,
                        populate: true,
                        force,
                        sandbox,
                    },
                )
                .map(|report| CommandOutput::message(report.to_string()))
            }
            Command::Toolchain { project_dir } => {
                let project = context::ProjectContext::resolve(project_dir.as_deref())?;
                toolchain::ensure_toolchain(&project.project_dir, "toolchain").map(|manifest| {
                    CommandOutput::message(format!(
                        "Toolchain ensured: channel `{}`, root `{}`",
                        manifest.channel, manifest.toolchain_root
                    ))
                })
            }
            Command::Import {
                repo_url,
                branch,
                component,
                dest_dir,
            } => import::import(&repo_url, &branch, component.as_deref(), &dest_dir)
                .map(|outcome| CommandOutput::message(outcome.to_string())),
            Command::ReverseDiscover { path } => reverse_discovery::reverse_discover(&path)
                .map(|outcome| CommandOutput::message(outcome.to_string())),
            Command::Prompt {
                prompt,
                file,
                editor,
                task,
                role,
                model,
                reasoning_effort,
                allow_host_execution,
                multi_turn,
            } => {
                let resolved_prompt = resolve_prompt_input(prompt, file.as_deref(), editor, task)?;
                // With a terminal, the standalone skott shell runs the prompt
                // in the sandbox by default (multi-turn); --allow-host-execution opts
                // into the interactive host escape. Without a terminal the same shell
                // runs headless and sandbox-only, inheriting stdout.
                if !delegate_interactive_prompt(
                    &resolved_prompt,
                    &role,
                    model.as_deref(),
                    reasoning_effort.map(Into::into),
                    allow_host_execution,
                    multi_turn,
                )? {
                    run_headless_prompt(
                        &resolved_prompt,
                        &role,
                        model.as_deref(),
                        reasoning_effort.map(Into::into),
                        allow_host_execution,
                        false,
                    )?;
                }
                Ok(CommandOutput::none())
            }
            Command::Agent {
                command: AgentCommand::Role { command },
            } => {
                let (current_dir, fallback_global) = agent_scope()?;
                match command.unwrap_or(AgentRoleCommand::List) {
                    AgentRoleCommand::List => model_settings::inspect(&current_dir)
                        .map(|inspection| CommandOutput::message(inspection.roles_markdown())),
                    AgentRoleCommand::Set {
                        role,
                        model,
                        thinking_effort,
                        inherit_effort,
                        expected_revision,
                        profile_source,
                        profile_revision,
                        global,
                    } => {
                        let global = global || fallback_global;
                        let config_path = agent_config_path(&current_dir, global)?;
                        let effort = match thinking_effort {
                            Some(s) => Some(sav::ReasoningEffort::parse_effort(&s).ok_or_else(|| {
                                KvistError::AgentSetupFailed {
                                    reason: format!("invalid reasoning effort `{s}`: expected none, minimal, low, medium, high, xhigh, or max"),
                                }
                            })?),
                            None => None,
                        };
                        wizard::set_role_model_pinned(
                            &config_path,
                            &current_dir,
                            !global,
                            &role,
                            &model,
                            effort,
                            inherit_effort,
                            expected_revision.as_deref(),
                            model_settings::ProfilePin {
                                source: profile_source.as_deref(),
                                revision: profile_revision.as_deref(),
                            },
                        )
                        .map(CommandOutput::message)
                    }
                    AgentRoleCommand::Clear {
                        role,
                        all,
                        global,
                        expected_revision,
                    } => {
                        let global = global || fallback_global;
                        let config_path = agent_config_path(&current_dir, global)?;
                        wizard::clear_role_with_revision(
                            &config_path,
                            &current_dir,
                            !global,
                            role.as_deref(),
                            all,
                            expected_revision.as_deref(),
                        )
                        .map(CommandOutput::message)
                    }
                }
            }
            Command::Agent {
                command: AgentCommand::Setup { force },
            } => {
                let (current_dir, _) = agent_scope()?;
                let mut reader = crate::interruptible_stdin::interruptible_reader();
                let mut writer = std::io::BufWriter::new(blad::presentation::StdoutText);
                match wizard::run_wizard_with_force(&mut reader, &mut writer, &current_dir, force) {
                    Ok(()) => Ok(CommandOutput::message(
                        "agent setup wizard complete".to_owned(),
                    )),
                    Err(KvistError::AgentSetupCancelled) => {
                        Ok(CommandOutput::message("agent setup cancelled".to_owned()))
                    }
                    Err(source) => Err(source),
                }
            }
            Command::Agent {
                command: AgentCommand::List,
            } => {
                let (current_dir, _) = agent_scope()?;
                wizard::list_models(&current_dir).map(CommandOutput::message)
            }
            Command::Agent {
                command:
                    command @ (AgentCommand::Show { .. }
                    | AgentCommand::Enable { .. }
                    | AgentCommand::Disable { .. }),
            } => execute_model_settings(&command, false),
            Command::Agent {
                command:
                    AgentCommand::Remove {
                        name,
                        all,
                        global,
                        registry,
                        expected_revision,
                    },
            } => {
                let (current_dir, fallback_global) = agent_scope()?;
                let global = global || fallback_global;
                let config_path = agent_config_path(&current_dir, global)?;
                if let Some(registry) = registry {
                    let model_name = name.ok_or_else(|| {
                        model_settings::failure("specify a model name for registry removal")
                    })?;
                    let revision = expected_revision.ok_or_else(|| {
                        model_settings::failure(
                            "registry removal requires --expected-revision from `agent show`",
                        )
                    })?;
                    return registry_mutation_output(
                        &current_dir,
                        &registry,
                        &model_name,
                        &revision,
                        model_settings::RegistryChange::Remove,
                        false,
                    );
                }
                remove_agent_models(
                    &config_path,
                    &current_dir,
                    !global,
                    name.as_deref(),
                    all,
                    expected_revision.as_deref(),
                )
                .map(CommandOutput::message)
            }
            Command::Agent {
                command: AgentCommand::Check { global },
            } => {
                let (current_dir, fallback_global) = agent_scope()?;
                let global = global || fallback_global;
                let mut reader = crate::interruptible_stdin::interruptible_reader();
                let mut writer = std::io::BufWriter::new(blad::presentation::StdoutText);
                match wizard::check_agents(&mut reader, &mut writer, &current_dir, global) {
                    Ok(()) => Ok(CommandOutput::message("agent check complete".to_owned())),
                    Err(KvistError::AgentSetupCancelled) => {
                        Ok(CommandOutput::message("agent check cancelled".to_owned()))
                    }
                    Err(source) => Err(source),
                }
            }
            Command::Shell { path } => {
                let project = context::ProjectContext::resolve(path.as_deref())?;
                let directory = if path.is_some() {
                    project.project_dir.clone()
                } else {
                    context::current_dir()?
                };
                crate::bark::run_shell_at(&project.project_dir, &directory)?;
                Ok(CommandOutput::none())
            }
            Command::Init { path } => {
                let dir = path.unwrap_or_else(|| PathBuf::from("."));
                init::initialize(&dir).map(|outcome| CommandOutput::message(outcome.to_string()))
            }
            Command::Tree { path } => {
                let project = context::ProjectContext::resolve(path.as_deref())?;
                tree::render_project(&project.project_dir).map(CommandOutput::message)
            }
            Command::Doctor { path, component } => {
                let inspection = inspect_named(path.as_deref(), component.as_deref(), true)?;
                Ok(CommandOutput::message(if component.is_some() {
                    status::render_component_markdown(&inspection, false, false, false)
                } else {
                    status::render_markdown(&inspection, false, false, false)
                }))
            }
            Command::Validate { path, component } => {
                validation_output(path.as_deref(), component.as_deref(), false)
            }
            Command::Verify {
                path,
                fix,
                tests,
                cross_component,
            } => {
                let project = context::ProjectContext::resolve(path.as_deref())?;
                let report = task_commands::verify::run_with_options(
                    &project,
                    fix || cross_component,
                    tests.into(),
                    cross_component,
                )?;
                if report.green() {
                    Ok(CommandOutput::message(report.to_markdown()))
                } else {
                    Err(KvistError::JsonCommandFailure {
                        output: report.to_markdown(),
                    })
                }
            }
            Command::Repair {
                path,
                dry_run,
                salvage,
                reset,
                clean_slate,
                approve,
                backup_dir,
                component_root,
                ai,
                proposal,
            } => {
                let project = context::ProjectContext::resolve(path.as_deref())?;
                let report = repair::repair_with_options(
                    &project.project_dir,
                    &repair::RepairOptions {
                        dry_run,
                        salvage,
                        reset,
                        clean_slate,
                        approve,
                        backup_dir,
                        component_root,
                        ai,
                        proposal,
                    },
                )?;
                if report.complete() {
                    Ok(CommandOutput::message(report.to_string()))
                } else {
                    Err(KvistError::JsonCommandFailure {
                        output: crate::presentation::document(
                            "Artifact Recovery",
                            &crate::presentation::legacy_report(&report.to_string()),
                        ),
                    })
                }
            }
            Command::Status {
                path,
                project,
                details,
                format,
                only_documents,
                only_impls,
                unfinished,
            } => {
                if format == status::StatusFormat::Overview
                    && !details
                    && !only_documents
                    && !only_impls
                {
                    return compact_status(path.as_deref(), project.as_deref(), unfinished)
                        .map(CommandOutput::message);
                }
                let (inspection, component_selected) =
                    inspect_status(path.as_deref(), project.as_deref())?;
                Ok(CommandOutput::message(
                    if format == status::StatusFormat::Overview {
                        if component_selected {
                            status::render_component_markdown(
                                &inspection,
                                only_documents,
                                only_impls,
                                unfinished,
                            )
                        } else {
                            status::render_markdown(
                                &inspection,
                                only_documents,
                                only_impls,
                                unfinished,
                            )
                        }
                    } else {
                        status::render(&inspection, format, only_documents, only_impls, unfinished)
                    },
                ))
            }
            Command::Task {
                command: TaskCommand::Next { component_dirs },
            } => {
                let project = context::ProjectContext::resolve(None)?;
                let mut messages = Vec::new();
                for raw in component_dirs_first(&component_dirs) {
                    // From the project root there is no containing
                    // component; report every discovered component's
                    // next task instead of failing. An explicit
                    // component (or a cwd inside one) keeps the
                    // single-component behavior.
                    let components = match raw {
                        Some(_) => vec![project.resolve_component(raw)?],
                        None => match project.resolve_component(None) {
                            Ok(component) => vec![component],
                            Err(_) => {
                                let inspection =
                                    crate::project_state::inspect_artifacts(&project.project_dir)?;
                                inspection
                                    .components
                                    .iter()
                                    .map(|component| component.path.clone())
                                    .collect()
                            }
                        },
                    };
                    for component in components {
                        messages.push(task_commands::next(&project.project_dir, &component)?);
                    }
                }
                Ok(CommandOutput::message(messages.join("\n")))
            }
            Command::Task {
                command:
                    TaskCommand::Plan {
                        component_dir,
                        idea,
                        import,
                        review_exception,
                    },
            } => task_planning_output(
                &component_dir,
                |project, component| {
                    task_commands::decisions::planning::stage(
                        project,
                        component,
                        idea.as_deref(),
                        import.as_deref(),
                        review_exception.as_deref(),
                    )
                },
                false,
            ),
            Command::Task {
                command:
                    TaskCommand::Apply {
                        component_dir,
                        plan_id,
                        approve,
                    },
            } => task_planning_output(
                &component_dir,
                |project, component| {
                    task_commands::decisions::planning::apply(
                        project, component, &plan_id, &approve,
                    )
                },
                false,
            ),
            Command::Task {
                command:
                    TaskCommand::Transition {
                        component_dir,
                        task_ids,
                        status,
                        reason,
                        ..
                    },
            } => {
                let project = context::ProjectContext::resolve(None)?;
                let component = project.resolve_component(component_dir.as_deref())?;
                let mut messages = Vec::new();
                for task_id in &task_ids {
                    messages.push(task_commands::transition(
                        &project.project_dir,
                        &component,
                        task_id,
                        status.into(),
                        reason.as_deref(),
                    )?);
                }
                Ok(CommandOutput::message(messages.join("\n")))
            }
            Command::Task {
                command: TaskCommand::Run(run),
            } => {
                let project = context::ProjectContext::resolve(None)?;
                if can_prompt_for_run_policy()
                    && !confirm_run_policy_multi(
                        &project,
                        run.component_dirs_ref(),
                        run.task_ids_ref(),
                    )?
                {
                    return Err(KvistError::TaskRunApprovalDeclined);
                }
                task_commands::run_selection_multi(
                    &project,
                    run.component_dirs_ref(),
                    run.task_ids_ref(),
                    run.stream,
                    run.allow_control,
                    run.stop_after_one,
                )
                .map(|report| CommandOutput::message(report.markdown()))
            }
            Command::Task {
                command:
                    TaskCommand::Log {
                        component_dir,
                        task_id,
                        phase,
                        ..
                    },
            } => {
                let project = context::ProjectContext::resolve(None)?;
                let component = project.resolve_component(component_dir.as_deref())?;
                task_commands::task_log(
                    &project.project_dir,
                    &component,
                    &task_id,
                    phase.as_deref(),
                )
                .map(CommandOutput::message)
            }
            Command::Task {
                command:
                    TaskCommand::Replay {
                        session_file,
                        max_turns,
                    },
            } => task_commands::replay_task_session(&session_file, max_turns)
                .map(CommandOutput::message),
            Command::Task {
                command: TaskCommand::ApprovePolicy { path },
            } => {
                let project = context::ProjectContext::resolve(path.as_deref())?;
                task_commands::approve_policy(&project.project_dir).map(CommandOutput::message)
            }
            Command::Task {
                command:
                    TaskCommand::Unlock {
                        component_dir,
                        force,
                    },
            } => {
                let project = context::ProjectContext::resolve(None)?;
                let component = project.resolve_component(component_dir.as_deref())?;
                task_commands::unlock(&project.project_dir, &component, force)
                    .map(CommandOutput::message)
            }
            Command::Task {
                command:
                    TaskCommand::Recover {
                        component_dir,
                        task_id,
                        attempt_id,
                        disposition,
                        ..
                    },
            } => {
                let project = context::ProjectContext::resolve(None)?;
                let component = project.resolve_component(component_dir.as_deref())?;
                task_commands::recover(
                    &project.project_dir,
                    &component,
                    &task_id,
                    &attempt_id,
                    disposition,
                )
                .map(CommandOutput::message)
            }
            Command::Task {
                command:
                    TaskCommand::Finalize {
                        component_dir,
                        task_id,
                        attempt_id,
                        disposition,
                        commit,
                        reason,
                        ..
                    },
            } => {
                let project = context::ProjectContext::resolve(None)?;
                let component = project.resolve_component(component_dir.as_deref())?;
                task_commands::finalize(
                    &project.project_dir,
                    &component,
                    &task_id,
                    &attempt_id,
                    disposition,
                    commit,
                    reason.as_deref(),
                    false,
                )
                .map(CommandOutput::message)
            }
            Command::Component {
                command: ComponentCommand::New { component_dir },
            } => component_documents::create(&component_dir).map(|generated| {
                CommandOutput::message(format!(
                    "created component documents at {}",
                    generated
                        .paths
                        .iter()
                        .map(|path| path.display().to_string())
                        .collect::<Vec<_>>()
                        .join(", ")
                ))
            }),
            Command::Component {
                command: ComponentCommand::Validate { component_dirs },
            } => {
                let project = context::ProjectContext::resolve(None)?;
                let mut messages = Vec::new();
                let mut first_failure: Option<KvistError> = None;
                for raw in component_dirs_first(&component_dirs) {
                    let component = project.resolve_component(raw)?;
                    let component_path = project.component_path(&component)?;
                    let validations = validate_component_documents(&component_path)?;
                    if validations
                        .iter()
                        .all(|(_, validation)| validation.is_valid())
                    {
                        messages.push(format!(
                            "valid component documents: {}{}",
                            component.display(),
                            if validations.iter().any(|(_, validation)| {
                                !validation.recovery_blockers.is_empty()
                            }) {
                                " (blocked: resolve kvist-recovery-blocker placeholders before acceptance or execution)"
                            } else {
                                ""
                            }
                        ));
                    } else if first_failure.is_none() {
                        let diagnostics = validations
                            .iter()
                            .filter(|(_, validation)| !validation.is_valid())
                            .map(|(path, validation)| {
                                format!(
                                    "{}:\n{}",
                                    path.display(),
                                    component_documents::format_diagnostics(
                                        &validation.diagnostics
                                    )
                                )
                            })
                            .collect::<Vec<_>>()
                            .join("\n");
                        first_failure = Some(KvistError::ComponentDocumentValidationFailed {
                            path: component.clone(),
                            diagnostics,
                        });
                        messages.push(format!(
                            "invalid component documents: {}",
                            component.display()
                        ));
                    }
                }
                match first_failure {
                    Some(error) => Err(error),
                    None => Ok(CommandOutput::message(messages.join("\n"))),
                }
            }
            Command::Component {
                command:
                    ComponentCommand::Accept {
                        component_dirs,
                        commit,
                        message,
                        review_ack,
                        review_exception,
                    },
            } => {
                let project = context::ProjectContext::resolve(None)?;
                let mut messages = Vec::new();
                for raw in component_dirs_first(&component_dirs) {
                    let component = project.resolve_component(raw)?;
                    messages.push(task_commands::accept(
                        &project.project_dir,
                        &component,
                        commit,
                        message.as_deref(),
                        review_ack.as_deref(),
                        review_exception.as_deref(),
                        false,
                    )?);
                }
                Ok(CommandOutput::message(messages.join("\n")))
            }
            Command::Component {
                command: ComponentCommand::Commit { acceptance_id },
            } => {
                let project = context::ProjectContext::resolve(None)?;
                task_commands::commit_accepted(&project.project_dir, &acceptance_id, false)
                    .map(CommandOutput::message)
            }
            Command::Component {
                command: ComponentCommand::Review { component_dir },
            } => component_review_output(component_dir.as_deref(), false),
            Command::Proposal { command } => execute_proposal(command, false),
            Command::Completions { shell } => {
                use clap::CommandFactory;
                let mut cmd = Cli::command();
                let mut buffer = Vec::new();
                let generator: clap_complete::Shell = shell.into();
                clap_complete::generate(generator, &mut cmd, "kvist", &mut buffer);
                let script = String::from_utf8_lossy(&buffer).into_owned();
                Ok(CommandOutput::message(script))
            }
            Command::Help { topic } => Ok(CommandOutput::message(crate::help::render(topic))),
            Command::Utility(command) => crate::bark::commands::execute(command, false),
            // As in the JSON branch: an unnormalized `run` alias is a
            // normalization bug, surfaced as an error, not a panic.
            Command::Run(_) => Err(usage_error(
                "the `run` alias reached dispatch unnormalized".to_owned(),
            )),
            // Dispatched above before presentation handling; retained so the
            // match stays total and the plain branch never sees it.
            Command::AuthoringApply {
                component,
                intent_file,
                flat_suite,
            } => crate::authoring::apply::apply_scoped_intent(&component, &intent_file, flat_suite)
                .map(CommandOutput::message),
        }
    }
}

/// Options shared by `run` and `task run`.
#[derive(Debug, clap::Args)]
pub struct RunArguments {
    /// Leading component directories, then exact task IDs, in queue order.
    /// Components are consumed greedily while each positional names a
    /// discovered component, so `task run sav skott` selects two
    /// components and `task run sav sa-10 sa-11` selects one component and
    /// two tasks. Empty runs ready work continuously across the project.
    /// Exact task ID or numbered ready task; omit for continuous work.
    #[arg(value_name = "ARG", num_args = 0..)]
    pub args: Vec<String>,
    /// Resolved component directories (filled during normalization).
    #[arg(skip)]
    pub component_dirs: Vec<PathBuf>,
    /// Resolved task IDs (filled during normalization).
    #[arg(skip)]
    pub task_ids: Vec<String>,
    /// Stream agent stdout and stderr directly to the console.
    #[arg(long)]
    pub stream: bool,
    /// Enable a private local cancel/guidance capability for this task attempt.
    #[arg(long)]
    pub allow_control: bool,
    /// Stop after the first task actually executed, instead of continuing
    /// with independent ready work.
    #[arg(long)]
    pub stop_after_one: bool,
}

impl RunArguments {
    /// Compatibility accessors for the single-component/single-task form.
    pub fn component_dir(&self) -> Option<&Path> {
        self.component_dirs.first().map(|path| path.as_path())
    }

    pub fn task_id(&self) -> Option<&str> {
        self.task_ids.first().map(String::as_str)
    }

    pub fn component_dirs_ref(&self) -> Option<&[PathBuf]> {
        (!self.component_dirs.is_empty()).then_some(self.component_dirs.as_slice())
    }

    pub fn task_ids_ref(&self) -> Option<&[String]> {
        (!self.task_ids.is_empty()).then_some(self.task_ids.as_slice())
    }
}

pub(crate) fn normalize_run_alias(command: Command) -> Command {
    match command {
        Command::Run(arguments) => Command::Task {
            command: TaskCommand::Run(arguments),
        },
        command => command,
    }
}

fn resolve_prompt_input(
    prompt: Option<String>,
    file: Option<&Path>,
    editor: bool,
    task: Option<String>,
) -> Result<String> {
    match task {
        Some(task) => crate::bark::author_task_prompt(&task),
        None => prompt_input::resolve(prompt, file, editor),
    }
}

/// Splits a task subcommand's positional arguments into an optional leading
/// COMPONENT_DIR and the exact required tail, rejecting any other arity.
fn split_component_and_tail(
    args: Vec<String>,
    tail_len: usize,
) -> Result<(Option<PathBuf>, Vec<String>)> {
    match args.len() {
        n if n == tail_len => Ok((None, args)),
        n if n == tail_len + 1 => Ok((Some(PathBuf::from(&args[0])), args[1..].to_vec())),
        n => Err(usage_error(format!(
            "expected {} positional argument(s) after an optional COMPONENT_DIR, got {n}",
            tail_len
        ))),
    }
}

/// Splits `task run` positionals into leading components and trailing tasks.
///
/// Components are consumed greedily while each positional names a discovered
/// component (normalized the same way `resolve_component` normalizes it), so
/// `task run sav skott` selects two components and `task run sav sa-10`
/// selects one component and one task. Once a positional is not a component
/// it and everything after it are task IDs. Outside a project (or when
/// discovery fails) no positional can be classified, so the first is treated
/// as the component and the rest as tasks — the downstream resolution then
/// reports the exact failure.
fn split_run_positionals(args: Vec<String>) -> Result<(Vec<PathBuf>, Vec<String>)> {
    let known: Option<std::collections::BTreeSet<PathBuf>> = (|| {
        let project = context::ProjectContext::resolve(None).ok()?;
        let inspection = crate::project_state::inspect_artifacts(&project.project_dir).ok()?;
        let mut known: std::collections::BTreeSet<PathBuf> = inspection
            .components
            .into_iter()
            .map(|component| component.path)
            .collect();
        if inspection.conversion.as_ref().is_some_and(|conversion| {
            conversion.state == crate::conversion_state::ConversionState::Accepted
        }) {
            known.insert(PathBuf::from("."));
        }
        Some(known)
    })();
    split_run_positionals_with_known(args, known.as_ref())
}

/// Pure positional split given an explicit known-component set.
///
/// `known == None` means discovery was unavailable (outside a project or a
/// failed inspection), in which case the historical fallback applies: the
/// first positional is the component and the rest are task IDs. Keeping this
/// separate from live discovery makes the split testable without depending
/// on the invoker's working directory or on the host's project state, which
/// previously made the parse unit test flaky.
fn split_run_positionals_with_known(
    args: Vec<String>,
    known: Option<&std::collections::BTreeSet<PathBuf>>,
) -> Result<(Vec<PathBuf>, Vec<String>)> {
    if args.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }
    let Some(known) = known else {
        let (first, rest) = args.split_first().unwrap();
        return Ok((vec![PathBuf::from(first)], rest.to_vec()));
    };
    let mut components = Vec::new();
    let mut index = 0;
    while index < args.len() {
        let normalized = context::normalize_component_path(Path::new(&args[index]))
            .unwrap_or_else(|_| PathBuf::from(&args[index]));
        if known.contains(&normalized) {
            components.push(PathBuf::from(&args[index]));
            index += 1;
        } else {
            break;
        }
    }
    if components.is_empty() {
        // Historical single-component form (`task run src task-1`): the
        // first positional is the component even when discovery does not
        // know it yet; resolution reports the exact failure. A lone
        // positional is likewise a component (continuous component run).
        let (first, rest) = args.split_first().unwrap();
        return Ok((vec![PathBuf::from(first)], rest.to_vec()));
    }
    Ok((components, args[index..].to_vec()))
}

/// The components to act on: the named ones, or a single `None` when the
/// caller omitted them (resolved from the current directory downstream).
fn component_dirs_first(component_dirs: &[PathBuf]) -> Vec<Option<&Path>> {
    if component_dirs.is_empty() {
        vec![None]
    } else {
        component_dirs
            .iter()
            .map(|path| Some(path.as_path()))
            .collect()
    }
}

/// Whether the first positional names a discovered component, used by
/// the `task run` component/task disambiguation fallback. Outside a
/// project or when discovery fails, this is false.
#[allow(dead_code)]
fn first_positional_is_component(args: &[String]) -> bool {
    let Some(first) = args.first() else {
        return false;
    };
    let Ok(project) = context::ProjectContext::resolve(None) else {
        return false;
    };
    let Ok(inspection) = crate::project_state::inspect_artifacts(&project.project_dir) else {
        return false;
    };
    let normalized = context::normalize_component_path(Path::new(first))
        .unwrap_or_else(|_| PathBuf::from(first));
    inspection
        .components
        .iter()
        .any(|component| component.path == normalized)
}

/// Builds a parser-level usage error (exit status 2) from a message.
fn usage_error(message: String) -> KvistError {
    KvistError::ArgumentParsing(clap::Error::raw(
        clap::error::ErrorKind::InvalidValue,
        message,
    ))
}

pub(crate) fn cancelled_response() -> serde_json::Value {
    serde_json::json!({"status": "cancelled"})
}

pub(crate) fn run_policy_cancelled_response() -> serde_json::Value {
    json!({
        "status": "cancelled", "command": "task-run",
        "reason": "The execution policy was not approved.",
    })
}

/// Parses a task-status literal, rejecting anything outside the closed set.
fn status_argument_from(value: String) -> Result<TaskStatusArgument> {
    TaskStatusArgument::from_str(&value, true).map_err(|_| {
        usage_error(format!(
            "invalid task status `{value}`; expected pending, in-progress, blocked, awaiting-decision, or completed"
        ))
    })
}

/// Parses a finalize-disposition literal, rejecting anything outside the set.
fn disposition_argument_from(value: String) -> Result<FinalizeDispositionArgument> {
    FinalizeDispositionArgument::from_str(&value, true).map_err(|_| {
        usage_error(format!(
            "invalid disposition `{value}`; expected accept, block or reset"
        ))
    })
}

pub(crate) fn can_prompt_for_run_policy() -> bool {
    io::stdin().is_terminal() && io::stdout().is_terminal() && io::stderr().is_terminal()
}

#[allow(dead_code)]
pub(crate) fn confirm_run_policy(
    project: &context::ProjectContext,
    component: Option<&Path>,
    task_spec: Option<&str>,
) -> Result<bool> {
    confirm_run_policy_multi(
        project,
        component.map(|path| vec![path.to_path_buf()]).as_deref(),
        task_spec.map(|spec| vec![spec.to_owned()]).as_deref(),
    )
}

pub(crate) fn confirm_run_policy_multi(
    project: &context::ProjectContext,
    components: Option<&[PathBuf]>,
    task_specs: Option<&[String]>,
) -> Result<bool> {
    let Some(approval) =
        task_commands::prepare_run_policy_approval_multi(project, components, task_specs)?
    else {
        return Ok(true);
    };
    sav::install_handler();
    let terminal_error = |operation, source| KvistError::Io {
        operation,
        path: project.project_dir.clone(),
        source,
    };
    {
        let mut stderr = blad::presentation::StderrLog;
        stderr
            .write_all(format!("{}\n\n{}", approval.prompt(), approval.question()).as_bytes())
            .and_then(|()| stderr.flush())
            .map_err(|source| terminal_error("display execution approval prompt for", source))?;
    }
    let mut reader = crate::interruptible_stdin::interruptible_reader();
    loop {
        let mut answer = String::new();
        reader
            .read_line(&mut answer)
            .map_err(|source| terminal_error("read execution approval confirmation for", source))?;
        if !answer.ends_with('\n') {
            return approval.approve(&project.project_dir, "n");
        }
        if approval.valid_answer(&answer) {
            return approval.approve(&project.project_dir, &answer);
        }
        blad::presentation::write_stderr(format_args!(
            "Invalid selection. {}",
            approval.question()
        ))
        .map_err(|source| terminal_error("display execution approval prompt for", source))?;
    }
}

/// Task subcommands that mix an optional COMPONENT_DIR with required trailing
/// arguments (transition, log, recover, finalize) cannot be declared
/// declaratively: clap forbids a non-required positional before a required
/// one. They therefore parse into a raw argument vector and this function
/// completes the parse immediately after argument parsing, keeping the
/// dispatch surface uniform.
pub(crate) fn normalize_task_positionals(command: Command) -> Result<Command> {
    let Command::Task { command: task } = command else {
        return Ok(command);
    };
    let task = match task {
        TaskCommand::Run(arguments) => {
            let (component_dirs, task_ids) = split_run_positionals(arguments.args)?;
            TaskCommand::Run(RunArguments {
                args: Vec::new(),
                component_dirs,
                task_ids,
                stream: arguments.stream,
                allow_control: arguments.allow_control,
                stop_after_one: arguments.stop_after_one,
            })
        }
        TaskCommand::Transition { args, reason, .. } => {
            // Trailing STATUS, then one or more TASK_IDs, then an optional
            // leading COMPONENT_DIR. Disambiguate with the same greedy
            // component rule as `task run`: a leading positional that names
            // a discovered component is the component; otherwise the first
            // positional is the component (historical form).
            let (status_text, before_status) = args.split_last().ok_or_else(|| {
                usage_error("task transition requires TASK_ID... STATUS".to_owned())
            })?;
            let status = status_argument_from(status_text.clone())?;
            // With at least two positionals before STATUS, the first is
            // the component and the rest are tasks; a lone positional is
            // a task ID and the component defaults from the cwd. This
            // matches the historical single-task form without needing
            // discovery at parse time.
            let component_dir = if before_status.len() >= 2 {
                Some(PathBuf::from(&before_status[0]))
            } else {
                None
            };
            let task_ids = if component_dir.is_some() {
                before_status[1..].to_vec()
            } else {
                before_status.to_vec()
            };
            if task_ids.is_empty() {
                return Err(usage_error(
                    "task transition requires at least one TASK_ID before STATUS".to_owned(),
                ));
            }
            TaskCommand::Transition {
                args: Vec::new(),
                component_dir,
                task_ids,
                status,
                reason,
                _unparsed: Default::default(),
            }
        }
        TaskCommand::Log { args, .. } => {
            // [COMPONENT_DIR] TASK_ID [PHASE]. When components can
            // be discovered, the first positional is a component
            // only when it names one, so `task log TASK PHASE` and
            // `task log maerg TASK PHASE` both resolve. Outside a
            // project discovery is unavailable, so fall back to the
            // positional rule (first is the component when there
            // are two or three positionals).
            let discoverable = context::ProjectContext::resolve(None)
                .and_then(|project| {
                    crate::project_state::inspect_artifacts(&project.project_dir).map(|_| ())
                })
                .is_ok();
            let (component_dir, tail) =
                if args.len() >= 2 && (first_positional_is_component(&args) || !discoverable) {
                    (Some(PathBuf::from(&args[0])), args[1..].to_vec())
                } else {
                    (None, args)
                };
            if !(1..=2).contains(&tail.len()) {
                return Err(usage_error(format!(
                    "expected TASK_ID [PHASE] after an optional COMPONENT_DIR, got {} positional argument(s)",
                    tail.len()
                )));
            }
            TaskCommand::Log {
                args: Vec::new(),
                component_dir,
                task_id: tail[0].clone(),
                phase: tail.get(1).cloned(),
                _unparsed: Default::default(),
            }
        }
        TaskCommand::Recover {
            args, disposition, ..
        } => {
            let (component_dir, tail) = split_component_and_tail(args, 2)?;
            TaskCommand::Recover {
                args: Vec::new(),
                component_dir,
                task_id: tail[0].clone(),
                attempt_id: tail[1].clone(),
                disposition,
                _unparsed: Default::default(),
            }
        }
        TaskCommand::Finalize {
            args,
            commit,
            reason,
            ..
        } => {
            let (component_dir, tail) = split_component_and_tail(args, 3)?;
            let disposition = disposition_argument_from(tail[2].clone())?;
            TaskCommand::Finalize {
                args: Vec::new(),
                component_dir,
                task_id: tail[0].clone(),
                attempt_id: tail[1].clone(),
                disposition,
                commit,
                reason,
                _unparsed: Default::default(),
            }
        }
        other => other,
    };
    Ok(Command::Task { command: task })
}

/// Handles `kvist` with no command: inside a project it answers "where do I
/// stand and what is next?" with the same overview as `kvist status` plus a
/// help pointer; outside a project it prints the guided help.
fn bare_invocation(json: bool) -> Result<CommandOutput> {
    use clap::CommandFactory;

    if !json && std::io::stdin().is_terminal() && std::io::stdout().is_terminal() {
        let directory = context::ProjectContext::resolve(None)
            .map(|project| project.project_dir)
            .or_else(|error| {
                if matches!(error, KvistError::NotInProject { .. }) {
                    std::env::current_dir().map_err(|source| KvistError::Io {
                        operation: "resolve workspace directory",
                        path: PathBuf::from("."),
                        source,
                    })
                } else {
                    Err(error)
                }
            })?;
        crate::bark::run_shell_at(&directory, &context::current_dir()?)?;
        return Ok(CommandOutput::none());
    }
    match context::ProjectContext::resolve(None) {
        Ok(project) => {
            let inspection = project_state::inspect(&project.project_dir)?;
            if json {
                let report =
                    status::render(&inspection, status::StatusFormat::Json, false, false, false);
                Ok(CommandOutput::message(format!(
                    r#"{{"status":"success","command":"status","report":{report}}}"#,
                )))
            } else {
                let mut text = status::render_summary_markdown(&inspection, false);
                text.push_str("\n\ntip: run `kvist help` for all commands");
                Ok(CommandOutput::message(text))
            }
        }
        Err(KvistError::NotInProject { .. }) => {
            if json {
                Ok(CommandOutput::json(json!({
                    "status": "success", "command": "help",
                    "usage": Cli::command().render_long_help().to_string(),
                    "hint": "Run `kvist init <DIR>` to create a project."
                })))
            } else {
                Ok(CommandOutput::message(crate::presentation::document(
                    "Kvist",
                    &crate::presentation::fence(
                        &Cli::command().render_long_help().to_string(),
                        "text",
                    ),
                )))
            }
        }
        Err(error) => Err(error),
    }
}

fn task_status_name(status: crate::task_queue::TaskStatus) -> &'static str {
    match status {
        crate::task_queue::TaskStatus::Pending => "pending",
        crate::task_queue::TaskStatus::InProgress => "in-progress",
        crate::task_queue::TaskStatus::Blocked => "blocked",
        crate::task_queue::TaskStatus::AwaitingDecision => "awaiting-decision",
        crate::task_queue::TaskStatus::Completed => "completed",
    }
}

fn execute_proposal(command: ProposalCommand, json: bool) -> Result<CommandOutput> {
    let resolve_root = |explicit: Option<&Path>| -> Result<PathBuf> {
        Ok(context::ProjectContext::resolve(explicit)?.project_dir)
    };
    let render_record = |action: &str, record: &crate::forma::ProposalRecord| -> CommandOutput {
        if json {
            CommandOutput::json(serde_json::json!({
                "status": "success",
                "command": format!("proposal-{action}"),
                "proposal": record,
            }))
        } else {
            CommandOutput::message(crate::forma::render_record_markdown(record))
        }
    };

    match command {
        ProposalCommand::New {
            title,
            kind,
            targets,
            id,
            project,
        } => {
            let root = resolve_root(project.as_deref())?;
            let record = crate::forma::create_proposal(
                &root,
                &title,
                kind,
                &targets,
                id.as_deref(),
                None,
                crate::forma::ProposalProvenance::User,
            )?;
            Ok(render_record("new", &record))
        }
        ProposalCommand::List {
            status,
            component,
            all,
            project,
        } => {
            let root = resolve_root(project.as_deref())?;
            let items = crate::forma::list_proposals(
                &root,
                &crate::forma::ListFilter {
                    status,
                    component,
                    include_closed: all,
                },
            )?;
            if json {
                Ok(CommandOutput::json(serde_json::json!({
                    "status": "success",
                    "command": "proposal-list",
                    "schema_version": crate::forma::PROPOSAL_SCHEMA_VERSION,
                    "total_count": items.len(),
                    "items": items,
                })))
            } else {
                Ok(CommandOutput::message(crate::forma::render_list_markdown(
                    &items,
                )))
            }
        }
        ProposalCommand::Show { id, project } => {
            let root = resolve_root(project.as_deref())?;
            let record = crate::forma::get_proposal(&root, &id)?;
            Ok(render_record("show", &record))
        }
        ProposalCommand::Sync {
            id,
            title,
            targets,
            project,
        } => {
            let root = resolve_root(project.as_deref())?;
            let targets_opt = (!targets.is_empty()).then_some(targets.as_slice());
            let record = crate::forma::sync_proposal(&root, &id, title.as_deref(), targets_opt)?;
            Ok(render_record("sync", &record))
        }
        ProposalCommand::Import {
            file,
            into,
            title,
            kind,
            targets,
            project,
        } => {
            let root = resolve_root(project.as_deref())?;
            let record = crate::forma::import_proposal(
                &root,
                &file,
                into.as_deref(),
                title.as_deref(),
                kind,
                &targets,
            )?;
            Ok(render_record("import", &record))
        }
        ProposalCommand::Submit { id, project } => {
            let root = resolve_root(project.as_deref())?;
            let record = crate::forma::submit_for_review(&root, &id)?;
            Ok(render_record("submit", &record))
        }
        ProposalCommand::Review {
            id,
            role,
            reviewer,
            verdict,
            findings,
            summary,
            project,
        } => {
            let root = resolve_root(project.as_deref())?;
            let record = crate::forma::record_review(
                &root,
                &id,
                role,
                &reviewer,
                verdict,
                findings,
                summary.as_deref(),
            )?;
            Ok(render_record("review", &record))
        }
        ProposalCommand::Accept {
            id,
            revision,
            digest,
            rationale,
            exception,
            project,
        } => {
            let root = resolve_root(project.as_deref())?;
            let record = crate::forma::accept_proposal(
                &root,
                &id,
                revision,
                &digest,
                &rationale,
                exception.as_deref(),
            )?;
            Ok(render_record("accept", &record))
        }
        ProposalCommand::Reject {
            id,
            revision,
            digest,
            rationale,
            project,
        } => {
            let root = resolve_root(project.as_deref())?;
            let record = crate::forma::reject_proposal(&root, &id, revision, &digest, &rationale)?;
            Ok(render_record("reject", &record))
        }
        ProposalCommand::Withdraw {
            id,
            rationale,
            project,
        } => {
            let root = resolve_root(project.as_deref())?;
            let record = crate::forma::withdraw_proposal(&root, &id, &rationale)?;
            Ok(render_record("withdraw", &record))
        }
        ProposalCommand::Supersede {
            id,
            by,
            rationale,
            project,
        } => {
            let root = resolve_root(project.as_deref())?;
            let record = crate::forma::supersede_proposal(&root, &id, &by, &rationale)?;
            Ok(render_record("supersede", &record))
        }
        ProposalCommand::Close {
            id,
            summary,
            project,
        } => {
            let root = resolve_root(project.as_deref())?;
            let record = crate::forma::close_proposal(&root, &id, &summary)?;
            Ok(render_record("close", &record))
        }
    }
}

fn component_review_output(component: Option<&Path>, json: bool) -> Result<CommandOutput> {
    let project = context::ProjectContext::resolve(None)?;
    let component = project.resolve_component(component)?;
    let config = config::load(&project.project_dir)?;
    let context = task_commands::validate_accept_context(&project.project_dir, &component)?;
    let (path, report) = task_commands::review::review_intent(&context, &config)?;
    let id = path
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.strip_suffix(".receipt.json"))
        .ok_or_else(|| KvistError::AgentEvidenceFailed {
            reason: "invalid written review receipt identity".into(),
        })?;
    let next = format!(
        "kvist component accept {} --review-ack {id}",
        task_commands::decisions::shell_token(&component.to_string_lossy())
    );
    Ok(CommandOutput::message(if json {
        serde_json::json!({
            "status":"success","command":"component-review","component_dir":context.component_dir,
            "receipt_id":id,"receipt_path":path,"report":report,"next_command":next
        })
        .to_string()
    } else {
        format!(
            "## Advisory component intent review\n\n{report}\n\nReceipt: `{}`\n\nTo acknowledge this receipt and accept this intent, run `{next}`. This does not certify implementation.",
            path.display()
        )
    }))
}

fn task_planning_output(
    component: &Path,
    operation: impl FnOnce(&Path, &Path) -> Result<task_commands::decisions::Output>,
    json: bool,
) -> Result<CommandOutput> {
    let project = context::ProjectContext::resolve(None)?;
    let component = project.resolve_component(Some(component))?;
    let output = operation(&project.project_dir, &component)?;
    Ok(CommandOutput::message(if json {
        serde_json::json!({"status":"success","component_dir":component.to_string_lossy(),"plan":output.response()}).to_string()
    } else {
        output.markdown(&component)
    }))
}

/// Resolve the standalone `skott` executable: an explicit path via the
/// `KVIST_SKOTT` environment variable, otherwise the first `skott`
/// found on `PATH`. Returns an actionable message when it is not installed, so a
/// missing agent fails closed rather than falling back to unconstrained host
/// execution.
fn resolve_skott() -> std::result::Result<PathBuf, String> {
    let explicit = std::env::var_os("KVIST_SKOTT");
    let path = std::env::var_os("PATH");
    resolve_skott_from(explicit, path)
}

/// Pure resolution used by [`resolve_skott`]. An explicit executable path
/// wins; otherwise the `PATH` directories are scanned for an `skott` file.
/// Kept free of direct I/O so it is unit-testable without touching the process
/// environment.
fn resolve_skott_from(
    explicit: Option<std::ffi::OsString>,
    path: Option<std::ffi::OsString>,
) -> std::result::Result<PathBuf, String> {
    if let Some(path) = explicit {
        let candidate = PathBuf::from(path);
        if candidate.is_file() {
            return Ok(candidate);
        }
        return Err(format!(
            "KVIST_SKOTT points at `{}` which is not an executable file",
            candidate.display()
        ));
    }
    let Some(paths) = path else {
        return Err("PATH is not set; cannot locate the skott executable".to_owned());
    };
    for dir in std::env::split_paths(&paths) {
        let candidate = dir.join("skott");
        if candidate.is_file() {
            return Ok(candidate);
        }
    }
    Err(
        "the `skott` executable was not found on PATH; build it with \
         `cargo build -p skott` and add its output to PATH, or set \
         KVIST_SKOTT to its path"
            .to_owned(),
    )
}

/// Resolve a role-name argument to its configured role profile, mirroring the
/// selection the interactive and headless skott paths perform.
fn resolve_role_config<'a>(
    config: &'a crate::config::ProjectConfig,
    role_name: &str,
) -> Result<&'a crate::config::RoleConfig> {
    let profile = match role_name {
        "developer" => &config.agent.developer,
        "architect" => &config.agent.architect,
        "security-reviewer" | "security_reviewer" => &config.agent.security_reviewer,
        _ => {
            return Err(KvistError::AgentSetupFailed {
                reason: format!("unknown role profile: {role_name}"),
            });
        }
    };
    Ok(profile)
}

const HOST_AUTONOMOUS_CAP: u32 = 50;

/// Launch the standalone `skott` shell for an interactive, sandboxed
/// custom prompt. Kvist supplies the authored prompt and the preselected model
/// and thinking effort, and inherits the child's stdio so the terminal UI is the
/// transcript; the child's exit status is surfaced.
///
/// Returns `Ok(true)` when delegation happened, `Ok(false)` when there is no
/// interactive terminal (so the caller can run the prompt headless instead),
/// and `Err` on a recoverable failure.
fn delegate_interactive_prompt(
    prompt: &str,
    role_name: &str,
    model: Option<&str>,
    effort: Option<sav::ReasoningEffort>,
    allow_host_execution: bool,
    multi_turn: bool,
) -> Result<bool> {
    if !std::io::stdin().is_terminal() {
        return Ok(false);
    }

    let binary = resolve_skott().map_err(|reason| KvistError::AgentSetupFailed {
        reason: format!("could not start skott: {reason}"),
    })?;

    let current_dir = context::ProjectContext::resolve(None)?.project_dir;
    let config = crate::config::load(&current_dir)?;
    let role_config = resolve_role_config(&config, role_name)?;
    // Preselect the model the role is configured to use; an explicit `--model`
    // override wins. The id must exist in skott's own configuration.
    let model = model.unwrap_or(&role_config.profile);
    let effort = effort.unwrap_or_else(|| config.agent.effort_for_model(role_config.role, model));

    let mut command = std::process::Command::new(&binary);
    command
        .stdin(std::process::Stdio::inherit())
        .stdout(std::process::Stdio::inherit())
        .stderr(std::process::Stdio::inherit())
        .current_dir(&current_dir);
    command.args(["--model", model, "--effort", effort.as_str()]);
    if allow_host_execution {
        let turns = if multi_turn { HOST_AUTONOMOUS_CAP } else { 1 };
        command
            .arg("--allow-host-execution")
            .arg("--max-turns")
            .arg(turns.to_string());
    }
    // The prompt is positional; skott prefills and auto-starts it.
    command.arg(prompt);

    let status = command.status().map_err(|source| KvistError::Io {
        operation: "run skott",
        path: binary,
        source,
    })?;
    if !status.success() {
        return Err(KvistError::AgentSetupFailed {
            reason: format!("skott exited with status {status}"),
        });
    }
    Ok(true)
}

/// Run a custom prompt headless through the standalone `skott` shell.
/// The same sandboxed, multi-turn loop the interactive shell uses runs without
/// a terminal: stdout (plain answer, or NDJSON events with `--json`) is
/// inherited by the caller, stderr carries diagnostics, and the child's exit
/// status is surfaced.
///
/// Maerg chooses sandbox-only headless execution, so
/// `--allow-host-execution` is rejected here; the host-execution opt-out
/// remains an interactive escape hatch only.
fn run_headless_prompt(
    prompt: &str,
    role_name: &str,
    model: Option<&str>,
    effort: Option<sav::ReasoningEffort>,
    allow_host_execution: bool,
    json_output: bool,
) -> Result<()> {
    if allow_host_execution {
        return Err(KvistError::AgentSetupFailed {
            reason: "--allow-host-execution is not available for headless prompt \
             execution; the host-execution opt-out is interactive only. \
             Run `kvist prompt` at a terminal to acknowledge host execution, \
             or drop the flag for sandboxed headless work."
                .to_owned(),
        });
    }

    let binary = resolve_skott().map_err(|reason| KvistError::AgentSetupFailed {
        reason: format!("could not start skott: {reason}"),
    })?;

    let current_dir = context::ProjectContext::resolve(None)?.project_dir;
    let config = crate::config::load(&current_dir)?;
    let role_config = resolve_role_config(&config, role_name)?;
    // Preselect the model the role is configured to use; an explicit `--model`
    // override wins. The id must exist in skott's own configuration.
    let model = model.unwrap_or(&role_config.profile);
    let effort = effort.unwrap_or_else(|| config.agent.effort_for_model(role_config.role, model));

    let mut command = std::process::Command::new(&binary);
    command
        .stdin(std::process::Stdio::inherit())
        .stdout(std::process::Stdio::inherit())
        .stderr(std::process::Stdio::inherit())
        .current_dir(&current_dir)
        .arg("--headless");
    if json_output {
        command.arg("--json");
    }
    command.args(["--model", model, "--effort", effort.as_str()]);
    // The prompt is positional; skott submits it and exits after the
    // run, reporting the final disposition through the NDJSON stream.
    command.arg(prompt);

    let status = command.status().map_err(|source| KvistError::Io {
        operation: "run skott",
        path: binary,
        source,
    })?;
    if !status.success() {
        return Err(KvistError::AgentSetupFailed {
            reason: format!("skott exited with status {status}"),
        });
    }
    Ok(())
}

/// Resolves the configuration scope for an agent command.
///
/// Agent configuration exists per project and per user. Inside a project the
/// project configuration is the scope; outside a project the commands target
/// the global user configuration, exactly as if `--global` had been passed,
/// so configuring agents never requires a project that may not exist yet.
/// Returns `(directory, effective_global)`: the directory whose `kvist.toml`
/// holds the project configuration when not global, and a usable base
/// directory otherwise.
fn execute_model_settings(command: &AgentCommand, json: bool) -> Result<CommandOutput> {
    let (project, _) = agent_scope()?;
    match command {
        AgentCommand::Show { name, registry } => {
            let inspection = model_settings::inspect_with_registry(&project, registry.as_deref())?;
            let profile = inspection
                .profiles
                .iter()
                .find(|p| p.name == *name && p.effective)
                .or_else(|| inspection.profiles.iter().find(|p| p.name == *name))
                .ok_or_else(|| {
                    model_settings::failure(format!(
                        "model profile `{name}` is not configured; run `kvist agent setup`"
                    ))
                })?;
            if json {
                Ok(CommandOutput::json(json!({
                    "status": "success", "command": "agent-show", "profile": profile,
                })))
            } else {
                Ok(CommandOutput::message(profile.details_markdown()))
            }
        }
        AgentCommand::Enable {
            name,
            registry,
            expected_revision,
            ..
        }
        | AgentCommand::Disable {
            name,
            registry,
            expected_revision,
            ..
        } => {
            let change = if matches!(command, AgentCommand::Enable { .. }) {
                model_settings::RegistryChange::Enable
            } else {
                model_settings::RegistryChange::Disable
            };
            registry_mutation_output(&project, registry, name, expected_revision, change, json)
        }
        _ => Err(model_settings::failure(
            "unsupported model settings operation",
        )),
    }
}

fn registry_mutation_output(
    project: &Path,
    registry: &Path,
    name: &str,
    expected_revision: &str,
    change: model_settings::RegistryChange,
    json: bool,
) -> Result<CommandOutput> {
    let report =
        model_settings::mutate_registry(project, registry, name, expected_revision, change)?;
    let command = match change {
        model_settings::RegistryChange::Enable => "agent-enable",
        model_settings::RegistryChange::Disable => "agent-disable",
        model_settings::RegistryChange::Remove => "agent-remove",
    };
    if json {
        Ok(CommandOutput::json(json!({
            "status": "success", "command": command, "message": report.message,
            "warnings": report.warnings, "mutation": {
                "fallback": report.fallback, "source": report.source.to_string_lossy(),
                "previous_revision": report.previous_revision, "revision": report.revision,
            },
        })))
    } else {
        let warnings = report
            .warnings
            .iter()
            .map(|warning| format!("- {warning}"))
            .collect::<Vec<_>>()
            .join("\n");
        Ok(CommandOutput::message(format!(
            "{}\n\nWarnings:\n{warnings}",
            report.message
        )))
    }
}

fn remove_agent_models(
    config_path: &Path,
    project: &Path,
    project_local: bool,
    name: Option<&str>,
    all: bool,
    expected_revision: Option<&str>,
) -> Result<String> {
    if all {
        // This intentionally resets this configuration's bindings, not every
        // shared definition or another configuration's roles.
        return wizard::remove_all_models(config_path, project, project_local);
    }
    let name = name.ok_or_else(|| {
        model_settings::failure(
            "specify a model name or use --all to clear this configuration's bindings",
        )
    })?;
    let inspection = model_settings::inspect(project)?;
    if let Some(expected_revision) = expected_revision {
        let report = model_settings::remove_local_profile(
            project,
            config_path,
            project_local,
            name,
            expected_revision,
        )?;
        return Ok(format!(
            "{}\n\n{}",
            report.message,
            report.warnings.join("\n")
        ));
    }
    if let Some(profile) = inspection
        .profiles
        .iter()
        .find(|p| p.name == name && p.registry_backed)
    {
        return Err(model_settings::failure(format!(
            "profile `{name}` is defined in registry `{}`, not a removable local alias. Inspect `kvist agent show {name}` then explicitly acknowledge its source with --registry PATH --expected-revision DIGEST. Reassign or unassign project/user roles first. Unknown external consumers may be affected.",
            profile.source.path.display(),
        )));
    }
    if inspection
        .profiles
        .iter()
        .any(|profile| profile.name == name && !profile.references.is_empty())
    {
        return Err(model_settings::failure(format!(
            "profile `{name}` has project/user role references; reassign or unassign them with `agent role set` / `agent role clear` first (--global for user roles). No references were cleared."
        )));
    }
    wizard::remove_model(config_path, project, project_local, name)
}

fn agent_scope() -> Result<(PathBuf, bool)> {
    match context::ProjectContext::resolve(None) {
        Ok(project) => Ok((project.project_dir, false)),
        Err(KvistError::NotInProject { .. }) => Ok((global_user_config_dir()?, true)),
        Err(error) => Err(error),
    }
}

/// The directory containing the global user configuration file.
fn global_user_config_dir() -> Result<PathBuf> {
    config::global_user_config_path()
        .and_then(|path| path.parent().map(PathBuf::from))
        .ok_or_else(|| KvistError::AgentSetupFailed {
            reason: "cannot resolve user configuration directory".to_owned(),
        })
}

/// The configuration file an agent command operates on for one scope.
fn agent_config_path(current_dir: &Path, global: bool) -> Result<PathBuf> {
    if global {
        config::global_user_config_path().ok_or_else(|| KvistError::AgentSetupFailed {
            reason: "cannot resolve user configuration directory".to_owned(),
        })
    } else {
        Ok(current_dir.join("kvist.toml"))
    }
}

fn validate_component_documents(
    component_dir: &std::path::Path,
) -> Result<Vec<(PathBuf, component_documents::DocumentValidation)>> {
    [
        component_documents::DocumentKind::Requirements,
        component_documents::DocumentKind::Contract,
        component_documents::DocumentKind::Design,
    ]
    .into_iter()
    .map(|kind| {
        let path = component_dir.join(kind.filename());
        let validation = component_documents::validate_file(kind, &path)?;
        Ok((path, validation))
    })
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::error::ErrorKind;

    #[test]
    fn bulk_agent_reset_cannot_silently_ignore_a_definition_revision_pin() {
        let error = Cli::try_parse_from([
            "kvist",
            "agent",
            "remove",
            "--all",
            "--expected-revision",
            "sha256:pin",
        ])
        .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::ArgumentConflict);
    }

    #[test]
    fn decisions_require_visible_component_and_exact_application_approval() {
        assert!(Cli::try_parse_from(["kvist", "decision"]).is_err());
        assert!(Cli::try_parse_from(["kvist", "decision", "maerg"]).is_ok());
        assert!(Cli::try_parse_from(["kvist", "decision", "maerg", "do", "7"]).is_ok());
        assert!(Cli::try_parse_from(["kvist", "decision", "maerg", "do", "0"]).is_err());
        assert!(
            Cli::try_parse_from([
                "kvist",
                "decision",
                "maerg",
                "plan",
                "--catalog",
                "sha256:pin"
            ])
            .is_err()
        );
        assert!(
            Cli::try_parse_from([
                "kvist",
                "decision",
                "maerg",
                "plan",
                "--option",
                "investigate",
                "--catalog",
                "sha256:pin"
            ])
            .is_ok()
        );
        assert!(Cli::try_parse_from(["kvist", "decision", "maerg", "show", "audit"]).is_ok());
        assert!(Cli::try_parse_from(["kvist", "decision", "maerg", "apply", "plan"]).is_err());
        assert!(
            Cli::try_parse_from([
                "kvist",
                "decision",
                "maerg",
                "apply",
                "plan",
                "--approve",
                "sha256:abc",
                "--continue",
            ])
            .is_ok()
        );
        assert!(
            Cli::try_parse_from([
                "kvist",
                "decision",
                "maerg",
                "plan",
                "--task",
                "audit",
                "--import",
                "draft.json",
                "--review-exception",
                "Human-reviewed offline draft",
            ])
            .is_ok()
        );
    }

    #[test]
    fn decision_command_words_can_be_explicit_component_paths() {
        for name in ["show", "options", "discuss", "plan", "apply"] {
            let component = format!("./{name}");
            let parsed = Cli::try_parse_from(["kvist", "decision", &component]).unwrap();
            assert!(
                matches!(parsed.command, Some(Command::Decision { component_dir, command: None })
                if component_dir.as_path() == std::path::Path::new(&component))
            );
        }
    }

    /// Parses and completes the positional normalization a dispatched command
    /// goes through.
    fn normalized(cli: Cli) -> Command {
        normalize_task_positionals(cli.command.expect("a command was parsed"))
            .expect("positional normalization succeeds")
    }

    #[test]
    fn parses_shell_with_the_current_directory_by_default() {
        let cli = Cli::try_parse_from(["kvist", "shell"]).expect("valid shell command");

        let Some(Command::Shell { path: project }) = cli.command else {
            panic!("expected shell command");
        };

        assert_eq!(project, None);
    }

    #[test]
    fn parses_init_with_the_current_directory_by_default() {
        let cli = Cli::try_parse_from(["kvist", "init"]).expect("valid init command");

        let Some(Command::Init { path: project }) = cli.command else {
            panic!("expected init command");
        };

        assert_eq!(project, None);
    }

    #[test]
    fn parses_tree_with_an_explicit_project_directory() {
        let cli =
            Cli::try_parse_from(["kvist", "tree", "projects/demo"]).expect("valid tree command");

        let Some(Command::Tree { path: project }) = cli.command else {
            panic!("expected tree command");
        };

        assert_eq!(project, Some(PathBuf::from("projects/demo")));
    }

    #[test]
    fn prompt_command_parses_multi_turn_flag() {
        let cli = Cli::try_parse_from(["kvist", "prompt", "refactor this", "--multi-turn"])
            .expect("valid prompt command");
        let Some(Command::Prompt { multi_turn, .. }) = cli.command else {
            panic!("expected prompt command");
        };
        assert!(multi_turn, "--multi-turn opts into an autonomous loop");
    }

    #[test]
    fn prompt_command_defaults_to_a_single_model_turn() {
        let cli = Cli::try_parse_from(["kvist", "prompt", "explain this"]).expect("valid prompt");
        let Some(Command::Prompt { multi_turn, .. }) = cli.command else {
            panic!("expected prompt command");
        };
        assert!(!multi_turn, "a prompt defaults to a single model turn");
    }

    #[test]
    fn resolve_skott_prefers_explicit_file_path() {
        // An explicit `KVIST_SKOTT` wins when it names an executable file,
        // even when a different `skott` also sits on `PATH`.
        let dir = tempfile::TempDir::new().expect("temp dir");
        let explicit = dir.path().join("explicit-skott");
        std::fs::write(&explicit, "").expect("seed explicit executable");
        let on_path = dir.path().join("path-skott");
        std::fs::write(&on_path, "").expect("seed path executable");
        let path_value = on_path.to_string_lossy().into_owned();
        let resolved = resolve_skott_from(
            Some(std::ffi::OsString::from(explicit.clone())),
            Some(std::ffi::OsString::from(path_value)),
        )
        .expect("the explicit path should resolve");
        assert_eq!(resolved, explicit);
    }

    #[test]
    fn resolve_skott_rejects_a_non_file_explicit_path() {
        // An explicit path that is not an executable file fails closed rather
        // than falling back to the host path.
        let dir = tempfile::TempDir::new().expect("temp dir");
        let not_a_file = dir.path().join("is-a-directory");
        std::fs::create_dir_all(&not_a_file).expect("create directory");
        let message = resolve_skott_from(Some(not_a_file.into_os_string()), None)
            .expect_err("a directory is not an executable file");
        assert!(
            message.contains("not an executable file"),
            "expected a not-an-executable-file message, got: {message}"
        );
    }

    #[test]
    fn resolve_skott_scans_path_for_the_binary() {
        // Without an explicit path, the first `skott` file found on `PATH`
        // wins.
        let dir = tempfile::TempDir::new().expect("temp dir");
        let found = dir.path().join("skott");
        std::fs::write(&found, "").expect("seed executable");
        let path_value = dir.path().to_string_lossy().into_owned();
        let resolved = resolve_skott_from(None, Some(std::ffi::OsString::from(path_value)))
            .expect("the PATH binary should resolve");
        assert_eq!(resolved, found);
    }

    #[test]
    fn resolve_skott_fails_closed_when_absent_from_path() {
        // Empty PATH yields the actionable not-found message rather than a panic.
        let message = resolve_skott_from(None, Some(std::ffi::OsString::new()))
            .expect_err("a binary missing from PATH should fail closed");
        assert!(
            message.contains("was not found on PATH"),
            "expected a not-found message, got: {message}"
        );
    }

    #[test]
    fn parses_doctor_with_the_current_directory_by_default() {
        let cli = Cli::try_parse_from(["kvist", "doctor"]).expect("valid doctor command");

        let Some(Command::Doctor {
            path: project,
            component: None,
        }) = cli.command
        else {
            panic!("expected doctor command");
        };

        assert_eq!(project, None);
    }

    #[test]
    fn parses_validate_with_an_explicit_project_directory() {
        let cli = Cli::try_parse_from([
            "kvist",
            "validate",
            "/path/to/project",
            "--component",
            "nested/component",
        ])
        .expect("valid validate command");

        let Some(Command::Validate {
            path: project,
            component,
        }) = cli.command
        else {
            panic!("expected validate command");
        };

        assert_eq!(project, Some(PathBuf::from("/path/to/project")));
        assert_eq!(component, Some(PathBuf::from("nested/component")));
    }

    #[test]
    fn parses_validate_with_the_current_directory_by_default() {
        let cli = Cli::try_parse_from(["kvist", "validate"]).expect("valid validate command");

        let Some(Command::Validate {
            path: project,
            component: None,
        }) = cli.command
        else {
            panic!("expected validate command");
        };

        assert_eq!(project, None);
    }

    #[test]
    fn parses_component_creation() {
        let cli = Cli::try_parse_from(["kvist", "component", "new", "src/network"])
            .expect("valid component creation command");

        let Some(Command::Component {
            command: ComponentCommand::New { component_dir },
        }) = cli.command
        else {
            panic!("expected component new command");
        };

        assert_eq!(component_dir, PathBuf::from("src/network"));
    }

    #[test]
    fn parses_component_validation() {
        let cli = Cli::try_parse_from(["kvist", "component", "validate", "src/network"])
            .expect("valid component validation command");

        let Some(Command::Component {
            command: ComponentCommand::Validate { component_dirs },
        }) = cli.command
        else {
            panic!("expected component validate command");
        };

        assert_eq!(component_dirs, vec![PathBuf::from("src/network")]);
    }

    #[test]
    fn parses_convert_command() {
        let cli = Cli::try_parse_from(["kvist", "convert", "/path/to/project"])
            .expect("valid convert command");

        let Some(Command::Convert { project_dir }) = cli.command else {
            panic!("expected convert command");
        };

        assert_eq!(project_dir, PathBuf::from("/path/to/project"));
    }

    #[test]
    fn parses_task_next_command() {
        let cli =
            Cli::try_parse_from(["kvist", "task", "next", "src"]).expect("valid task next command");

        let Some(Command::Task {
            command: TaskCommand::Next { component_dirs },
        }) = cli.command
        else {
            panic!("expected task next command");
        };

        assert_eq!(component_dirs, vec![PathBuf::from("src")]);
    }

    #[test]
    fn parses_task_transition_command() {
        let cli = Cli::try_parse_from([
            "kvist",
            "task",
            "transition",
            "src",
            "task-1",
            "in-progress",
        ])
        .expect("valid task transition command");

        let Command::Task {
            command:
                TaskCommand::Transition {
                    component_dir,
                    task_ids,
                    status,
                    reason,
                    ..
                },
        } = normalized(cli)
        else {
            panic!("expected task transition command");
        };

        assert_eq!(component_dir, Some(PathBuf::from("src")));
        assert_eq!(task_ids, vec!["task-1".to_owned()]);
        assert_eq!(status, TaskStatusArgument::InProgress);
        assert_eq!(reason, None);
    }

    #[test]
    fn parses_task_transition_command_with_reason() {
        let cli = Cli::try_parse_from([
            "kvist",
            "task",
            "transition",
            "src",
            "task-1",
            "blocked",
            "--reason",
            "waiting on PR",
        ])
        .expect("valid task transition with reason command");

        let Command::Task {
            command:
                TaskCommand::Transition {
                    component_dir,
                    task_ids,
                    status,
                    reason,
                    ..
                },
        } = normalized(cli)
        else {
            panic!("expected task transition command");
        };

        assert_eq!(component_dir, Some(PathBuf::from("src")));
        assert_eq!(task_ids, vec!["task-1".to_owned()]);
        assert_eq!(status, TaskStatusArgument::Blocked);
        assert_eq!(reason, Some("waiting on PR".to_string()));
    }

    #[test]
    fn parses_task_transition_multiple_tasks() {
        let cli = normalized(
            Cli::try_parse_from([
                "kvist",
                "task",
                "transition",
                "src",
                "task-1",
                "task-2",
                "pending",
            ])
            .expect("multi-task transition parses"),
        );

        let Command::Task {
            command:
                TaskCommand::Transition {
                    component_dir,
                    task_ids,
                    status,
                    ..
                },
        } = cli
        else {
            panic!("expected task transition command");
        };

        assert_eq!(component_dir, Some(PathBuf::from("src")));
        assert_eq!(task_ids, vec!["task-1".to_owned(), "task-2".to_owned()]);
        assert_eq!(status, TaskStatusArgument::Pending);
    }

    #[test]
    fn parses_task_run_command() {
        let cli = normalized(
            Cli::try_parse_from(["kvist", "task", "run", "src", "task-1"])
                .expect("valid task run command"),
        );

        let Command::Task {
            command:
                TaskCommand::Run(RunArguments {
                    component_dirs,
                    task_ids,
                    stream,
                    ..
                }),
        } = cli
        else {
            panic!("expected task run command");
        };

        assert_eq!(component_dirs, vec![PathBuf::from("src")]);
        assert_eq!(task_ids, vec!["task-1".to_owned()]);
        assert!(!stream);
    }

    #[test]
    fn parses_task_run_command_with_omitted_task_id() {
        let cli = normalized(
            Cli::try_parse_from(["kvist", "task", "run", "src"])
                .expect("valid task run command without a task id"),
        );

        let Command::Task {
            command:
                TaskCommand::Run(RunArguments {
                    component_dirs,
                    task_ids,
                    stream,
                    ..
                }),
        } = cli
        else {
            panic!("expected task run command");
        };

        assert_eq!(component_dirs, vec![PathBuf::from("src")]);
        assert!(task_ids.is_empty());
        assert!(!stream);
    }

    #[test]
    fn parses_task_run_command_with_task_id() {
        let cli = normalized(
            Cli::try_parse_from(["kvist", "task", "run", "src", "task-1", "--stream"])
                .expect("valid task run command with task id"),
        );

        let Command::Task {
            command:
                TaskCommand::Run(RunArguments {
                    component_dirs,
                    task_ids,
                    stream,
                    ..
                }),
        } = cli
        else {
            panic!("expected task run command");
        };

        assert_eq!(component_dirs, vec![PathBuf::from("src")]);
        assert_eq!(task_ids, vec!["task-1".to_owned()]);
        assert!(stream);
    }

    #[test]
    fn task_run_without_component_is_continuous() {
        let cli = normalized(
            Cli::try_parse_from(["kvist", "task", "run"])
                .expect("task run without component is valid"),
        );
        let Command::Task {
            command:
                TaskCommand::Run(RunArguments {
                    component_dirs,
                    task_ids,
                    ..
                }),
        } = cli
        else {
            panic!("expected task run command");
        };
        assert!(component_dirs.is_empty());
        assert!(task_ids.is_empty());
    }

    #[test]
    fn parses_task_run_multiple_components_and_tasks() {
        // Positional splitting is exercised through the pure helper with an
        // explicit known-component set, so the result does not depend on the
        // invoker's working directory or on the host's project state.
        let known: std::collections::BTreeSet<PathBuf> = ["sav", "skott", "src"]
            .into_iter()
            .map(PathBuf::from)
            .collect();
        // Flags such as `--stop-after-one` are consumed by clap before
        // normalization, so the helper sees only positionals.
        let (component_dirs, task_ids) = split_run_positionals_with_known(
            vec!["sav".to_owned(), "skott".to_owned()],
            Some(&known),
        )
        .unwrap();
        assert_eq!(
            component_dirs,
            vec![PathBuf::from("sav"), PathBuf::from("skott")]
        );
        assert!(task_ids.is_empty());

        let (component_dirs, task_ids) = split_run_positionals_with_known(
            vec!["src".to_owned(), "task-1".to_owned(), "task-2".to_owned()],
            Some(&known),
        )
        .unwrap();
        assert_eq!(component_dirs, vec![PathBuf::from("src")]);
        assert_eq!(task_ids, vec!["task-1".to_owned(), "task-2".to_owned()]);

        // A first positional that is not a known component falls back to
        // the historical single-component form.
        let (component_dirs, task_ids) = split_run_positionals_with_known(
            vec!["unknown".to_owned(), "task-1".to_owned()],
            Some(&known),
        )
        .unwrap();
        assert_eq!(component_dirs, vec![PathBuf::from("unknown")]);
        assert_eq!(task_ids, vec!["task-1".to_owned()]);

        // Discovery unavailable: the same fallback applies.
        let (component_dirs, task_ids) =
            split_run_positionals_with_known(vec!["sav".to_owned(), "skott".to_owned()], None)
                .unwrap();
        assert_eq!(component_dirs, vec![PathBuf::from("sav")]);
        assert_eq!(task_ids, vec!["skott".to_owned()]);
    }

    #[test]
    fn parses_top_level_run_alias_with_multiple_components() {
        let cli = Cli::try_parse_from(["kvist", "run", "sav", "skott"])
            .expect("top-level run alias parses");
        let Some(Command::Run(RunArguments { args, .. })) = cli.command else {
            panic!("expected run alias");
        };
        assert_eq!(args, vec!["sav".to_owned(), "skott".to_owned()]);
    }

    #[test]
    fn project_recovery_does_not_restore_manual_shelf_commands() {
        assert!(matches!(
            Cli::try_parse_from(["kvist", "recover", "--all", "--approve", "token"])
                .unwrap()
                .command,
            Some(Command::Recover {
                component_dir: None,
                command: None,
                all: true,
                approve: Some(_),
                yes: false,
            })
        ));
        assert!(Cli::try_parse_from(["kvist", "recover", "--all", "src"]).is_err());
        assert!(Cli::try_parse_from(["kvist", "recover", "src", "--approve", "token"]).is_err());
        assert!(
            Cli::try_parse_from(["kvist", "recover", "src", "shelf", "item", "restart"]).is_err()
        );
        assert!(Cli::try_parse_from(["kvist", "recover", "src", "run"]).is_ok());
    }

    #[test]
    fn parses_task_recover_command() {
        let cli = Cli::try_parse_from([
            "kvist",
            "task",
            "recover",
            "maerg",
            "task-1",
            "attempt-0001",
            "--disposition",
            "execution-did-not-start",
        ])
        .expect("valid recovery command");

        let Command::Task {
            command:
                TaskCommand::Recover {
                    component_dir,
                    task_id,
                    attempt_id,
                    disposition,
                    ..
                },
        } = normalized(cli)
        else {
            panic!("expected task recover command");
        };

        assert_eq!(component_dir, Some(PathBuf::from("maerg")));
        assert_eq!(task_id, "task-1");
        assert_eq!(attempt_id, "attempt-0001");
        assert!(matches!(
            disposition,
            RecoveryDispositionArgument::ExecutionDidNotStart
        ));
    }

    #[test]
    fn parses_task_log_command() {
        // Two positionals: the first is COMPONENT_DIR when it names
        // a discovered component, otherwise TASK_ID with the second
        // as PHASE. Outside a project the positional fallback
        // treats the first as the component.
        let cli = Cli::try_parse_from(["kvist", "task", "log", "maerg", "task-1"])
            .expect("valid task log command");

        let Command::Task {
            command:
                TaskCommand::Log {
                    component_dir,
                    task_id,
                    phase,
                    ..
                },
        } = normalized(cli)
        else {
            panic!("expected task log command");
        };

        // The invariant that must hold in every environment:
        // `task-1` is the task and no phase is selected. Whether
        // `maerg` resolves as the component depends on live
        // discovery from the test process's cwd, which other
        // tests may perturb; accept either resolution.
        assert_eq!(task_id, "task-1".to_string());
        assert_eq!(phase, None);
        assert!(
            component_dir.is_none() || component_dir.as_deref() == Some(Path::new("maerg")),
            "unexpected component_dir: {component_dir:?}"
        );
    }

    #[test]
    fn parses_task_log_phase_selector() {
        // `task log TASK PHASE` (no component) and
        // `task log COMPONENT TASK PHASE` both select the phase.
        for (argv, with_component) in [
            (
                vec!["kvist", "task", "log", "task-1", "task-1-write-tests"],
                false,
            ),
            (
                vec![
                    "kvist",
                    "task",
                    "log",
                    "maerg",
                    "task-1",
                    "task-1-write-tests",
                ],
                true,
            ),
        ] {
            let cli = Cli::try_parse_from(argv).expect("valid task log command");
            let Command::Task {
                command:
                    TaskCommand::Log {
                        component_dir,
                        task_id,
                        phase,
                        ..
                    },
            } = normalized(cli)
            else {
                panic!("expected task log command");
            };
            assert_eq!(task_id, "task-1");
            assert_eq!(phase.as_deref(), Some("task-1-write-tests"));
            if with_component {
                assert_eq!(component_dir, Some(PathBuf::from("maerg")));
            } else {
                assert_eq!(component_dir, None);
            }
        }
    }

    #[test]
    fn parses_task_replay_command() {
        let cli = Cli::try_parse_from([
            "kvist",
            "task",
            "replay",
            ".kvist/runs/session.jsonl",
            "--max-turns",
            "3",
        ])
        .expect("valid task replay command");

        let Some(Command::Task {
            command:
                TaskCommand::Replay {
                    session_file,
                    max_turns,
                },
        }) = cli.command
        else {
            panic!("expected task replay command");
        };

        assert_eq!(session_file, PathBuf::from(".kvist/runs/session.jsonl"));
        assert_eq!(max_turns, Some(3));
    }

    #[test]
    fn parses_task_approve_policy_command() {
        let cli = Cli::try_parse_from(["kvist", "task", "approve-policy", "/path/to/project"])
            .expect("valid task approve-policy command");

        let Some(Command::Task {
            command: TaskCommand::ApprovePolicy { path },
        }) = cli.command
        else {
            panic!("expected task approve-policy command");
        };

        assert_eq!(path, Some(PathBuf::from("/path/to/project")));
    }

    #[test]
    fn parses_task_unlock_command() {
        let cli = Cli::try_parse_from(["kvist", "task", "unlock", "src", "--force"])
            .expect("valid task unlock command");

        let Some(Command::Task {
            command:
                TaskCommand::Unlock {
                    component_dir,
                    force,
                },
        }) = cli.command
        else {
            panic!("expected task unlock command");
        };

        assert_eq!(component_dir, Some(PathBuf::from("src")));
        assert!(force);
    }

    #[test]
    fn help_exits_successfully() {
        let error = Cli::try_parse_from(["kvist", "--help"]).expect_err("help exits successfully");

        assert_eq!(error.kind(), ErrorKind::DisplayHelp);
        assert_eq!(KvistError::from(error).exit_code(), 0);
    }

    #[test]
    fn task_run_help_documents_continuous_and_exact_task_execution() {
        let error =
            Cli::try_parse_from(["kvist", "task", "run", "--help"]).expect_err("help exits");
        let help = error.to_string();
        assert!(!help.contains("an item prefix"));
        assert!(
            help.contains("continuously"),
            "help missing continuous execution semantics"
        );
        assert!(
            help.contains("Exact task ID"),
            "help missing exact task ID form"
        );
        assert!(help.contains("across the project"));
    }

    #[test]
    fn help_command_parses_the_closed_topic_set() {
        for topic in ["concepts", "lifecycle", "task-states"] {
            let cli = Cli::try_parse_from(["kvist", "help", topic]).expect("topic parses");
            let Some(Command::Help { topic: parsed }) = cli.command else {
                panic!("expected help command for {topic}");
            };
            assert_eq!(parsed, Some(HelpTopic::from_str(topic, true).unwrap()));
        }
        let cli = Cli::try_parse_from(["kvist", "help"]).expect("bare help parses");
        let Some(Command::Help { topic }) = cli.command else {
            panic!("expected help command");
        };
        assert!(topic.is_none());
        // An unknown topic is a parser error, not a silent success.
        assert!(Cli::try_parse_from(["kvist", "help", "bogus"]).is_err());
    }

    #[test]
    fn help_json_payload_is_structured_json() {
        let output = execute(
            Some(Command::Help {
                topic: Some(HelpTopic::Concepts),
            }),
            true,
        )
        .expect("help succeeds");
        let json: serde_json::Value =
            serde_json::from_str(&output.to_string()).expect("valid JSON payload");
        assert_eq!(json["status"], "success");
        assert_eq!(json["command"], "help");
        assert_eq!(json["topic"], "concepts");
        assert!(
            json["text"]
                .as_str()
                .is_some_and(|text| text.contains("Kvist core concepts"))
        );

        let output = execute(Some(Command::Help { topic: None }), true).expect("tour");
        let json: serde_json::Value =
            serde_json::from_str(&output.to_string()).expect("valid JSON payload");
        assert!(json["topic"].is_null());
        assert!(
            json["text"]
                .as_str()
                .is_some_and(|text| text.contains("30 seconds"))
        );
    }

    #[test]
    fn task_transition_rejects_an_invalid_status_with_a_usage_error() {
        let parsed = Cli::try_parse_from(["kvist", "task", "transition", "write-tests", "flying"])
            .expect("parses raw arguments");
        let error = normalize_task_positionals(parsed.command.expect("command"))
            .expect_err("invalid status must fail");
        assert!(
            error.to_string().contains("invalid task status `flying`"),
            "got: {error}"
        );
    }

    #[test]
    fn task_finalize_rejects_a_missing_disposition_with_a_usage_error() {
        let parsed =
            Cli::try_parse_from(["kvist", "task", "finalize", "write-tests", "attempt-0001"])
                .expect("parses raw arguments");
        let error = normalize_task_positionals(parsed.command.expect("command"))
            .expect_err("missing disposition must fail");
        assert!(
            error
                .to_string()
                .contains("expected 3 positional argument(s)"),
            "got: {error}"
        );
    }

    #[test]
    fn help_lists_the_complete_phase_one_command_surface() {
        let error = Cli::try_parse_from(["kvist", "--help"]).expect_err("help exits successfully");

        assert_eq!(error.kind(), ErrorKind::DisplayHelp);
        let help = error.to_string();
        for expected in [
            "shell",
            "init",
            "convert",
            "reverse-discover",
            "import",
            "vendor",
            "toolchain",
            "tree",
            "doctor",
            "status",
            "tasks",
            "recover",
            "task",
            "component",
            "agent",
            "prompt",
            "completions",
        ] {
            assert!(
                help.contains(expected),
                "help should mention {expected} command"
            );
        }
        assert!(help.contains("[alias: overview]"));
        assert!(
            !help.contains("vcs"),
            "vcs commit-accepted moved under component commit"
        );
    }

    #[test]
    fn unknown_commands_are_rejected_by_the_parser() {
        let error = Cli::try_parse_from(["kvist", "unknown"]).expect_err("invalid command");

        assert_eq!(error.kind(), ErrorKind::InvalidSubcommand);
    }

    #[test]
    fn parses_completions() {
        let cli = Cli::try_parse_from(["kvist", "completions", "bash"])
            .expect("valid completions command");

        let Some(Command::Completions { shell }) = cli.command else {
            panic!("expected completions command");
        };

        assert_eq!(shell, SupportedShell::Bash);
    }

    #[test]
    fn generates_bash_completions() {
        let outcome = execute(
            Some(Command::Completions {
                shell: SupportedShell::Bash,
            }),
            false,
        )
        .expect("generates completions");

        let output = outcome.to_string();
        assert!(output.contains("_kvist") || output.contains("kvist"));
    }

    #[test]
    fn generates_json_output() {
        let project = tempfile::TempDir::new().expect("create project");
        let outcome = execute(
            Some(Command::Init {
                path: Some(project.path().to_path_buf()),
            }),
            true,
        )
        .expect("generates JSON output");

        let output = outcome.to_string();
        assert!(output.contains(r#""command":"init""#));
        let expected_path = project.path().to_string_lossy().replace('\\', "\\\\");
        assert!(output.contains(&format!(r#""project_path":"{expected_path}""#)));
    }

    #[test]
    fn task_status_argument_from_impl_works() {
        let pending: crate::task_queue::TaskStatus = TaskStatusArgument::Pending.into();
        let in_progress: crate::task_queue::TaskStatus = TaskStatusArgument::InProgress.into();
        let blocked: crate::task_queue::TaskStatus = TaskStatusArgument::Blocked.into();
        let completed: crate::task_queue::TaskStatus = TaskStatusArgument::Completed.into();

        assert_eq!(pending, crate::task_queue::TaskStatus::Pending);
        assert_eq!(in_progress, crate::task_queue::TaskStatus::InProgress);
        assert_eq!(blocked, crate::task_queue::TaskStatus::Blocked);
        assert_eq!(completed, crate::task_queue::TaskStatus::Completed);
    }
}
