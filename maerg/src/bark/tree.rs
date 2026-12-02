//! Static command tree derived from the CLI's clap definitions.
//!
//! The tree is the single source of truth for which verbs, flags, and enum
//! values are completable: it is built by introspecting the same
//! `clap::Command` that the parser uses, so completions can never drift from
//! the parseable command surface. It is built once per shell session.

use clap::CommandFactory;

use crate::cli;

/// A non-positional argument (flag or option) attached to a command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlagSpec {
    /// Long spelling without leading dashes, when present.
    pub long: Option<String>,
    /// Short spelling, when present.
    pub short: Option<char>,
    /// Whether the flag consumes a following or inline value.
    pub takes_value: bool,
    /// Primary value name shown in help, when present.
    pub value_name: Option<String>,
    /// Closed value set, when the flag accepts only known literals.
    pub possible_values: Vec<String>,
    /// One-line help, when present.
    pub help: Option<String>,
    /// Whether clap propagates this flag to every subcommand.
    pub(crate) global: bool,
}

impl FlagSpec {
    /// The help flag that clap synthesizes for every command.
    fn help_flag() -> Self {
        Self {
            long: Some("help".to_owned()),
            short: Some('h'),
            takes_value: false,
            value_name: None,
            possible_values: Vec::new(),
            help: Some("Print help".to_owned()),
            global: false,
        }
    }

    /// The version flag that clap synthesizes for the root command.
    fn version_flag() -> Self {
        Self {
            long: Some("version".to_owned()),
            short: None,
            takes_value: false,
            value_name: None,
            possible_values: Vec::new(),
            help: Some("Print version".to_owned()),
            global: false,
        }
    }
}

/// A positional argument attached to a command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PositionalSpec {
    /// Value name shown in help.
    pub value_name: Option<String>,
    /// Closed value set, when the positional accepts only known literals.
    pub possible_values: Vec<String>,
    /// One-line help, when present.
    pub help: Option<String>,
}

/// One command in the tree: the root command or one of its subcommands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandNode {
    /// Name as parsed on the command line.
    pub name: String,
    /// One-line help, when present.
    pub help: Option<String>,
    /// Subcommands in definition order.
    pub subcommands: Vec<CommandNode>,
    /// Flags in definition order, then inherited globals, then synthesized.
    pub flags: Vec<FlagSpec>,
    /// Positionals in index order.
    pub positionals: Vec<PositionalSpec>,
}

impl CommandNode {
    /// Finds a subcommand by exact name.
    pub fn find_subcommand(&self, name: &str) -> Option<&CommandNode> {
        self.subcommands.iter().find(|sub| sub.name == name)
    }

    /// Finds a subcommand by exact name, mutably.
    pub fn find_subcommand_mut(&mut self, name: &str) -> Option<&mut CommandNode> {
        self.subcommands.iter_mut().find(|sub| sub.name == name)
    }

    /// Finds a flag by long spelling, returning its index in `flags`.
    pub fn find_flag_by_long(&self, long: &str) -> Option<usize> {
        self.flags
            .iter()
            .position(|flag| flag.long.as_deref() == Some(long))
    }

    /// Finds a flag by short spelling, returning its index in `flags`.
    pub fn find_flag_by_short(&self, short: char) -> Option<usize> {
        self.flags.iter().position(|flag| flag.short == Some(short))
    }

    /// Every flag spelling accepted at this node, in a stable order.
    #[allow(dead_code)]
    pub fn flag_candidates(&self) -> Vec<String> {
        let mut candidates = Vec::new();
        for flag in &self.flags {
            if let Some(long) = &flag.long {
                candidates.push(format!("--{long}"));
            }
            if let Some(short) = flag.short {
                candidates.push(format!("-{short}"));
            }
        }
        candidates
    }
}

