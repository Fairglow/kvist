use std::{io, path::PathBuf, sync::Arc};

use sav::{
    CancellationToken,
    runtime::{MAX_TOOL_RESULT_BYTES, ToolOutcome},
};
use serde_json::{Value, json};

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
    /// Captured stdout carries native JSON records, not a human projection.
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

    pub(super) fn command_result(&mut self, status: &str, response: &Value) {
        let mut text = format!("**Kvist command: {status}.**\n");
        if self.verbose_commands {
            match blad::presentation::yaml_document(response) {
                Ok(yaml) => {
                    text.push('\n');
                    text.push_str(&yaml);
                }
                Err(error) => text.push_str(&format!("\nCannot display Kvist response: {error}\n")),
            }
        }
        self.log(text);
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

pub(super) fn encode_response(outcome: &mut ToolOutcome) -> io::Result<Value> {
    const OUTPUT_LIMIT: usize = 8 * 1024;
    const STDERR_LIMIT: usize = 3 * 1024;
    const OMITTED: &str = "Kvist output exceeded the response size limit. The observed \
        exit status still applies; inspect current state if more detail is needed.";

    let mut response = json!({});
    if outcome.stdout.len() > OUTPUT_LIMIT || outcome.output_limit_exceeded {
        response["output_error"] = json!(OMITTED);
    } else if !outcome.stdout.is_empty() {
        let records = serde_json::Deserializer::from_slice(&outcome.stdout)
            .into_iter::<Value>()
            .collect::<Result<Vec<_>, _>>();
        match records {
            Ok(mut records) if records.len() == 1 => response["output"] = records.remove(0),
            Ok(records) => response["output"] = json!(records),
            Err(_) => response["output_error"] = json!("Kvist did not return complete JSON."),
        }
    }
    if !outcome.stderr.is_empty() {
        response["diagnostics"] = json!(outcome.error_text(STDERR_LIMIT));
        if outcome.stderr.len() > STDERR_LIMIT {
            response["diagnostics_truncated"] = json!(true);
        }
    }
    let mut encoded = serde_json::to_string(&response).map_err(io::Error::other)?;
    // Sav puts the JSON inside a tool message with its own status header.
    // Budget for escaping as well so that boundary cannot split a record.
    let escaped = serde_json::to_vec(&encoded).map_err(io::Error::other)?;
    if escaped.len() > MAX_TOOL_RESULT_BYTES - 512 {
        response = json!({"output_error": OMITTED});
        encoded = response.to_string();
    }
    outcome.stdout = encoded.into_bytes();
    outcome.stderr.clear();
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_complete_records_and_reports_unavailable_json() {
        let mut outcome = ToolOutcome {
            stdout: b"{\"one\":1}\n{\"two\":2}\n".to_vec(),
            stderr: b"diagnostic".to_vec(),
            exited: true,
            status: Some(0),
            ..ToolOutcome::rejected()
        };
        let response = encode_response(&mut outcome).unwrap();
        assert_eq!(
            response,
            json!({"output": [{"one": 1}, {"two": 2}], "diagnostics": "diagnostic"})
        );
        assert_eq!(
            serde_json::from_slice::<Value>(&outcome.stdout).unwrap(),
            response
        );
        for invalid in [b"{\"incomplete\":".to_vec(), vec![b'a'; 8193]] {
            outcome.stdout = invalid;
            let response = encode_response(&mut outcome).unwrap();
            assert!(response.get("output").is_none());
            assert!(response["output_error"].is_string());
            assert_eq!(outcome.status, Some(0));
        }
    }
}
