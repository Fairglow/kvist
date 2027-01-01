use std::io;

use serde_json::json;

use super::{Job, Read, Workspace, bookmark, navigator};

pub(super) enum BookmarkResult {
    Saved,
    Reopen(bookmark::Target),
}

impl Workspace {
    pub(super) fn check_profile(&mut self) {
        if self.generation.is_some() || self.checking.is_some() || self.setup.is_some() {
            self.message("Finish or cancel the current navigator operation before checking");
            return;
        }
        let Some(profile) = self.profile.clone() else {
            self.message("Inspect a local profile with :setup before sending the synthetic check");
            return;
        };
        match Job::spawn("krona-provider-check", move |cancel| {
            navigator::check(&profile, &cancel)
        }) {
            Ok(job) => {
                self.checking = Some(job);
                self.status =
                    "Checking the displayed provider with a synthetic prompt • :cancel".into();
            }
            Err(error) => self.message(&format!("Unable to start the provider check: {error}")),
        }
    }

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
        if let Some(result) = self.checking.as_mut().and_then(Job::result) {
            self.checking = None;
            match result {
                Ok(()) => self.message("Provider check passed. Chat permission is unchanged."),
                Err(error) => self.message(&error.to_string()),
            }
        }
        if let Some(result) = self.bookmark.as_mut().and_then(Job::result) {
            self.bookmark = None;
            match result {
                Ok(BookmarkResult::Saved) => self.message("Workspace bookmark saved"),
                Ok(BookmarkResult::Reopen(bookmark::Target::Document(locator))) => {
                    self.open_read(Read::Document(locator), false);
                }
                Ok(BookmarkResult::Reopen(bookmark::Target::Observer(component))) => {
                    self.open_read(
                        Read::tool("kvist.run_get", json!({"component":component})),
                        true,
                    );
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    self.message(
                        "No workspace bookmark for this checkout. Use :bookmark to save a view.",
                    );
                }
                Err(error) => self.message(&format!("Workspace bookmark unavailable: {error}")),
            }
        }
    }
}