/// Builds the static tree for the public CLI surface plus the shell builtins.
pub fn build_root() -> CommandNode {
    let command = cli::Cli::command();
    let mut root = node_from_command(&command);
    inject_shell_builtins(&mut root);
    let globals = root
        .flags
        .iter()
        .filter(|flag| flag.global)
        .cloned()
        .collect::<Vec<_>>();
    propagate_globals(&mut root, &globals);
    annotate_synthesized(&mut root, true);
    root
}

/// Appends the shell builtins to the root node so they complete like commands.
///
/// The builtins are dispatched by the shell before a line is re-parsed by
/// clap; injecting them here keeps completion in step with the parseable
/// surface the user actually gets. The clap `prompt` command is re-pointed at
/// the task-ID domain because in the shell `prompt TASK_ID` is the explicit
/// authoring flow, not free prompt text.
pub fn inject_shell_builtins(root: &mut CommandNode) {
    fn positional(value_name: &str, help: &str) -> PositionalSpec {
        PositionalSpec {
            value_name: Some(value_name.to_owned()),
            possible_values: Vec::new(),
            help: Some(help.to_owned()),
        }
    }

    let component_help = "Component directory; `.` selects the root component.".to_owned();
    let status_flag = FlagSpec {
        long: Some("status".to_owned()),
        short: None,
        takes_value: true,
        value_name: Some("STATUS".to_owned()),
        possible_values: vec![
            "pending".to_owned(),
            "in-progress".to_owned(),
            "blocked".to_owned(),
            "completed".to_owned(),
        ],
        help: Some("Filter tasks by durable status".to_owned()),
        global: false,
    };

    let builtins = [
        CommandNode {
            name: "settings".to_owned(),
            help: Some("Open workspace settings (F2 in the TUI)".to_owned()),
            subcommands: Vec::new(),
            flags: Vec::new(),
            positionals: Vec::new(),
        },
        CommandNode {
            name: "cd".to_owned(),
            help: Some("Select a component; no argument returns to project scope".to_owned()),
            subcommands: Vec::new(),
            flags: Vec::new(),
            positionals: vec![positional("COMPONENT_DIR", &component_help)],
        },
        CommandNode {
            name: "tasks".to_owned(),
            help: Some("List a component's tasks with status".to_owned()),
            subcommands: Vec::new(),
            flags: vec![status_flag],
            positionals: vec![positional("COMPONENT_DIR", &component_help)],
        },
        CommandNode {
            name: "run".to_owned(),
            help: Some("Run continuously, or stop after an explicit task".to_owned()),
            subcommands: Vec::new(),
            flags: Vec::new(),
            positionals: vec![
                positional(
                    "COMPONENT_DIR",
                    "Omit to run ready work across the project.",
                ),
                positional(
                    "TASK_ID",
                    "Task ID; omit for continuous component execution.",
                ),
            ],
        },
        CommandNode {
            name: "help".to_owned(),
            help: Some("List builtins, or one help topic".to_owned()),
            subcommands: Vec::new(),
            flags: Vec::new(),
            positionals: vec![PositionalSpec {
                value_name: Some("TOPIC".to_owned()),
                possible_values: vec![
                    "concepts".to_owned(),
                    "lifecycle".to_owned(),
                    "task-states".to_owned(),
                ],
                help: Some("Help topic; omitted lists builtins and topics".to_owned()),
            }],
        },
        CommandNode {
            name: "last".to_owned(),
            help: Some("Show recent agent runs with tokens and log links".to_owned()),
            subcommands: Vec::new(),
            flags: Vec::new(),
            positionals: vec![positional("COUNT", "How many runs to show (default 10).")],
        },
        CommandNode {
            name: "history".to_owned(),
            help: Some("Show recent editor history lines".to_owned()),
            subcommands: Vec::new(),
            flags: Vec::new(),
            positionals: vec![positional("COUNT", "How many lines to show (default 20).")],
        },
        CommandNode {
            name: "theme".to_owned(),
            help: Some("Preview themes, or switch the session theme".to_owned()),
            subcommands: vec![CommandNode {
                name: "set".to_owned(),
                help: Some("Switch the session theme and persist the preference".to_owned()),
                subcommands: Vec::new(),
                flags: Vec::new(),
                positionals: vec![positional(
                    "THEME",
                    "Theme name (dark, light, user spec name) or a path to a theme.toml.",
                )],
            }],
            flags: Vec::new(),
            positionals: Vec::new(),
        },
        CommandNode {
            name: "journal".to_owned(),
            help: Some("Show the append-only session journal".to_owned()),
            subcommands: Vec::new(),
            flags: Vec::new(),
            positionals: Vec::new(),
        },
        CommandNode {
            name: "locks".to_owned(),
            help: Some("Inspect live and stale task locks".to_owned()),
            subcommands: vec![CommandNode {
                name: "clean".to_owned(),
                help: Some("Remove stale task locks".to_owned()),
                subcommands: Vec::new(),
                flags: Vec::new(),
                positionals: Vec::new(),
            }],
            flags: Vec::new(),
            positionals: Vec::new(),
        },
        CommandNode {
            name: "exit".to_owned(),
            help: Some("Leave the shell".to_owned()),
            subcommands: Vec::new(),
            flags: Vec::new(),
            positionals: Vec::new(),
        },
        CommandNode {
            name: "quit".to_owned(),
            help: Some("Leave the shell".to_owned()),
            subcommands: Vec::new(),
            flags: Vec::new(),
            positionals: Vec::new(),
        },
    ];
    for builtin in builtins {
        if root.find_subcommand(&builtin.name).is_none() {
            root.subcommands.push(builtin);
        }
    }

    // In the shell, `prompt TASK_ID` authors a prompt for a task; complete the
    // positional from the task-ID domain instead of free prompt text.
    if let Some(prompt) = root.find_subcommand_mut("prompt") {
        for positional in &mut prompt.positionals {
            if positional.value_name.as_deref() == Some("PROMPT") {
                positional.value_name = Some("TASK_ID".to_owned());
                positional.help =
                    Some("Task ID to author a prompt for; opens the seeded editor.".to_owned());
            }
        }
    }

    // Task subcommands that parse their trailing positionals as one `args`
    // vector would expose a single opaque ARG slot in the derived tree. Re-expose
    // the documented slot shapes so completion and help stay precise.
    reexpose_task_slots(root);
}

