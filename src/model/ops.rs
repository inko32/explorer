//! File operations started from the UI: clipboard, paste, delete,
//! rename, new items, compress/extract, attributes and pins. The work
//! itself runs on the fs workers (`crate::fs::Job`).

use std::path::PathBuf;

use crate::fs::archive::{self, Format};
use crate::fs::{ConflictPolicy, Job, OpKind};

use super::dialog::{Confirm, Dialog};
use super::explorer::Explorer;
use super::message::ClipMode;

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

impl Explorer {
    pub(crate) fn copy_or_cut(&mut self, mode: ClipMode) {
        let paths = self.selected_paths();
        if paths.is_empty() {
            return;
        }
        let n = paths.len();
        crate::clipboard::write_files(&paths, mode == ClipMode::Cut);
        self.clipboard = Some((mode, paths));
        self.status = match mode {
            ClipMode::Copy => format!("Copied {n} item{}", plural(n)),
            ClipMode::Cut => format!("Cut {n} item{}", plural(n)),
        };
    }

    pub(crate) fn paste(&mut self) {
        // files copied in another program win over our own clipboard
        let (mode, sources) = match crate::clipboard::read_files() {
            Some((paths, cut)) if !paths.is_empty() => (if cut { ClipMode::Cut } else { ClipMode::Copy }, paths),
            _ => match self.clipboard.clone() {
                Some(c) => c,
                None => return,
            },
        };
        let cut = mode == ClipMode::Cut;
        if self.transfer_to(sources, self.cwd.clone(), cut) && cut {
            // a cut is consumed by the paste
            self.clipboard = None;
            crate::clipboard::clear_files();
        }
    }

    /// Validate and start a copy/move into `dest`. False if refused.
    pub(crate) fn transfer_to(&mut self, sources: Vec<PathBuf>, dest: PathBuf, cut: bool) -> bool {
        if crate::fs::archive::resolve(&dest).is_some() {
            self.status = "Archives are read-only".into();
            return false;
        }
        // a move into the sources' own folder is a no-op; a copy there
        // makes "name (2)"
        let sources: Vec<PathBuf> = sources
            .into_iter()
            .filter(|src| crate::dnd::sources_fit_for(std::slice::from_ref(src), &dest, cut))
            .collect();
        if sources.is_empty() {
            self.status = if cut {
                "The selection is already in this folder".into()
            } else {
                "Cannot copy a folder into itself".into()
            };
            return false;
        }
        self.start_transfer(sources, dest, cut, ConflictPolicy::Ask);
        true
    }

    /// Send a copy/move job (no validation).
    pub(crate) fn start_transfer(&mut self, sources: Vec<PathBuf>, dest_dir: PathBuf, cut: bool, policy: ConflictPolicy) {
        let op = self.sched.next_id();
        self.sched.send(Job::Copy { op, sources, dest_dir, cut, policy });
        self.op_started(op, if cut { OpKind::Move } else { OpKind::Copy });
    }

    /// Delete key: move the selection to the trash.
    pub(crate) fn delete_selection(&mut self) {
        let paths = self.selected_paths();
        if paths.is_empty() {
            return;
        }
        if crate::fs::inside_archive(&paths[0]) {
            self.status = "Archives are read-only".into();
            return;
        }
        let op = self.sched.next_id();
        self.sched.send(Job::Trash { op, paths });
        self.op_started(op, OpKind::Trash);
    }

    /// Shift+Delete: ask, then delete permanently.
    pub(crate) fn delete_permanent(&mut self) {
        let paths = self.selected_paths();
        if paths.is_empty() {
            return;
        }
        if crate::fs::inside_archive(&paths[0]) {
            self.status = "Archives are read-only".into();
            return;
        }
        self.dialog = Some(Dialog::Confirm(Confirm::DeletePermanent(paths)));
    }

    pub fn start_rename(&mut self) {
        if let Some(&i) = self.selected.iter().next()
            && let Some(e) = self.entries.get(i)
        {
            self.renaming = Some((i, e.name.clone()));
        }
    }

    pub(crate) fn commit_rename(&mut self, new_name: String) {
        let name = new_name.trim().to_string();
        let Some((i, _)) = self.renaming.take() else { return };
        let Some(e) = self.entries.get(i) else { return };
        if name.is_empty() || name == e.name {
            return;
        }
        if name.contains(['/', '\0']) || (cfg!(windows) && name.contains(['\\', ':', '*', '?', '"', '<', '>', '|'])) {
            self.status = format!("\"{name}\" is not a valid name");
            return;
        }
        let from = e.path.clone();
        let to = from.with_file_name(&name);
        self.rename_paths(vec![(from, to)]);
    }

    pub(crate) fn rename_paths(&mut self, pairs: Vec<(PathBuf, PathBuf)>) {
        let op = self.sched.next_id();
        self.sched.send(Job::Rename { op, pairs });
    }

    pub(crate) fn new_text_file(&mut self) {
        self.sched.send(Job::NewFile { parent: self.cwd.clone(), name: "New Text Document.txt".into() });
    }

    pub(crate) fn compress(&mut self, format: Format) {
        let paths = self.selected_paths();
        if paths.is_empty() || crate::fs::inside_archive(&paths[0]) {
            return;
        }
        let op = self.sched.next_id();
        self.sched.send(Job::Compress { op, sources: paths, dest_dir: self.cwd.clone(), format });
        self.op_started(op, OpKind::Compress);
    }

    /// Extract the selected archive(s) into the current folder.
    pub(crate) fn extract_here(&mut self) {
        let archives: Vec<PathBuf> =
            self.selected_paths().into_iter().filter(|p| archive::is_archive_path(p)).collect();
        if archives.is_empty() {
            // inside an archive: extract the selection to the archive's folder
            if let Some((a, _)) = archive::resolve(&self.cwd) {
                let dest = a.parent().map(PathBuf::from).unwrap_or_default();
                let sel = self.selected_paths();
                if !sel.is_empty() {
                    self.start_transfer(sel, dest, false, ConflictPolicy::Ask);
                }
            }
            return;
        }
        for a in archives {
            let op = self.sched.next_id();
            self.sched.send(Job::Extract { op, archive: a, dest_dir: self.cwd.clone() });
            self.op_started(op, OpKind::Extract);
        }
    }

    /// Toggle "hidden" on the selection (all hidden -> show, else hide).
    pub(crate) fn hide_selected(&mut self) {
        let sel: Vec<&crate::fs::Entry> = self.selected.iter().filter_map(|&i| self.entries.get(i)).collect();
        if sel.is_empty() {
            return;
        }
        let hide = !sel.iter().all(|e| e.is_hidden);
        let paths = sel.iter().map(|e| e.path.clone()).collect();
        self.sched.send(Job::SetAttrs { paths, readonly: None, hidden: Some(hide), mode: None, exec: None });
    }

    /// Pin `target`, else the selected folder, else the current folder.
    pub(crate) fn pin(&mut self, target: Option<PathBuf>) {
        let target = target.unwrap_or_else(|| {
            self.selected
                .iter()
                .filter_map(|&i| self.entries.get(i))
                .find(|e| e.is_dir())
                .map(|e| e.path.clone())
                .unwrap_or_else(|| self.cwd.clone())
        });
        if !self.settings.pinned.contains(&target) {
            self.settings.pinned.push(target);
            crate::config::set_pinned(self.settings.pinned.clone());
        }
    }

    pub(crate) fn unpin(&mut self, p: &std::path::Path) {
        self.settings.pinned.retain(|x| x != p);
        crate::config::set_pinned(self.settings.pinned.clone());
    }
}
