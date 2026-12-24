//! The properties dialog: General (type, location, sizes, dates,
//! attributes), Permissions (unix mode bits) and the drive usage of the
//! volume. Metadata and folder sizes come from the fs workers
//! (`Job::Stat`, `Job::DirSize`); changes are applied with `Job::Rename`
//! and `Job::SetAttrs` on OK / Apply.

use std::path::PathBuf;

use crate::fs::{Job, OpId, Stat, StatKind};

use super::dialog::{Dialog, DialogMsg};
use super::explorer::Explorer;
use super::message::Message;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PropsTab {
    General,
    Permissions,
}

#[derive(Debug, Clone)]
pub struct Props {
    /// Id of the stat + folder-size jobs.
    pub id: OpId,
    pub paths: Vec<PathBuf>,
    pub tab: PropsTab,
    /// Metadata per path (empty while loading).
    pub items: Vec<(PathBuf, Result<Stat, String>)>,
    /// (free, total) bytes of the volume.
    pub space: Option<(u64, u64)>,
    /// Recursive totals (bytes, files, folders) and whether counting
    /// finished.
    pub totals: Option<crate::fs::Totals>,
    pub totals_done: bool,
    /// Default application name (single file).
    pub opens_with: Option<String>,
    /// Editable state. `None` = mixed across a multi-selection.
    pub name: String,
    pub readonly: Option<bool>,
    pub hidden: Option<bool>,
    pub mode: Option<u32>,
    pub dirty: bool,
    /// True when the target is a volume root (drive usage is shown).
    pub is_volume: bool,
}

#[derive(Debug, Clone)]
pub enum PropsMsg {
    Tab(PropsTab),
    Name(String),
    Readonly(bool),
    Hidden(bool),
    /// Toggle one permission bit (e.g. 0o400).
    ModeBit(u32),
    Apply,
}

/// The common value of `f` over all items, None if mixed or unknown.
fn common<T: PartialEq + Copy>(items: &[(PathBuf, Result<Stat, String>)], f: impl Fn(&Stat) -> T) -> Option<T> {
    let mut it = items.iter().filter_map(|(_, s)| s.as_ref().ok()).map(f);
    let first = it.next()?;
    it.all(|v| v == first).then_some(first)
}

impl Props {
    pub fn new(id: OpId, paths: Vec<PathBuf>, is_volume: bool) -> Self {
        let name = match paths.as_slice() {
            [one] => one.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| one.display().to_string()),
            _ => String::new(),
        };
        Props {
            id,
            paths,
            tab: PropsTab::General,
            items: Vec::new(),
            space: None,
            totals: None,
            totals_done: false,
            opens_with: None,
            name,
            readonly: None,
            hidden: None,
            mode: None,
            dirty: false,
            is_volume,
        }
    }

    /// Apply a `FsEvent::Stat` result.
    pub fn apply_stat(&mut self, items: Vec<(PathBuf, Result<Stat, String>)>, space: Option<(u64, u64)>) {
        self.readonly = common(&items, |s| s.readonly);
        self.hidden = common(&items, |s| s.hidden);
        self.mode = common(&items, |s| s.mode).flatten();
        self.items = items;
        self.space = space;
    }

    /// An edit in the dialog (everything except Apply).
    pub fn edit(&mut self, m: PropsMsg) {
        match m {
            PropsMsg::Tab(t) => self.tab = t,
            PropsMsg::Name(n) => {
                self.name = n;
                self.dirty = true;
            }
            PropsMsg::Readonly(v) => {
                self.readonly = Some(v);
                self.dirty = true;
            }
            PropsMsg::Hidden(v) => {
                self.hidden = Some(v);
                self.dirty = true;
            }
            PropsMsg::ModeBit(bit) => {
                if let Some(m) = self.mode.as_mut() {
                    *m ^= bit;
                    self.dirty = true;
                }
            }
            PropsMsg::Apply => {}
        }
    }

    /// The pending changes as jobs: an attribute job and a rename
    /// (from, to). Clears `dirty`; a rename retargets `paths`.
    pub fn take_changes(&mut self) -> (Option<Job>, Option<(PathBuf, PathBuf)>) {
        if !self.dirty {
            return (None, None);
        }
        let readonly = self.readonly.filter(|v| common(&self.items, |s| s.readonly) != Some(*v));
        let hidden = self.hidden.filter(|v| common(&self.items, |s| s.hidden) != Some(*v));
        let mode = self.mode.filter(|m| common(&self.items, |s| s.mode).flatten() != Some(*m));
        let attrs = (readonly.is_some() || hidden.is_some() || mode.is_some())
            .then(|| Job::SetAttrs { paths: self.paths.clone(), readonly, hidden, mode, exec: None });
        let mut rename = None;
        if let [one] = self.paths.as_slice() {
            let name = self.name.trim();
            if !name.is_empty() && Some(name) != one.file_name().and_then(|n| n.to_str()) {
                rename = Some((one.clone(), one.with_file_name(name)));
            }
        }
        if let Some((_, to)) = &rename {
            self.paths = vec![to.clone()];
        }
        self.dirty = false;
        (attrs, rename)
    }

    pub fn single(&self) -> Option<&Stat> {
        match self.items.as_slice() {
            [(_, Ok(s))] => Some(s),
            _ => None,
        }
    }

    /// Kinds summary: "3 files, 2 folders".
    pub fn count_label(&self) -> String {
        let (mut files, mut dirs) = (0, 0);
        for (_, s) in &self.items {
            match s.as_ref().map(|s| s.kind) {
                Ok(StatKind::Dir) => dirs += 1,
                Ok(_) => files += 1,
                Err(_) => {}
            }
        }
        let plural = |n: usize, w: &str| format!("{n} {w}{}", if n == 1 { "" } else { "s" });
        match (files, dirs) {
            (f, 0) => plural(f, "file"),
            (0, d) => plural(d, "folder"),
            (f, d) => format!("{}, {}", plural(f, "file"), plural(d, "folder")),
        }
    }
}