/// One documented positional slot of a task subcommand.
fn task_slot(value_name: &str, help: &str, possible_values: Vec<String>) -> PositionalSpec {
    PositionalSpec {
        value_name: Some(value_name.to_owned()),
        possible_values,
        help: Some(help.to_owned()),
    }
}

/// Re-exposes the documented positional slot shapes for task subcommands
/// whose trailing positionals are parsed as a single vector.
fn reexpose_task_slots(root: &mut CommandNode) {
    let component_help =
        "Component directory; defaults to the component containing the current directory."
            .to_owned();
    let task_help = "Queue-local task ID.".to_owned();
    let attempt_help = "Stable identity of the fenced attempt.".to_owned();

    let Some(task) = root.find_subcommand_mut("task") else {
        return;
    };
    if let Some(transition) = task.find_subcommand_mut("transition") {
        transition.positionals = vec![
            task_slot("COMPONENT_DIR", &component_help, Vec::new()),
            task_slot("TASK_ID", &task_help, Vec::new()),
            task_slot(
                "STATUS",
                "Requested durable status",
                vec![
                    "pending".to_owned(),
                    "in-progress".to_owned(),
                    "blocked".to_owned(),
                    "awaiting-decision".to_owned(),
                    "completed".to_owned(),
                ],
            ),
        ];
    }
    if let Some(log) = task.find_subcommand_mut("log") {
        log.positionals = vec![
            task_slot("COMPONENT_DIR", &component_help, Vec::new()),
            task_slot("TASK_ID", &task_help, Vec::new()),
        ];
    }
    if let Some(recover) = task.find_subcommand_mut("recover") {
        recover.positionals = vec![
            task_slot("COMPONENT_DIR", &component_help, Vec::new()),
            task_slot("TASK_ID", &task_help, Vec::new()),
            task_slot("ATTEMPT_ID", &attempt_help, Vec::new()),
        ];
    }
    if let Some(finalize) = task.find_subcommand_mut("finalize") {
        finalize.positionals = vec![
            task_slot("COMPONENT_DIR", &component_help, Vec::new()),
            task_slot("TASK_ID", &task_help, Vec::new()),
            task_slot("ATTEMPT_ID", &attempt_help, Vec::new()),
            task_slot(
                "DISPOSITION",
                "Explicit human disposition",
                vec!["accept".to_owned(), "block".to_owned()],
            ),
        ];
    }
}

