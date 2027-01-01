use blad::{DocumentViewer, ViewerOptions};

pub(super) struct Tab {
    pub(super) id: u64,
    pub(super) slot: Option<u8>,
    pub(super) key: String,
    pub(super) title: String,
    pub(super) view: DocumentViewer,
    pub(super) pinned: bool,
    focused: u64,
}

pub(super) struct Tabs {
    pub(super) contents: Vec<Tab>,
    pub(super) focus: u64,
    sequence: u64,
    clock: u64,
}

impl Tabs {
    pub(super) fn new(welcome: &str) -> Self {
        Self {
            contents: vec![Tab {
                id: 1,
                slot: Some(1),
                key: "navigator".into(),
                title: "Krona".into(),
                view: viewer(welcome),
                pinned: true,
                focused: 0,
            }],
            focus: 1,
            sequence: 1,
            clock: 0,
        }
    }

    pub(super) fn get_mut(&mut self, id: u64) -> Option<&mut Tab> {
        self.contents.iter_mut().find(|tab| tab.id == id)
    }

    pub(super) fn select(&mut self, id: u64) {
        self.clock = self.clock.saturating_add(1);
        let clock = self.clock;
        if let Some(tab) = self.get_mut(id) {
            tab.focused = clock;
            self.focus = id;
        }
    }

    pub(super) fn by_slot(&mut self, slot: u8) {
        if let Some(tab) = self.contents.iter().find(|tab| tab.slot == Some(slot)) {
            self.select(tab.id);
        }
    }

    pub(super) fn cycle(&mut self, reverse: bool) {
        let index = self
            .contents
            .iter()
            .position(|tab| tab.id == self.focus)
            .unwrap_or_default();
        let len = self.contents.len();
        let index = if reverse {
            (index + len - 1) % len
        } else {
            (index + 1) % len
        };
        self.select(self.contents[index].id);
    }

    pub(super) fn open(&mut self, key: String, title: String, markdown: &str, focus: bool) -> u64 {
        if let Some(tab) = self.contents.iter().find(|tab| tab.key == key) {
            let id = tab.id;
            if focus {
                self.select(id);
            }
            return id;
        }
        let slot = self.free_slot();
        self.sequence += 1;
        let id = self.sequence;
        self.contents.push(Tab {
            id,
            slot,
            key,
            title,
            view: viewer(markdown),
            pinned: false,
            focused: self.clock,
        });
        if focus {
            self.select(id);
        }
        id
    }

    fn free_slot(&mut self) -> Option<u8> {
        (2..=11)
            .find(|slot| !self.contents.iter().any(|tab| tab.slot == Some(*slot)))
            .or_else(|| {
                self.contents
                    .iter_mut()
                    .filter(|tab| !tab.pinned && tab.slot.is_some())
                    .min_by_key(|tab| (tab.focused, tab.id))
                    .and_then(|tab| tab.slot.take())
            })
    }

    pub(super) fn promote(&mut self) {
        if self
            .contents
            .iter()
            .any(|tab| tab.id == self.focus && tab.slot.is_none())
        {
            let slot = self.free_slot();
            if let Some(tab) = self.get_mut(self.focus) {
                tab.slot = slot;
            }
        }
    }

    pub(super) fn close(&mut self, id: u64) {
        if id == 1 {
            return;
        }
        self.contents.retain(|tab| tab.id != id);
        if id == self.focus {
            self.select(1);
        }
    }
}

pub(super) fn viewer(markdown: &str) -> DocumentViewer {
    let text = crate::error::terminal_text(markdown);
    DocumentViewer::from_text(
        &text,
        ViewerOptions {
            syntax: Some("markdown".into()),
            theme: "terminal".into(),
            wrap: true,
            ..ViewerOptions::default()
        },
    )
}

#[cfg(test)]
mod tests {
    use super::Tabs;

    #[test]
    fn slots_are_stable_and_overflow_does_not_close_pinned_or_demoted_tabs() {
        let mut tabs = Tabs::new("");
        let first = tabs.open("first".into(), "First".into(), "", true);
        tabs.get_mut(first).unwrap().pinned = true;
        let second = tabs.open("second".into(), "Second".into(), "", true);
        for id in 0..8 {
            tabs.open(id.to_string(), "Other".into(), "", true);
        }
        let last = tabs.open("last".into(), "Last".into(), "", true);
        assert_eq!(tabs.get_mut(first).unwrap().slot, Some(2));
        assert_eq!(tabs.get_mut(second).unwrap().slot, None);
        assert_eq!(tabs.get_mut(last).unwrap().slot, Some(3));
        tabs.close(last);
        assert_eq!(tabs.get_mut(second).unwrap().slot, None);
        tabs.select(second);
        tabs.promote();
        assert_eq!(tabs.get_mut(second).unwrap().slot, Some(3));
        tabs.close(1);
        assert!(tabs.get_mut(1).is_some());
    }

    #[test]
    fn full_pinned_strip_keeps_new_tabs_in_the_cycle_without_stealing_a_slot() {
        let mut tabs = Tabs::new("");
        for id in 2..=11 {
            let tab = tabs.open(id.to_string(), "Pinned".into(), "", false);
            tabs.get_mut(tab).unwrap().pinned = true;
        }
        let overflow = tabs.open("extra".into(), "Extra".into(), "", false);
        assert_eq!(tabs.get_mut(overflow).unwrap().slot, None);
        assert_eq!(tabs.focus, 1);
        tabs.cycle(true);
        assert_eq!(tabs.focus, overflow);
        tabs.close(6);
        assert_eq!(tabs.get_mut(overflow).unwrap().slot, None);
        tabs.promote();
        assert_eq!(tabs.get_mut(overflow).unwrap().slot, Some(6));
    }
}
