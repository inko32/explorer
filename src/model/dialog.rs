//! Modal dialogs. At most one is open (`Explorer::dialog`); keyboard
//! input goes to it (Enter = default button, Escape = cancel) and the
//! view draws it above everything (`crate::dialog`).

use std::path::PathBuf;

use crate::fs::{ConflictPolicy, Job, OpId};

use super::explorer::Explorer;
use super::message::Message;
use super::props::Props;

#[derive(Debug, Clone)]
pub enum Dialog {
    Confirm(Confirm),
    /// Copy/move targets already exist: Replace / Skip / Keep both.
    Conflict { sources: Vec<PathBuf>, dest_dir: PathBuf, cut: bool, names: Vec<String> },
    Properties(Box<Props>),
    OpenWith(OpenWith),
}

/// A destructive action waiting for OK.
#[derive(Debug, Clone)]
pub enum Confirm {
    /// Shift+Delete / "Delete permanently".
    DeletePermanent(Vec<PathBuf>),
    /// These items are on a location without trash and were NOT
    /// deleted; OK deletes them permanently.
    TrashUnsupported(Vec<PathBuf>),
}

impl Confirm {
    pub fn paths(&self) -> &[PathBuf] {
        match self {
            Confirm::DeletePermanent(p) | Confirm::TrashUnsupported(p) => p,
        }
    }

    pub fn title(&self) -> &'static str {
        match self {
            Confirm::DeletePermanent(_) => "Delete permanently",
            Confirm::TrashUnsupported(_) => "Recycle Bin not available",
        }
    }

    pub fn text(&self) -> String {
        let what = describe(self.paths());
        match self {
            Confirm::DeletePermanent(_) => {
                format!("Permanently delete {what}?\nThis cannot be undone.")
            }
            Confirm::TrashUnsupported(_) => format!(
                "This location has no Recycle Bin, so {what} cannot be moved there.\nDelete permanently instead? This cannot be undone."
            ),
        }
    }
}

/// "\"name\"" for one path, "these N items" for more.
pub fn describe(paths: &[PathBuf]) -> String {
    match paths {
        [one] => format!(
            "\"{}\"",
            one.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| one.display().to_string())
        ),
        many => format!("these {} items", many.len()),
    }
}

/// The "Open with" chooser.
#[derive(Debug, Clone)]
pub struct OpenWith {
    pub paths: Vec<PathBuf>,
    /// None while loading.
    pub apps: Option<Vec<crate::fs::AppInfo>>,
    pub selected: Option<usize>,
    pub make_default: bool,
}

#[derive(Debug, Clone)]
pub enum DialogMsg {
    /// Default button (Enter).
    Accept,
    /// Cancel / close (Escape).
    Cancel,
    Conflict(ConflictPolicy),
    Props(super::props::PropsMsg),
    AppPick(usize),
    AppDefault(bool),
}

impl Explorer {
    pub(crate) fn dialog_update(&mut self, msg: DialogMsg) -> iced::Task<Message> {
        let Some(dialog) = self.dialog.take() else {
            return iced::Task::none();
        };
        match (dialog, msg) {
            (Dialog::Confirm(c), DialogMsg::Accept) => {
                let op = self.sched.next_id();
                self.sched.send(Job::DeletePermanent { op, paths: c.paths().to_vec() });
                self.op_started(op, crate::fs::OpKind::Delete);
            }
            (Dialog::Confirm(Confirm::TrashUnsupported(p)), DialogMsg::Cancel) => {
                self.status = format!("{} kept (not deleted)", describe(&p));
            }
            (Dialog::Confirm(_), DialogMsg::Cancel) => {}
            // other messages do not apply to a confirmation: keep it open
            (d @ Dialog::Confirm(_), _) => self.dialog = Some(d),
            (Dialog::Conflict { sources, dest_dir, cut, .. }, DialogMsg::Conflict(policy)) => {
                self.start_transfer(sources, dest_dir, cut, policy);
            }
            // Enter on the conflict dialog = Keep both (never destructive)
            (Dialog::Conflict { sources, dest_dir, cut, .. }, DialogMsg::Accept) => {
                self.start_transfer(sources, dest_dir, cut, ConflictPolicy::KeepBoth);
            }
            (Dialog::Conflict { .. }, _) => self.status = "Cancelled".into(),
            (Dialog::Properties(p), msg) => return self.props_update(*p, msg),
            (Dialog::OpenWith(mut o), DialogMsg::AppPick(i)) => {
                o.selected = Some(i);
                self.dialog = Some(Dialog::OpenWith(o));
            }
            (Dialog::OpenWith(mut o), DialogMsg::AppDefault(v)) => {
                o.make_default = v;
                self.dialog = Some(Dialog::OpenWith(o));
            }
            (Dialog::OpenWith(o), DialogMsg::Accept) => {
                let app = o.selected.and_then(|i| o.apps.as_ref()?.get(i).cloned());
                match app {
                    Some(app) => self.sched.send(Job::OpenWith {
                        app_id: app.id,
                        paths: o.paths,
                        make_default: o.make_default,
                    }),
                    // nothing picked yet: stay open
                    None => self.dialog = Some(Dialog::OpenWith(o)),
                }
            }
            (Dialog::OpenWith(_), _) => {}
        }
        iced::Task::none()
    }

    pub(crate) fn op_started(&mut self, op: OpId, kind: crate::fs::OpKind) {
        self.ops.push(super::explorer::RunningOp { id: op, kind, done: 0, total: 0, current: None });
    }
}

impl Explorer {
    /// "Open with": the chooser (unix) or the system dialog (Windows).
    pub(crate) fn open_with(&mut self) {
        let paths: Vec<PathBuf> = self
            .selected
            .iter()
            .filter_map(|&i| self.entries.get(i))
            .filter(|e| !e.is_dir())
            .map(|e| e.path.clone())
            .collect();
        let Some(first) = paths.first().cloned() else { return };
        if cfg!(windows) {
            self.sched.send(Job::OpenWith { app_id: String::new(), paths, make_default: false });
            return;
        }
        self.sched.send(Job::Apps(first));
        self.dialog = Some(Dialog::OpenWith(OpenWith { paths, apps: None, selected: None, make_default: false }));
    }

    /// Application list for the chooser or the properties dialog.
    pub(crate) fn apps_loaded(&mut self, path: PathBuf, apps: Vec<crate::fs::AppInfo>) {
        match &mut self.dialog {
            Some(Dialog::OpenWith(o)) if o.paths.first() == Some(&path) => {
                o.selected = apps.iter().position(|a| a.is_default).or((!apps.is_empty()).then_some(0));
                o.apps = Some(apps);
            }
            Some(Dialog::Properties(p)) if p.paths.first() == Some(&path) => {
                p.opens_with = apps.iter().find(|a| a.is_default).map(|a| a.name.clone());
            }
            _ => {}
        }
    }
}