fn propagate_globals(node: &mut CommandNode, globals: &[FlagSpec]) {
    for global in globals {
        if node
            .flags
            .iter()
            .all(|flag| flag.long.as_deref() != global.long.as_deref())
        {
            node.flags.push(global.clone());
        }
    }
    for subcommand in &mut node.subcommands {
        propagate_globals(subcommand, globals);
    }
}

fn annotate_synthesized(node: &mut CommandNode, is_root: bool) {
    node.flags.push(FlagSpec::help_flag());
    if is_root {
        node.flags.push(FlagSpec::version_flag());
    }
    for subcommand in &mut node.subcommands {
        annotate_synthesized(subcommand, false);
    }
}

fn node_from_command(command: &clap::Command) -> CommandNode {
    let flags = command
        .get_arguments()
        .filter(|arg| !arg.is_positional())
        .map(flag_from_arg)
        .collect();
    let positionals = command
        .get_positionals()
        .map(|arg| PositionalSpec {
            value_name: value_name_of(arg),
            possible_values: possible_values_of(arg),
            help: arg.get_help().map(|help| help.to_string()),
        })
        .collect();
    // Hidden subcommands (for example the internal in-sandbox effect applier)
    // are parseable but not part of the interactive surface, so they are
    // excluded from completion and tree listing.
    let subcommands = command
        .get_subcommands()
        .filter(|sub| !sub.is_hide_set())
        .map(node_from_command)
        .collect();

    CommandNode {
        name: command.get_name().to_owned(),
        help: command.get_about().map(|about| about.to_string()),
        subcommands,
        flags,
        positionals,
    }
}

fn flag_from_arg(arg: &clap::Arg) -> FlagSpec {
    FlagSpec {
        long: arg.get_long().map(str::to_owned),
        short: arg.get_short(),
        takes_value: arg.get_action().takes_values(),
        value_name: value_name_of(arg),
        possible_values: possible_values_of(arg),
        help: arg.get_help().map(|help| help.to_string()),
        global: arg.is_global_set(),
    }
}

fn value_name_of(arg: &clap::Arg) -> Option<String> {
    arg.get_value_names()
        .and_then(|names| names.first())
        .map(|name| name.as_str().to_owned())
}

