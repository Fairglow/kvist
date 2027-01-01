use std::io;

use serde_json::json;

use super::{Job, Read, Workspace, bookmark};

pub(super) enum BookmarkResult {
    Saved,
    Reopen(bookmark::Target),
}

impl Workspace {
    pub(super) fn bookmark(&mut self, reopen: bool) {
        let Some(root) = self.root.clone() else {
            self.message("Bookmarks are scoped to a Kvist project");
            return;
        };
        if self.bookmark.is_some() {
            self.message("A bookmark operation is already in progress");
            return;
        }
        let target = if reopen {
            None
        } else if let Some(locator) = self.local_documents.get(&self.tabs.focus) {
            Some(bookmark::Target::Document(locator.clone()))
        } else {
            let Some(view) = self.views.get(&self.tabs.focus) else {
                self.message("Select a document or retained-run view to bookmark");
                return;
            };
            match &view.read {
                Read::Document(locator) => Some(bookmark::Target::Document(locator.clone())),
                Read::Tool {
                    name: "kvist.run_get",
                    args,
                } if view.watch => args["component"]
                    .as_str()
                    .map(|component| bookmark::Target::Observer(component.into())),
                _ => {
                    self.message("Only document and retained-run views can be bookmarked");
                    return;
                }
            }
        };
        match Job::spawn("krona-bookmark", move |_| match (reopen, target) {
            (true, _) => bookmark::load(&root).map(BookmarkResult::Reopen),
            (false, Some(target)) => bookmark::save(&root, target).map(|()| BookmarkResult::Saved),
            (false, None) => Err(io::Error::other("Bookmark target is not available")),
        }) {
            Ok(job) => self.bookmark = Some(job),
            Err(error) => self.message(&format!("Unable to start bookmark operation: {error}")),
        }
    }

    pub(super) fn receive_continuity(&mut self) {
        if let Some(result) = self.bookmark.as_mut().and_then(Job::result) {
            self.bookmark = None;
            match result {
                Ok(BookmarkResult::Saved) => self.message("Workspace bookmark saved"),
                Ok(BookmarkResult::Reopen(bookmark::Target::Document(locator))) => {
                    self.open_local_document(&locator, false);
                }
                Ok(BookmarkResult::Reopen(bookmark::Target::Observer(component))) => {
                    self.open_read(
                        Read::tool("kvist.run_get", json!({"component":component})),
                        true,
                    );
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    self.message(
                        "No workspace bookmark for this checkout. Use Ctrl+S to save a view.",
                    );
                }
                Err(error) => self.message(&format!("Workspace bookmark unavailable: {error}")),
            }
        }
    }
}
