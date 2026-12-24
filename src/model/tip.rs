//! Hover info tips: after the pointer rests on an item for
//! [`DELAY`], a small box shows its type, size, date and — loaded off the
//! UI thread — folder contents or image dimensions. Any press, scroll or
//! key hides it; moving to a neighbor while one is visible switches
//! immediately (no new delay).

use std::path::PathBuf;
use std::time::{Duration, Instant};

use super::explorer::Explorer;
use super::message::Message;

pub const DELAY: Duration = Duration::from_millis(600);

/// Folder entries named in a tip.
const PREVIEW_NAMES: usize = 5;

#[derive(Debug, Clone)]
pub struct Tip {
    pub index: usize,
    pub path: PathBuf,
    pub since: Instant,
    pub shown: bool,
    /// Slow details (None = not loaded / none).
    pub extra: Option<String>,
    /// Pointer position when the tip opened (window coordinates).
    pub at: iced::Point,
}

impl Explorer {
    /// While the pointer is over an item (tip pending or shown) the
    /// subscription forwards cursor moves, so the tip opens at the real
    /// pointer position and then follows it (main.rs).
    pub(crate) fn tip_follow(&self) -> bool {
        self.tip.is_some()
    }

    /// The pointer moved onto item `i` (or off all items).
    pub(crate) fn tip_hover(&mut self, i: Option<usize>) -> iced::Task<Message> {
        if !self.settings.infotips || self.renaming.is_some() || self.marquee.is_some() || self.dnd.active() {
            self.tip = None;
            return iced::Task::none();
        }
        let Some(i) = i else {
            self.tip = None;
            return iced::Task::none();
        };
        if self.tip.as_ref().is_some_and(|t| t.index == i) {
            return iced::Task::none();
        }
        let Some(path) = self.entries.get(i).map(|e| e.path.clone()) else {
            return iced::Task::none();
        };
        let shown = self.tip.as_ref().is_some_and(|t| t.shown);
        self.tip = Some(super::tip::Tip { index: i, path, since: Instant::now(), shown: false, extra: None, at: self.cursor });
        if shown { self.show_tip() } else { iced::Task::none() }
    }

    /// Timer: show the tip once the pointer rested long enough.
    pub(crate) fn tip_tick(&mut self) -> iced::Task<Message> {
        match &self.tip {
            Some(t) if !t.shown && t.since.elapsed() >= DELAY => self.show_tip(),
            _ => iced::Task::none(),
        }
    }

    fn show_tip(&mut self) -> iced::Task<Message> {
        let Some(t) = self.tip.as_mut() else { return iced::Task::none() };
        t.shown = true;
        t.at = self.cursor;
        let path = t.path.clone();
        let is_dir = self.entries.get(t.index).is_some_and(|e| e.is_dir());
        let is_image = crate::fs::is_image_name(&path.to_string_lossy());
        if !is_dir && !is_image {
            return iced::Task::none();
        }
        iced::Task::perform(
            async move {
                let extra = if is_dir { folder_summary(&path) } else { image_size(&path) };
                (path, extra)
            },
            |(p, e)| Message::TipInfo(p, e),
        )
    }

    pub(crate) fn tip_info(&mut self, path: PathBuf, extra: Option<String>) {
        if let Some(t) = self.tip.as_mut().filter(|t| t.path == path) {
            t.extra = extra;
        }
    }

    /// Lines of the visible tip.
    pub(crate) fn tip_lines(&self) -> Option<Vec<String>> {
        let t = self.tip.as_ref().filter(|t| t.shown)?;
        let e = self.entries.get(t.index)?;
        let mut lines = Vec::new();
        lines.push(e.name.clone());
        lines.push(format!("Type: {}", super::format::type_label(e)));
        if let Some(target) = &e.symlink_target {
            lines.push(format!("Target: {target}"));
        }
        if !e.is_dir() {
            lines.push(format!("Size: {}", super::format::format_size(e.size)));
        }
        if let Some(m) = e.modified {
            lines.push(format!("Date modified: {}", super::format::format_date(m)));
        }
        if self.search.is_some() {
            if let Some(parent) = e.path.parent() {
                lines.push(format!("Folder: {}", parent.display()));
            }
        }
        if let Some(x) = &t.extra {
            lines.push(x.clone());
        }
        Some(lines)
    }
}

/// "Contains: a.txt, b.png, …" or "Empty folder".
fn folder_summary(path: &std::path::Path) -> Option<String> {
    let mut names: Vec<String> = std::fs::read_dir(path)
        .ok()?
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| !n.starts_with('.'))
        .take(PREVIEW_NAMES + 1)
        .collect();
    if names.is_empty() {
        return Some("Empty folder".into());
    }
    let more = names.len() > PREVIEW_NAMES;
    names.truncate(PREVIEW_NAMES);
    Some(format!("Contains: {}{}", names.join(", "), if more { ", …" } else { "" }))
}

fn image_size(path: &std::path::Path) -> Option<String> {
    let (w, h) = image::image_dimensions(path).ok()?;
    Some(format!("Dimensions: {w} × {h}"))
}
