use std::{io, path::PathBuf};

/// A frozen decision prepared by the trusted workflow host.
///
/// The apply capability is held only by the terminal host, not by the model,
/// tool transport, transcript, or any other tab.
pub struct PreparedDecision {
    pub(super) markdown: String,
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

    pub(super) fn apply(self) -> io::Result<PathBuf> {
        (self.apply)()
    }
}
