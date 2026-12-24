//! Keyboard bindings. While a text field, menu or dialog has focus only
//! its own keys are handled here; everything else maps to messages.
//!
//! Type-ahead: plain characters jump to the next item whose name starts
//! with the typed text; typing again within [`TYPE_AHEAD_RESET`]
//! extends the text.

use std::time::{Duration, Instant};

use iced::keyboard::{key::Named, Event as KeyEvent, Key};

use super::dialog::DialogMsg;
use super::explorer::Explorer;
use super::message::{FocusDir, Jump, Message};

pub const TYPE_AHEAD_RESET: Duration = Duration::from_millis(1000);

impl Explorer {
    pub(crate) fn key_message(&self, event: &iced::Event) -> Option<Message> {
        let iced::Event::Keyboard(KeyEvent::KeyPressed { key, modifiers: m, text, .. }) = event else {
            return None;
        };
        let named = |n: Named| key == &Key::Named(n);
        if self.dialog.is_some() {
            return match key {
                Key::Named(Named::Enter) => Some(Message::Dialog(DialogMsg::Accept)),
                Key::Named(Named::Escape) => Some(Message::Dialog(DialogMsg::Cancel)),
                _ => None,
            };
        }
        if self.menu.is_some() {
            return named(Named::Escape).then_some(Message::CloseMenu);
        }
        if self.renaming.is_some() {
            return named(Named::Escape).then_some(Message::CancelRename);
        }
        if self.address_edit.is_some() {
            return named(Named::Escape).then_some(Message::CancelAddressEdit);
        }
        if self.search_active {
            return named(Named::Escape).then_some(Message::CancelSearch);
        }
        let (ctrl, shift, alt) = (m.control(), m.shift(), m.alt());
        Some(match key {
            Key::Named(Named::ContextMenu) => Message::MenuKey,
            Key::Named(Named::F10) if shift => Message::MenuKey,
            Key::Named(Named::F2) => Message::RenameSelected,
            Key::Named(Named::F3) => Message::SearchEditStart,
            Key::Named(Named::F4) => Message::AddressEditStart,
            Key::Named(Named::F5) => Message::Refresh,
            Key::Named(Named::F11) => Message::ToggleFullscreen,
            Key::Named(Named::Delete) if shift => Message::DeletePermanent,
            Key::Named(Named::Delete) => Message::DeleteSelection,
            Key::Named(Named::Enter) if alt => Message::Properties,
            Key::Named(Named::Enter) => Message::OpenSelection,
            Key::Named(Named::Backspace) => Message::Up,
            Key::Named(Named::Escape) if !self.ops.is_empty() => Message::CancelOperation,
            Key::Named(Named::Escape) if self.search.is_some() => Message::CancelSearch,
            Key::Named(Named::ArrowLeft) if alt => Message::Back,
            Key::Named(Named::ArrowRight) if alt => Message::Forward,
            Key::Named(Named::ArrowUp) if alt => Message::Up,
            Key::Named(Named::ArrowUp) => Message::FocusMove(FocusDir::Up),
            Key::Named(Named::ArrowDown) => Message::FocusMove(FocusDir::Down),
            Key::Named(Named::ArrowLeft) => Message::FocusMove(FocusDir::Left),
            Key::Named(Named::ArrowRight) => Message::FocusMove(FocusDir::Right),
            Key::Named(Named::Home) => Message::FocusJump(Jump::Home),
            Key::Named(Named::End) => Message::FocusJump(Jump::End),
            Key::Named(Named::PageUp) => Message::FocusJump(Jump::PageUp),
            Key::Named(Named::PageDown) => Message::FocusJump(Jump::PageDown),
            Key::Named(Named::Space) if !self.typeahead_active() => Message::FocusSpace,
            Key::Character(c) if alt && c.as_str() == "d" => Message::AddressEditStart,
            Key::Character(c) if ctrl => match (c.to_lowercase().as_str(), shift) {
                ("c", true) => Message::CopyPath,
                ("c", false) => Message::CopySelection,
                ("x", _) => Message::CutSelection,
                ("v", _) => Message::Paste,
                ("a", _) => Message::SelectAll,
                ("z", _) => Message::Undo,
                ("y", _) => Message::Redo,
                ("n", true) => Message::NewFolder,
                ("n", false) => Message::NewWindow,
                ("f" | "e", _) => Message::SearchEditStart,
                ("l", _) => Message::AddressEditStart,
                ("+" | "=", _) => Message::ZoomStep(1),
                ("-", _) => Message::ZoomStep(-1),
                _ => return None,
            },
            // plain typing: type-ahead (text includes the layout's
            // character, e.g. shifted letters)
            _ if !ctrl && !alt => {
                let t = text.as_ref()?.to_string();
                if t.chars().any(char::is_control) || t.is_empty() {
                    return None;
                }
                Message::TypeAhead(t)
            }
            _ => return None,
        })
    }

    fn typeahead_active(&self) -> bool {
        self.typeahead.as_ref().is_some_and(|(_, t)| t.elapsed() < TYPE_AHEAD_RESET)
    }

    /// Jump to the next item whose name starts with the typed text.
    pub(crate) fn type_ahead(&mut self, s: String) -> iced::Task<Message> {
        let buf = match self.typeahead.take() {
            Some((mut b, t)) if t.elapsed() < TYPE_AHEAD_RESET => {
                b.push_str(&s);
                b
            }
            _ => s,
        };
        self.typeahead = Some((buf.clone(), Instant::now()));
        let needle = buf.to_lowercase();
        let n = self.entries.len();
        if n == 0 {
            return iced::Task::none();
        }
        // repeating one letter cycles through its items; a longer text
        // re-matches from the current item
        let repeat = needle.chars().count() > 1 && needle.chars().all(|c| Some(c) == needle.chars().next());
        let key: String = if repeat { needle.chars().take(1).collect() } else { needle.clone() };
        let start = self.focus_item.unwrap_or(0);
        let first = if needle.chars().count() == 1 || repeat { start + 1 } else { start };
        let hit = (0..n)
            .map(|k| (first + k) % n)
            .find(|&i| self.entries[i].name.to_lowercase().starts_with(&key));
        match hit {
            Some(i) => self.focus_select(i),
            None => iced::Task::none(),
        }
    }

    /// Home / End / PageUp / PageDown.
    pub(crate) fn focus_jump(&mut self, j: Jump) -> iced::Task<Message> {
        let n = self.entries.len();
        if n == 0 {
            return iced::Task::none();
        }
        let cur = self.focus_item.unwrap_or(0);
        let target = match j {
            Jump::Home => 0,
            Jump::End => n - 1,
            Jump::PageUp | Jump::PageDown => {
                let dir = if j == Jump::PageUp { FocusDir::Up } else { FocusDir::Down };
                let mut i = cur;
                for _ in 0..self.page_rows() {
                    match self.neighbor(i, dir) {
                        Some(k) => i = k,
                        None => break,
                    }
                }
                i
            }
        };
        if self.shift_held {
            let anchor = self.sel_anchor.unwrap_or(cur);
            self.selected = (anchor.min(target)..=anchor.max(target)).collect();
            self.focus_item = Some(target);
            self.focus_shown = true;
            return self.scroll_item_into_view(target);
        }
        self.focus_select(target)
    }

    /// Focus and select item `i` alone, and scroll to it.
    fn focus_select(&mut self, i: usize) -> iced::Task<Message> {
        self.focus_item = Some(i);
        self.focus_shown = true;
        self.selected.clear();
        self.selected.insert(i);
        self.sel_anchor = Some(i);
        self.scroll_item_into_view(i)
    }
}