fn possible_values_of(arg: &clap::Arg) -> Vec<String> {
    arg.get_possible_values()
        .into_iter()
        .map(|value| value.get_name().to_owned())
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn builtin_run_help_explains_continuous_default_and_explicit_stop() {
        let root = super::build_root();
        let run = root.find_subcommand("run").unwrap();
        assert!(run.help.as_deref().unwrap().contains("Run continuously"));
        assert!(
            run.help
                .as_deref()
                .unwrap()
                .contains("stop after an explicit task")
        );
        assert!(!run.help.as_deref().unwrap().contains("TODO item"));
        assert!(
            run.positionals[1]
                .help
                .as_deref()
                .unwrap()
                .contains("omit for continuous")
        );
    }

    use super::*;

    fn root() -> CommandNode {
        build_root()
    }

    fn node<'a>(root: &'a CommandNode, name: &str) -> &'a CommandNode {
        root.find_subcommand(name)
            .unwrap_or_else(|| panic!("missing subcommand {name}"))
    }

    #[test]
    fn root_command_is_named_kvist() {
        assert_eq!(root().name, "kvist");
    }

    #[test]
    fn root_lists_every_first_order_command() {
        let root = root();
        for name in [
            "shell",
            "init",
            "convert",
            "import",
            "tree",
            "doctor",
            "repair",
            "recover",
            "reverse-discover",
            "prompt",
            "status",
            "task",
            "decision",
            "component",
            "agent",
            "completions",
            "vendor",
            "toolchain",
        ] {
            assert!(root.find_subcommand(name).is_some(), "missing {name}");
        }
        assert_eq!(root.subcommands.len(), 18 + 12);
    }

    #[test]
    fn root_includes_the_shell_builtins() {
        let root = root();
        for name in [
            "cd", "tasks", "run", "help", "last", "history", "theme", "journal", "locks", "exit",
            "quit",
        ] {
            assert!(
                root.find_subcommand(name).is_some(),
                "missing builtin {name}"
            );
        }
        let run = node(&root, "run");
        let value_names: Vec<_> = run
            .positionals
            .iter()
            .map(|pos| pos.value_name.as_deref().unwrap_or("<none>"))
            .collect();
        assert_eq!(value_names, vec!["COMPONENT_DIR", "TASK_ID"]);
        let tasks = node(&root, "tasks");
        let status = tasks.find_flag_by_long("status").expect("status flag");
        assert_eq!(
            tasks.flags[status].possible_values,
            vec!["pending", "in-progress", "blocked", "completed"]
        );
        let locks = node(&root, "locks");
        assert!(locks.find_subcommand("clean").is_some());
    }

    #[test]
    fn prompt_positional_is_the_task_id_domain_in_the_shell() {
        let root = root();
        let prompt = node(&root, "prompt");
        let value_names: Vec<_> = prompt
            .positionals
            .iter()
            .map(|pos| pos.value_name.as_deref().unwrap_or("<none>"))
            .collect();
        assert!(value_names.contains(&"TASK_ID"), "got {value_names:?}");
        assert!(!value_names.contains(&"PROMPT"), "got {value_names:?}");
    }

    #[test]
    fn root_flags_include_global_json_and_synthesized_help() {
        let root = root();
        let json = root.find_flag_by_long("json");
        assert!(json.is_some());
        assert!(root.flags[json.unwrap()].global);
        assert!(root.find_flag_by_long("help").is_some());
        assert!(root.find_flag_by_long("version").is_some());
    }

    #[test]
    fn every_node_offers_json_help_and_its_flags_in_stable_order() {
        let root = root();
        let mut nodes: Vec<&CommandNode> = vec![&root];
        while let Some(current) = nodes.pop() {
            for flag in ["json", "help"] {
                assert!(
                    current.find_flag_by_long(flag).is_some(),
                    "`--{flag}` missing on `{}`",
                    current.name
                );
            }
            let candidates = current.flag_candidates();
            assert!(candidates.iter().any(|c| c == "--json"));
            assert!(candidates.iter().any(|c| c == "--help"));
            for sub in &current.subcommands {
                nodes.push(sub);
            }
        }
    }

    #[test]
    fn task_node_exposes_its_subcommands() {
        let root = root();
        let task = node(&root, "task");
        for name in [
            "plan",
            "apply",
            "next",
            "transition",
            "run",
            "log",
            "replay",
            "approve-policy",
            "unlock",
            "recover",
            "finalize",
        ] {
            assert!(task.find_subcommand(name).is_some(), "missing task {name}");
        }
        assert_eq!(task.subcommands.len(), 11);
    }

    #[test]
    fn component_node_exposes_its_subcommands() {
        let root = root();
        let component = node(&root, "component");
        for name in ["new", "validate", "accept", "commit", "review"] {
            assert!(
                component.find_subcommand(name).is_some(),
                "missing component {name}"
            );
        }
        assert_eq!(component.subcommands.len(), 5);
    }

    #[test]
    fn agent_node_exposes_its_subcommands() {
        let root = root();
        let agent = node(&root, "agent");
        for name in [
            "setup", "list", "show", "enable", "disable", "remove", "check", "role",
        ] {
            assert!(
                agent.find_subcommand(name).is_some(),
                "missing agent {name}"
            );
        }
        assert_eq!(agent.subcommands.len(), 8);
        assert!(
            agent.find_subcommand("profile").is_none(),
            "agent profile was merged into agent setup/list/remove"
        );
    }

    #[test]
    fn run_node_positionals_and_flags() {
        let root = root();
        let run = node(node(&root, "task"), "run");
        let value_names: Vec<_> = run
            .positionals
            .iter()
            .map(|pos| pos.value_name.as_deref().unwrap_or("<none>"))
            .collect();
        assert_eq!(value_names, vec!["COMPONENT_DIR", "TASK_ID"]);
        assert!(run.find_flag_by_long("stream").is_some());
        assert!(!run.flags[run.find_flag_by_long("stream").unwrap()].takes_value);
        assert_eq!(run.positionals.len(), 2);
    }

    #[test]
    fn transition_node_positionals_include_closed_status_set() {
        let root = root();
        let transition = node(node(&root, "task"), "transition");
        assert_eq!(transition.positionals.len(), 3);
        let status = &transition.positionals[2];
        assert_eq!(status.value_name.as_deref(), Some("STATUS"));
        assert_eq!(
            status.possible_values,
            vec![
                "pending".to_owned(),
                "in-progress".to_owned(),
                "blocked".to_owned(),
                "awaiting-decision".to_owned(),
                "completed".to_owned()
            ]
        );
        assert!(transition.find_flag_by_long("reason").is_some());
        assert!(transition.flags[transition.find_flag_by_long("reason").unwrap()].takes_value);
    }

    #[test]
    fn finalize_node_disposition_is_a_closed_set() {
        let root = root();
        let finalize = node(node(&root, "task"), "finalize");
        let disposition = &finalize.positionals[3];
        assert_eq!(disposition.value_name.as_deref(), Some("DISPOSITION"));
        assert_eq!(
            disposition.possible_values,
            vec!["accept".to_owned(), "block".to_owned()]
        );
        let recover = node(node(&root, "task"), "recover");
        let flag = recover
            .find_flag_by_long("disposition")
            .expect("disposition flag");
        assert_eq!(
            recover.flags[flag].possible_values,
            vec!["execution-did-not-start".to_owned()]
        );
    }

    #[test]
    fn prompt_node_flags_carry_value_metadata() {
        let root = root();
        let prompt = node(&root, "prompt");
        let model = prompt.find_flag_by_long("model").expect("model flag");
        assert!(prompt.flags[model].takes_value);
        assert_eq!(prompt.flags[model].value_name.as_deref(), Some("NAME"));
        let role = prompt.find_flag_by_long("role").expect("role flag");
        assert!(prompt.flags[role].takes_value);
        let effort = prompt
            .find_flag_by_long("reasoning-effort")
            .expect("reasoning effort flag");
        assert_eq!(
            prompt.flags[effort].possible_values,
            vec!["none", "minimal", "low", "medium", "high", "xhigh", "max"]
        );
        let host = prompt
            .find_flag_by_long("allow-host-execution")
            .expect("host execution flag");
        assert!(!prompt.flags[host].takes_value);
        let multi = prompt
            .find_flag_by_long("multi-turn")
            .expect("multi-turn flag");
        assert!(!prompt.flags[multi].takes_value);
    }

    #[test]
    fn status_node_flags_carry_value_metadata() {
        let root = root();
        let status = node(&root, "status");
        let format = status.find_flag_by_long("format").expect("format flag");
        assert_eq!(
            status.flags[format].possible_values,
            vec!["text", "json", "overview"]
        );
        for flag in ["only-documents", "only-impls", "unfinished"] {
            assert!(!status.flags[status.find_flag_by_long(flag).unwrap()].takes_value);
        }
    }

    #[test]
    fn import_node_positionals_and_flags() {
        let root = root();
        let import = node(&root, "import");
        let value_names: Vec<_> = import
            .positionals
            .iter()
            .map(|pos| pos.value_name.as_deref().unwrap_or("<none>"))
            .collect();
        assert_eq!(value_names, vec!["REPO_URL", "DEST_DIR"]);
        let branch = import.find_flag_by_long("branch").expect("branch flag");
        assert!(import.flags[branch].takes_value);
        let component = import
            .find_flag_by_long("component")
            .expect("component flag");
        assert!(import.flags[component].takes_value);
    }

    #[test]
    fn leaf_command_positionals() {
        let root = root();
        assert_eq!(
            node(&root, "init")
                .positionals
                .iter()
                .map(|pos| pos.value_name.as_deref().unwrap_or("<none>"))
                .collect::<Vec<_>>(),
            vec!["PROJECT_DIR"]
        );
        assert_eq!(
            node(&root, "convert")
                .positionals
                .iter()
                .map(|pos| pos.value_name.as_deref().unwrap_or("<none>"))
                .collect::<Vec<_>>(),
            vec!["PROJECT_DIR"]
        );
        assert_eq!(
            node(&root, "tree")
                .positionals
                .iter()
                .map(|pos| pos.value_name.as_deref().unwrap_or("<none>"))
                .collect::<Vec<_>>(),
            vec!["PROJECT_DIR"]
        );
        assert_eq!(
            node(&root, "doctor")
                .positionals
                .iter()
                .map(|pos| pos.value_name.as_deref().unwrap_or("<none>"))
                .collect::<Vec<_>>(),
            vec!["PROJECT_DIR"]
        );
        assert_eq!(
            node(&root, "reverse-discover")
                .positionals
                .iter()
                .map(|pos| pos.value_name.as_deref().unwrap_or("<none>"))
                .collect::<Vec<_>>(),
            vec!["PATH"]
        );
        assert_eq!(
            node(&root, "completions")
                .positionals
                .iter()
                .map(|pos| pos.value_name.as_deref().unwrap_or("<none>"))
                .collect::<Vec<_>>(),
            vec!["SHELL"]
        );
        // In the shell tree the `prompt` positional is re-pointed at the task
        // ID domain (the explicit authoring flow), not free prompt text.
        assert_eq!(
            node(&root, "prompt")
                .positionals
                .iter()
                .map(|pos| pos.value_name.as_deref().unwrap_or("<none>"))
                .collect::<Vec<_>>(),
            vec!["TASK_ID"]
        );
    }

    #[test]
    fn completions_shell_positional_is_a_closed_set() {
        let root = root();
        let completions = node(&root, "completions");
        assert_eq!(
            completions.positionals[0].possible_values,
            vec!["bash", "zsh", "fish", "powershell"]
        );
    }

    #[test]
    fn approve_policy_and_accept_positionals_and_flags() {
        let root = root();
        let approve = node(node(&root, "task"), "approve-policy");
        assert_eq!(
            approve.positionals[0].value_name.as_deref(),
            Some("PROJECT_DIR")
        );
        let accept = node(node(&root, "component"), "accept");
        assert_eq!(
            accept.positionals[0].value_name.as_deref(),
            Some("COMPONENT_DIR")
        );
        let commit = accept.find_flag_by_long("commit").expect("commit flag");
        assert!(!accept.flags[commit].takes_value);
        let message = accept.find_flag_by_long("message").expect("message flag");
        assert!(accept.flags[message].takes_value);
    }

    #[test]
    fn flag_candidates_are_stable_and_deduplicated_per_spelling() {
        let root = root();
        let run = node(node(&root, "task"), "run");
        let candidates = run.flag_candidates();
        assert_eq!(
            candidates,
            vec![
                "--stream".to_owned(),
                "--allow-control".to_owned(),
                "--json".to_owned(),
                "--help".to_owned(),
                "-h".to_owned()
            ]
        );
    }

    #[test]
    fn short_flags_are_reported() {
        let root = root();
        let prompt = node(&root, "prompt");
        let file = prompt.find_flag_by_long("file").expect("file flag");
        assert_eq!(prompt.flags[file].short, Some('f'));
    }
}
