//! Applying fs worker results ([`FsEvent`]) to the model.

use std::collections::HashSet;
use std::path::PathBuf;

use crate::fs::{FsEvent, OpKind};

use super::dialog::{Confirm, Dialog};
use super::explorer::Explorer;
use super::message::Message;
use super::undo::UndoOp;

impl Explorer {
    pub(crate) fn handle_fs_event(&mut self, ev: FsEvent) -> iced::Task<Message> {
        match ev {
            FsEvent::BarListed { path, result } => {
                // only the listing the bar is waiting for opens a menu
                if self.bar_listing.take().as_deref() != Some(path.as_path()) {
                    return iced::Task::none();
                }
                match &result {
                    Ok(entries) => {
                        self.nav.store(&path, entries, self.show_hidden, &self.sched);
                        let mut dirs: Vec<PathBuf> = entries
                            .iter()
                            .filter(|e| e.is_dir() && (self.show_hidden || !e.is_hidden))
                            .map(|e| e.path.clone())
                            .collect();
                        dirs.sort_by(|a, b| super::format::natural_cmp(&file_name(a), &file_name(b)));
                        self.crumb_menu(path, dirs);
                    }
                    Err(e) => self.status = e.clone(),
                }
            }
            FsEvent::Listed { path, result } => {
                // every listing feeds the nav tree cache
                if let Ok(entries) = &result {
                    self.nav.store(&path, entries, self.show_hidden, &self.sched);
                }
                // search results own the file view until the search closes
                if path == self.cwd && self.search.is_none() {
                    self.loading = false;
                    match result {
                        Ok(entries) => self.apply_listing(entries),
                        Err(e) => {
                            self.entries.clear();
                            self.selected.clear();
                            self.renaming = None;
                            self.status = e;
                        }
                    }
                }
            }
            FsEvent::Volumes(v) => {
                // drive details again only when drives came or went (the
                // This PC watch tick re-reads the cheap drive list)
                let changed = v.iter().map(|x| &x.mount).ne(self.volumes.iter().map(|x| &x.mount));
                self.volumes = v;
                let missing = self.volumes.iter().any(|x| {
                    x.mount != std::path::Path::new("/") && !self.drives.iter().any(|d| d.mount == x.mount)
                });
                if self.is_this_pc() && (changed || missing) {
                    self.request_drive_info();
                }
            }
            FsEvent::DriveInfo(d) => match self.drives.iter_mut().find(|x| x.mount == d.mount) {
                Some(x) => *x = d,
                None => self.drives.push(d),
            },
            FsEvent::Created { parent, dir: _, result } => match result {
                Ok(name) => {
                    self.record_undo(UndoOp::Create(vec![parent.join(&name)]));
                    if parent == self.cwd {
                        self.pending_rename = Some(name);
                        self.request_listing();
                    }
                }
                Err(e) => self.status = format!("Could not create: {e}"),
            },
            FsEvent::Renamed { op, done, result } => {
                if let Err(e) = &result {
                    self.status = format!("Rename failed: {e}");
                }
                if !self.replaying.remove(&op) && !done.is_empty() {
                    self.record_undo(UndoOp::Move(done.clone()));
                }
                // keep the renamed items selected
                self.pending_select.extend(done.into_iter().map(|(_, to)| to));
                self.request_listing();
            }
            FsEvent::Stat { id, items, space } => self.props_stat(id, items, space),
            FsEvent::AttrsSet { result } => {
                if let Err(e) = result {
                    self.status = format!("Could not change attributes: {e}");
                }
                self.request_listing();
            }
            FsEvent::Apps { path, apps } => self.apps_loaded(path, apps),
            FsEvent::Launched { result } => {
                if let Err(e) = result {
                    self.status = format!("Open: {e}");
                }
            }
            FsEvent::DirSize { id, totals, done } => {
                if let Some(Dialog::Properties(p)) = &mut self.dialog
                    && p.id == id
                {
                    p.totals = Some(totals);
                    p.totals_done = done;
                }
            }
            FsEvent::SearchBatch { id, entries, done } => self.search_batch(id, entries, done),
            FsEvent::Conflict { op, sources, dest_dir, cut, names } => {
                self.ops.retain(|o| o.id != op);
                self.dialog = Some(Dialog::Conflict { sources, dest_dir, cut, names });
            }
            FsEvent::OpProgress { op, done_bytes, total_bytes, current, .. } => {
                if let Some(o) = self.ops.iter_mut().find(|o| o.id == op) {
                    o.done = done_bytes;
                    o.total = total_bytes;
                    o.current = Some(current);
                }
            }
            FsEvent::OpDone { op, kind, result, done, unsupported } => {
                self.ops.retain(|o| o.id != op);
                let replay = self.replaying.remove(&op);
                self.status = match &result {
                    Ok(()) => String::new(),
                    Err(e) if e.starts_with("Cancelled") => format!("{} cancelled", verb(kind)),
                    Err(e) => format!("{} failed: {e}", verb(kind)),
                };
                if !replay && let Some(u) = UndoOp::from_op(kind, &done) {
                    self.record_undo(u);
                }
                // select what was created in the current folder
                if matches!(kind, OpKind::Copy | OpKind::Move | OpKind::Extract | OpKind::Compress | OpKind::Link | OpKind::Restore) {
                    self.pending_select = done.iter().map(|(_, d)| d.clone()).collect();
                }
                if !unsupported.is_empty() {
                    self.dialog = Some(Dialog::Confirm(Confirm::TrashUnsupported(unsupported)));
                }
                self.request_listing();
            }
        }
        iced::Task::none()
    }