impl Explorer {
    /// Properties of the selection, or the current folder: a separate
    /// window (own process, like the file-operation dialogs); the
    /// in-window dialog is the fallback when that cannot start.
    pub(crate) fn open_properties(&mut self) {
        let mut paths = self.selected_paths();
        if paths.is_empty() {
            paths.push(self.cwd.clone());
        }
        match crate::props_window::spawn(&paths, self.dark) {
            Ok(()) => return,
            Err(e) => self.status = format!("Properties window could not start ({e})"),
        }
        let id = self.sched.next_id();
        self.sched.send(Job::Stat { id, paths: paths.clone() });
        // folder sizes are counted in the background; a single file's
        // size is in its stat
        self.sched.send(Job::DirSize { id, paths: paths.clone() });
        if let [one] = paths.as_slice()
            && self.entries.iter().any(|e| &e.path == one && !e.is_dir())
        {
            self.sched.send(Job::Apps(one.clone()));
        }
        let is_volume = paths.len() == 1 && (paths[0].parent().is_none() || self.volumes.iter().any(|v| v.mount == paths[0]));
        self.dialog = Some(Dialog::Properties(Box::new(Props::new(id, paths, is_volume))));
    }

    /// Stat results for the open dialog.
    pub(crate) fn props_stat(&mut self, id: OpId, items: Vec<(PathBuf, Result<Stat, String>)>, space: Option<(u64, u64)>) {
        let Some(Dialog::Properties(p)) = &mut self.dialog else { return };
        if p.id != id {
            return;
        }
        p.apply_stat(items, space);
    }

    pub(crate) fn props_update(&mut self, mut p: Props, msg: DialogMsg) -> iced::Task<Message> {
        match msg {
            DialogMsg::Props(PropsMsg::Apply) => self.props_apply(&mut p),
            DialogMsg::Props(m) => p.edit(m),
            DialogMsg::Accept => {
                self.props_apply(&mut p);
                self.sched.cancel(p.id);
                return iced::Task::none(); // closed
            }
            DialogMsg::Cancel => {
                self.sched.cancel(p.id);
                return iced::Task::none();
            }
            _ => {}
        }
        self.dialog = Some(Dialog::Properties(Box::new(p)));
        iced::Task::none()
    }

    fn props_apply(&mut self, p: &mut Props) {
        let (attrs, rename) = p.take_changes();
        if let Some(job) = attrs {
            self.sched.send(job);
        }
        // rename last: the attribute job still sees the old path
        if let Some(pair) = rename {
            self.rename_paths(vec![pair]);
        }
    }
}
