use std::{io, path::PathBuf, sync::Arc};

use sav::{CancellationToken, runtime::ToolOutcome};

use super::{Exit, Workspace, inline, presentation};

type Dispatch = dyn Fn(&str, &[String], &CancellationToken, &mut dyn FnMut()) -> io::Result<CommandDispatch>
    + Send
    + Sync;

/// The host capability used for operator-requested Kvist invocations.
#[derive(Clone)]
pub struct KvistHost {
    pub(super) executable: PathBuf,
    pub(super) dispatch: Option<Arc<Dispatch>>,
}

impl KvistHost {
    /// Enables dispatch of public Kvist commands. The callback receives the
    /// current operator request, argv without `kvist`, and a cancellation token.
    /// Call the start notification only after spawning a captured command.
    /// Validate arguments and scope before any effect or terminal handoff.
    pub fn with_commands(
        executable: PathBuf,
        dispatch: impl Fn(
            &str,
            &[String],
            &CancellationToken,
            &mut dyn FnMut(),
        ) -> io::Result<CommandDispatch>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        Self {
            executable,
            dispatch: Some(Arc::new(dispatch)),
        }
    }
}

impl From<PathBuf> for KvistHost {
    fn from(executable: PathBuf) -> Self {
        Self {
            executable,
            dispatch: None,
        }
    }
}

/// The result of dispatch through the Kvist host.
pub enum CommandDispatch {
    /// A captured command returned with an observed outcome.
    Completed(ToolOutcome),
    /// The native command needs ownership of the operator terminal.
    Foreground(TerminalCommand),
}

/// One-shot host operation executed after Krona releases the terminal.
pub struct TerminalCommand(Box<dyn FnOnce(&mut dyn FnMut()) -> io::Result<Option<Exit>> + Send>);

impl TerminalCommand {
    /// Wraps a validated invocation; call the supplied notification once
    /// the native command starts. Return `None` to resume the workspace.
    pub fn new(
        invoke: impl FnOnce(&mut dyn FnMut()) -> io::Result<Option<Exit>> + Send + 'static,
    ) -> Self {
        Self(Box::new(invoke))
    }

    pub(super) fn run(self, started: &mut dyn FnMut()) -> io::Result<Option<Exit>> {
        (self.0)(started)
    }
}

impl Workspace {
    pub(super) fn command_started(&mut self, arguments: &[String]) {
        if self.verbose_commands {
            self.log(format!(
                "**Running:** {}\n",
                inline(&presentation::command_line(arguments))
            ));
        }
        self.status = "Kvist command running · Escape cancels".into();
    }

    pub(super) fn handoff_command(&mut self) -> Option<Exit> {
        let Some((arguments, command)) = self.terminal_command.take() else {
            self.message("No native Kvist command was staged.");
            return None;
        };
        let outcome = command.run(&mut || {
            self.command_started(&arguments);
            if self.verbose_commands {
                eprintln!("{}", presentation::command_line(&arguments));
            }
        });
        match outcome {
            Ok(Some(exit)) => return Some(exit),
            Ok(None) => self.message("Native Kvist command returned; see terminal output."),
            Err(error) => self.message(&format!("Native Kvist command: {error}")),
        }
        None
    }
}