    /// Replace the entries with a fresh listing of the current folder,
    /// keeping selection, focus and an open rename by path.
    fn apply_listing(&mut self, entries: Vec<crate::fs::Entry>) {
        let mut keep_sel: HashSet<PathBuf> = self.selected_paths().into_iter().collect();
        // items just created/renamed/pasted replace the old selection
        if !self.pending_select.is_empty() {
            keep_sel = std::mem::take(&mut self.pending_select).into_iter().collect();
        }
        let keep_focus = self.focus_item.and_then(|i| self.entries.get(i)).map(|e| e.path.clone());
        let keep_rename = self
            .renaming
            .as_ref()
            .and_then(|(i, buf)| self.entries.get(*i).map(|e| (e.path.clone(), buf.clone())));
        let show_hidden = self.show_hidden;
        let kind = self.kind_filter;
        self.entries = entries
            .into_iter()
            .filter(|e| show_hidden || !e.is_hidden)
            .filter(|e| e.is_dir() || kind.is_none_or(|k| k.matches(&e.name)))
            .collect();
        self.sort_entries();
        self.selected = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| keep_sel.contains(&e.path))
            .map(|(i, _)| i)
            .collect();
        let focus = keep_focus
            .and_then(|p| self.entries.iter().position(|e| e.path == p))
            .or_else(|| self.selected.iter().next().copied());
        // without a kept focus the idle selector restarts on the first
        // item, invisible until keyboard navigation
        self.focus_shown = self.focus_shown && focus.is_some();
        self.focus_item = focus.or((!self.entries.is_empty()).then_some(0));
        self.hovered = None;
        self.tip = None;
        self.sel_anchor = None;
        self.renaming =
            keep_rename.and_then(|(p, buf)| self.entries.iter().position(|e| e.path == p).map(|i| (i, buf)));
        if let Some(pat) = crate::debug::select_pattern() {
            for (i, e) in self.entries.iter().enumerate() {
                if e.name.contains(&pat) {
                    self.selected.insert(i);
                }
            }
        }
        if let Some(name) = self.pending_rename.take()
            && let Some(i) = self.entries.iter().position(|e| e.name == name)
        {
            self.selected.clear();
            self.selected.insert(i);
            self.focus_item = Some(i);
            self.renaming = Some((i, name));
        }
    }
}

fn file_name(p: &std::path::Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

fn verb(kind: OpKind) -> &'static str {
    match kind {
        OpKind::Copy => "Copy",
        OpKind::Move => "Move",
        OpKind::Extract => "Extract",
        OpKind::Compress => "Compress",
        OpKind::Trash => "Delete",
        OpKind::Delete => "Delete",
        OpKind::Restore => "Restore",
        OpKind::Link => "Link",
    }
}
