use std::{io, path::PathBuf};

/// A frozen decision prepared by the trusted workflow host.
///
/// The apply capability is held only by the terminal host, not by the model,
/// tool transport, transcript, or any other tab.
pub struct PreparedDecision {
    markdown: String,
    apply: Box<dyn FnOnce() -> io::Result<PathBuf> + Send>,
}

impl PreparedDecision {
    /// Binds a complete preview to the exact, revalidating apply operation.
    ///
    /// The caller owns workflow authentication, stale-input checks, and
    /// durable receipt recording. Success returns the applied receipt path.
    pub fn new(
        markdown: String,
        apply: impl FnOnce() -> io::Result<PathBuf> + Send + 'static,
    ) -> Self {
        Self {
            markdown,
            apply: Box::new(apply),
        }
    }
}

/// A frozen scaffold preview for an operator-selected empty directory.
pub struct PreparedInitialization {
    markdown: String,
    apply: Box<dyn FnOnce() -> io::Result<()> + Send>,
}

impl PreparedInitialization {
    /// Binds a complete preview to Maerg's no-clobber initializer.
    ///
    /// The caller must revalidate the pinned directory and its emptiness
    /// before writing. Success must leave an inspectable Kvist project.
    pub fn new(markdown: String, apply: impl FnOnce() -> io::Result<()> + Send + 'static) -> Self {
        Self {
            markdown,
            apply: Box::new(apply),
        }
    }
}

pub(super) enum PreparedAction {
    Decision(PreparedDecision),
    Initialization(PreparedInitialization),
}

pub(super) enum ActionResult {
    Decision(PathBuf),
    Initialized,
}

impl PreparedAction {
    pub(super) fn markdown(&self) -> &str {
        match self {
            Self::Decision(action) => &action.markdown,
            Self::Initialization(action) => &action.markdown,
        }
    }

    pub(super) fn footer(&self) -> &'static str {
        match self {
            Self::Decision(_) => {
                " TRUSTED DECISION | Ctrl+Y apply exactly | Esc defer | No run or commit "
            }
            Self::Initialization(_) => {
                " TRUSTED SETUP | Ctrl+Y initialize | Esc defer | No provider contacted "
            }
        }
    }

    pub(super) fn apply(self) -> io::Result<ActionResult> {
        match self {
            Self::Decision(action) => (action.apply)().map(ActionResult::Decision),
            Self::Initialization(action) => (action.apply)().map(|()| ActionResult::Initialized),
        }
    }
}
