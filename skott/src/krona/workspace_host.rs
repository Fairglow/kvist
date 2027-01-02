use std::{io, path::PathBuf};

use crossterm::event::Event;
use ratatui::{Frame, layout::Rect};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::Exit;

/// A closed set of references to a previous command result.
#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ResultBinding {
    /// Bind a successful project-wide recovery preview to `recover --all --approve`.
    RecoveryApproval { step: usize },
    /// Bind a successful dismissal preview to the exact apply step for the same component and task.
    DecisionDismissalApproval { step: usize },
}

/// A fixed public Kvist command and its optional mechanical dependency.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct HandoffStep {
    /// Public Kvist argv, excluding the executable.
    pub arguments: Vec<String>,
    /// The binding, if any, fills a slot validated by the host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binding: Option<ResultBinding>,
}

/// Where the host should return a result to a fresh navigator.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Boundary {
    /// Interpretation follows the settled batch.
    #[default]
    Batch,
    /// The batch ends after one command, leaving any suffix not started.
    Command,
}

/// A terminal proposal from one navigator invocation, not an execution grant.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Handoff {
    /// Ordered steps, subject to the host's native command admission.
    pub steps: Vec<HandoffStep>,
    /// The result boundary.
    #[serde(default)]
    pub boundary: Boundary,
    /// Bounded model-authored recap, never treated as authority.
    #[serde(default)]
    pub recap: String,
}

impl Handoff {
    /// Check envelope bounds independently of command and scope validation.
    pub fn validate(&self) -> io::Result<()> {
        if self.steps.is_empty()
            || self.steps.len() > 8
            || self.recap.len() > 4096
            || self.steps.iter().any(|step| {
                step.arguments.is_empty()
                    || step.arguments.len() > 64
                    || step.arguments.iter().map(String::len).sum::<usize>() > 4096
                    || step.arguments.iter().any(|argument| {
                        argument
                            .chars()
                            .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\t'))
                    })
            })
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Expected 1–8 bounded public Kvist commands and an optional compact recap",
            ));
        }
        Ok(())
    }
}

/// Bounded host result correlated to a live admitted handoff.
pub struct HandoffResult {
    /// Host-issued identity; a retained result cannot grant dispatch.
    pub id: String,
    /// Request-level disposition for the operator.
    pub status: String,
    /// Bounded canonical result records or explicit omission facts.
    pub data: Value,
    /// Whether an interpretation is still due for this result.
    pub interpret: bool,
}

/// Host-owned local source. The navigator does not receive this structure.
pub struct LocalDocument {
    /// Canonical source identity including an optional section.
    pub identity: String,
    /// Human label and source filename for syntax detection.
    pub name: PathBuf,
    /// Already-read text, never interpreted as instructions.
    pub text: String,
    /// Host-resolved explicit format, or `None` for source detection.
    pub format: Option<blad::InputFormat>,
}

/// A native embedded view selected by the shared frame.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum NativeView {
    /// The workspace's reusable command session.
    Bark,
    /// The workspace's free-form Skott session view.
    Skott,
    /// A specific Bark-supervised native Skott view.
    CommandAgent(u64),
}

/// Activity observed by native command and agent owners.
#[derive(Default)]
pub struct Activity {
    /// The workspace cannot accept another delegated command.
    pub busy: bool,
    /// A supervision or recording failure has fenced dispatch.
    pub fenced: bool,
    /// Native task identity or a brief command-level project activity.
    pub task: Option<String>,
    /// The command owner needs operator input in Bark.
    pub input_needed: bool,
    /// A live Skott agent is active, not merely a retained record.
    pub agent_active: bool,
    /// A free-form Skott turn is active independently of the command session.
    pub free_agent_active: bool,
    /// Identity of the latest Bark-supervised agent view.
    pub command_agent: Option<u64>,
    /// Bark accepted an explicit shell exit.
    pub quit_requested: bool,
}

/// Native command and session owner embedded in the shared workspace.
///
/// The host performs policy and scope validation and owns command lifetime.
/// Skott's navigator worker never shares or calls this object.
pub trait WorkspaceHost {
    /// Receive a new native boundary, if any, without starting a command.
    fn poll(&mut self) -> io::Result<Option<HandoffResult>>;
    /// Durably admit a proposal against the live original operator request.
    fn admit(
        &mut self,
        operator: &str,
        previous: Option<&str>,
        handoff: Handoff,
    ) -> io::Result<String>;
    /// Record successful interpretation of a live boundary, without starting work.
    fn interpreted(&mut self, id: &str) -> io::Result<()>;
    /// Stop the admitted suffix and cancel the active command, if any.
    fn stop(&mut self) -> io::Result<bool>;
    /// Expose typed native activity to every tab.
    fn activity(&self) -> Activity;
    /// Render the selected native view into its allocated sub-viewport.
    fn draw(&mut self, view: NativeView, frame: &mut Frame<'_>, area: Rect) -> io::Result<()>;
    /// Route local input only to the selected native view.
    fn event(&mut self, view: NativeView, event: Event) -> io::Result<bool>;
    /// Execute one requested exclusive operation after terminal restoration.
    fn foreground(&mut self) -> io::Result<Option<Exit>>;
    /// Observe an intentional switch from launch scope to a newly initialized project.
    fn initialized(&self) -> bool;
    /// Reconcile or finish admitted work without workspace presentation.
    fn detach(&mut self) -> io::Result<()>;
    /// Verify that the pinned checkout or launch directory is still current.
    fn validate_scope(&self) -> io::Result<()>;
    /// Validate and read a local document without exposing it to the model.
    fn document(&self, locator: &str) -> io::Result<LocalDocument>;
    /// Resolved display settings for the frame and its Blad viewports.
    fn display(&self) -> blad::RenderOptions;
    /// Re-resolve the selected profile from the pinned scope without starting inference.
    fn selected_profile(&self, name: &str) -> io::Result<sav::registry::ResolvedProfile>;
    /// Return the host's read-only MCP tool descriptors without opening a connection.
    fn query_catalogue(&self) -> Vec<Value>;
    /// Sanitize bounded presentation context before sending it to a navigator.
    fn model_text(&self, text: &str) -> String;
    /// Restore scoped, bounded presentation blocks without restoring grants.
    fn history(&self) -> io::Result<Vec<String>>;
    /// Save bounded presentation blocks, not private reasoning or terminal input.
    fn save_history(&mut self, history: &[String]) -> io::Result<()>;
}
