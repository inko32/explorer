//! Job queue and worker threads.
//!
//! Three lanes keep slow work from blocking fast work:
//! - the **query** worker: listings, stat, small single-item changes;
//! - the **task** worker: copy/move/delete/trash/extract/compress, one at
//!   a time, each with an [`OpId`] that can be cancelled;
//! - **search** and **folder size** each get a short-lived thread.
//!
//! Results come back as [`FsEvent`]s on one unbounded channel.

use super::archive::{self, Format};
use super::model::{AppInfo, ConflictPolicy, DriveInfo, Entry, FsError, Stat, Volume};
use super::naming::create_unique;
use super::ops::{self, Totals, Transfer};
use super::{Backend, VfsBackend};
use iced::futures::channel::mpsc;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// Id of a cancellable job (file operation, search, folder size).
pub type OpId = u64;

/// What a file operation does (for progress text and undo).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpKind {
    Copy,
    Move,
    Extract,
    Compress,
    Trash,
    Delete,
    Restore,
    Link,
}

#[derive(Debug)]
pub enum Job {
    // ---- query lane ----
    List(PathBuf),
    /// Listing for an address-bar dropdown (routes to the bar menu).
    BarList(PathBuf),
    Volumes,
    /// Label/kind/space of each drive root (one short thread per drive,
    /// so a stalled network or optical drive delays only its own tile).
    DriveInfo(Vec<PathBuf>),
    /// Create "New folder" (or the next free name) in the folder.
    Mkdir(PathBuf),
    /// Create an empty file named `name` (or the next free name).
    NewFile { parent: PathBuf, name: String },
    /// Rename/move each (from, to); `op` echoes back for undo bookkeeping.
    Rename { op: OpId, pairs: Vec<(PathBuf, PathBuf)> },
    /// Metadata for the properties dialog (`id` echoes back).
    Stat { id: OpId, paths: Vec<PathBuf> },
    SetAttrs {
        paths: Vec<PathBuf>,
        readonly: Option<bool>,
        hidden: Option<bool>,
        mode: Option<u32>,
        /// Set (true) or clear (false) all three execute bits.
        exec: Option<bool>,
    },
    Apps(PathBuf),
    OpenWith { app_id: String, paths: Vec<PathBuf>, make_default: bool },
    OpenDefault(Vec<PathBuf>),
    Print(Vec<PathBuf>),
    /// Recursive size of `paths` (own thread).
    DirSize { id: OpId, paths: Vec<PathBuf> },
    /// Name search below `root` (own thread).
    Search { id: OpId, root: PathBuf, query: String, recursive: bool },
    // ---- task lane ----
    Trash { op: OpId, paths: Vec<PathBuf> },
    Restore { op: OpId, paths: Vec<PathBuf> },
    DeletePermanent { op: OpId, paths: Vec<PathBuf> },
    Copy { op: OpId, sources: Vec<PathBuf>, dest_dir: PathBuf, cut: bool, policy: ConflictPolicy },
    /// Symlinks to `sources` inside `dest_dir`.
    Link { op: OpId, sources: Vec<PathBuf>, dest_dir: PathBuf },
    /// Extract a whole archive into `dest_dir/<archive name>`.
    Extract { op: OpId, archive: PathBuf, dest_dir: PathBuf },
    /// Pack `sources` into a new archive created in `dest_dir`.
    Compress { op: OpId, sources: Vec<PathBuf>, dest_dir: PathBuf, format: Format },
}

impl Job {
    fn lane(&self) -> Lane {
        match self {
            Job::Trash { .. }
            | Job::Restore { .. }
            | Job::DeletePermanent { .. }
            | Job::Copy { .. }
            | Job::Link { .. }
            | Job::Extract { .. }
            | Job::Compress { .. } => Lane::Task,
            _ => Lane::Query,
        }
    }
}

impl Job {
    /// Id and kind of a cancellable operation.
    fn operation(&self) -> Option<(OpId, OpKind)> {
        Some(match self {
            Job::Trash { op, .. } => (*op, OpKind::Trash),
            Job::Restore { op, .. } => (*op, OpKind::Restore),
            Job::DeletePermanent { op, .. } => (*op, OpKind::Delete),
            Job::Copy { op, cut, .. } => (*op, if *cut { OpKind::Move } else { OpKind::Copy }),
            Job::Link { op, .. } => (*op, OpKind::Link),
            Job::Extract { op, .. } => (*op, OpKind::Extract),
            Job::Compress { op, .. } => (*op, OpKind::Compress),
            _ => return None,
        })
    }
}

enum Lane {
    Query,
    Task,
}

#[derive(Debug, Clone)]
pub enum FsEvent {
    Listed { path: PathBuf, result: Result<Vec<Entry>, String> },
    BarListed { path: PathBuf, result: Result<Vec<Entry>, String> },
    Volumes(Vec<Volume>),
    DriveInfo(DriveInfo),
    /// A new folder/file; Ok carries its name.
    Created { parent: PathBuf, dir: bool, result: Result<String, String> },
    /// Ok pairs of a `Job::Rename`.
    Renamed { op: OpId, done: Vec<(PathBuf, PathBuf)>, result: Result<(), String> },
    Stat { id: OpId, items: Vec<(PathBuf, Result<Stat, String>)>, space: Option<(u64, u64)> },
    AttrsSet { result: Result<(), String> },
    Apps { path: PathBuf, apps: Vec<AppInfo> },
    Launched { result: Result<(), String> },
    DirSize { id: OpId, totals: Totals, done: bool },
    SearchBatch { id: OpId, entries: Vec<Entry>, done: bool },
    /// Copy/move with `ConflictPolicy::Ask` found existing names; nothing
    /// was done. The UI asks and resends with a policy.
    Conflict { op: OpId, sources: Vec<PathBuf>, dest_dir: PathBuf, cut: bool, names: Vec<String> },
    OpProgress { op: OpId, kind: OpKind, done_bytes: u64, total_bytes: u64, current: PathBuf },
    /// A task finished. `done` pairs (source, result) per top-level item
    /// that completed (for undo and selecting the results). Trash: items
    /// whose location has no trash are in `unsupported` (untouched).
    OpDone {
        op: OpId,
        kind: OpKind,
        result: Result<(), String>,
        done: Vec<(PathBuf, PathBuf)>,
        unsupported: Vec<PathBuf>,
    },
}

/// Cloneable handle to the workers.
#[derive(Clone)]
pub struct Scheduler {
    query_tx: std::sync::mpsc::Sender<Job>,
    task_tx: std::sync::mpsc::Sender<Job>,
    next_id: Arc<AtomicU64>,
    cancelled: Arc<Mutex<HashSet<OpId>>>,
}

impl Scheduler {
    pub fn send(&self, job: Job) {
        let tx = match job.lane() {
            Lane::Query => &self.query_tx,
            Lane::Task => &self.task_tx,
        };
        let _ = tx.send(job);
    }

    /// A fresh id for a cancellable job.
    pub fn next_id(&self) -> OpId {
        self.next_id.fetch_add(1, Ordering::Relaxed)
    }

    /// Stop job `id` (an operation stops after the current file; a
    /// queued one does nothing when it starts).
    pub fn cancel(&self, id: OpId) {
        if let Ok(mut c) = self.cancelled.lock() {
            c.insert(id);
        }
    }
}

pub type EventReceiver = mpsc::UnboundedReceiver<FsEvent>;
type EventSender = mpsc::UnboundedSender<FsEvent>;

/// Start the workers with the default backend.
pub fn spawn() -> std::io::Result<(Scheduler, EventReceiver)> {
    spawn_with(VfsBackend::new)
}

/// Start the workers; each thread builds its own backend with `make`.
pub fn spawn_with<B: Backend>(make: fn() -> B) -> std::io::Result<(Scheduler, EventReceiver)> {
    let (query_tx, query_rx) = std::sync::mpsc::channel::<Job>();
    let (task_tx, task_rx) = std::sync::mpsc::channel::<Job>();
    let (ev_tx, ev_rx) = mpsc::unbounded::<FsEvent>();
    let cancelled = Arc::new(Mutex::new(HashSet::new()));
    let ctx = Ctx { make, tx: ev_tx, cancelled: cancelled.clone() };
    {
        let ctx = ctx.clone();
        std::thread::Builder::new().name("explorer-fs".into()).spawn(move || ctx.run(query_rx))?;
    }
    std::thread::Builder::new().name("explorer-fs-ops".into()).spawn(move || ctx.run(task_rx))?;
    Ok((Scheduler { query_tx, task_tx, next_id: Arc::new(AtomicU64::new(1)), cancelled }, ev_rx))
}

/// Worker context shared by the threads.
struct Ctx<B: Backend> {
    make: fn() -> B,
    tx: EventSender,
    cancelled: Arc<Mutex<HashSet<OpId>>>,
}

impl<B: Backend> Clone for Ctx<B> {
    fn clone(&self) -> Self {
        Self { make: self.make, tx: self.tx.clone(), cancelled: self.cancelled.clone() }
    }
}

/// Join per-item errors into one message ("a: err (+N more)").
fn summarize(errors: &[String]) -> Result<(), String> {
    match errors {
        [] => Ok(()),
        [one] => Err(one.clone()),
        [first, rest @ ..] => Err(format!("{first} (+{} more)", rest.len())),
    }
}

impl<B: Backend> Ctx<B> {
    fn send(&self, ev: FsEvent) {
        let _ = self.tx.unbounded_send(ev);
    }

    fn is_cancelled(&self, id: OpId) -> bool {
        self.cancelled.lock().is_ok_and(|c| c.contains(&id))
    }

    fn forget(&self, id: OpId) {
        if let Ok(mut c) = self.cancelled.lock() {
            c.remove(&id);
        }
    }

    fn done(&self, op: OpId, kind: OpKind, errors: &[String], done: Vec<(PathBuf, PathBuf)>) {
        self.forget(op);
        self.send(FsEvent::OpDone { op, kind, result: summarize(errors), done, unsupported: Vec::new() });
    }

    fn run(self, jobs: std::sync::mpsc::Receiver<Job>) {
        let b = (self.make)();
        while let Ok(job) = jobs.recv() {
            // an operation cancelled while queued never starts
            if let Some((op, kind)) = job.operation().filter(|(op, _)| self.is_cancelled(*op)) {
                self.done(op, kind, &["Cancelled".into()], Vec::new());
                continue;
            }
            self.handle(&b, job);
        }
    }

    fn handle(&self, b: &B, job: Job) {
        match job {
            Job::List(path) => {
                let result = b.list(&path).map_err(|e| e.to_string());
                self.send(FsEvent::Listed { path, result });
            }
            Job::BarList(path) => {
                let result = b.list(&path).map_err(|e| e.to_string());
                self.send(FsEvent::BarListed { path, result });
            }
            Job::Volumes => self.send(FsEvent::Volumes(b.volumes())),
            Job::DriveInfo(mounts) => {
                for mount in mounts {
                    let ctx = self.clone();
                    let _ = std::thread::Builder::new().name("explorer-drive".into()).spawn(move || {
                        let b = (ctx.make)();
                        let space = b.space(&mount);
                        let (label, fs, kind) = super::drive_details(&mount);
                        let fs = fs.or_else(|| b.fs_type(&mount));
                        ctx.send(FsEvent::DriveInfo(DriveInfo { mount, label, fs, kind, space }));
                    });
                }
            }
            Job::Mkdir(parent) => {
                let result = create_unique(b, &parent, "New folder", true, |p| b.create_dir(p));
                self.send(FsEvent::Created { parent, dir: true, result });
            }
            Job::NewFile { parent, name } => {
                let result = create_unique(b, &parent, &name, false, |p| b.create_file(p));
                self.send(FsEvent::Created { parent, dir: false, result });
            }
            Job::Rename { op, pairs } => {
                let mut errors = Vec::new();
                let mut done = Vec::new();
                for (from, to) in pairs {
                    let r = if from != to && name_taken(b, &from, &to) {
                        Err(format!(
                            "\"{}\" already exists",
                            to.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
                        ))
                    } else {
                        b.rename(&from, &to).map_err(|e| e.to_string())
                    };
                    match r {
                        Ok(()) => done.push((from, to)),
                        Err(e) => errors.push(e),
                    }
                }
                self.send(FsEvent::Renamed { op, done, result: summarize(&errors) });
            }
            Job::Stat { id, paths } => {
                let space = paths.first().and_then(|p| b.space(p));
                let items = paths.into_iter().map(|p| {
                    let r = b.stat(&p).map_err(|e| e.to_string());
                    (p, r)
                });
                self.send(FsEvent::Stat { id, items: items.collect(), space });
            }
            Job::SetAttrs { paths, readonly, hidden, mode, exec } => {
                let mut errors = Vec::new();
                for p in &paths {
                    let set_exec = |on: bool| -> Result<(), FsError> {
                        let cur = b.stat(p)?.mode.unwrap_or(0o644);
                        b.set_mode(p, if on { cur | 0o111 } else { cur & !0o111 })
                    };
                    let r = readonly
                        .map_or(Ok(()), |v| b.set_readonly(p, v))
                        .and_then(|()| hidden.map_or(Ok(()), |v| b.set_hidden(p, v)))
                        .and_then(|()| mode.map_or(Ok(()), |m| b.set_mode(p, m)))
                        .and_then(|()| exec.map_or(Ok(()), set_exec));
                    if let Err(e) = r {
                        errors.push(format!("{}: {e}", p.display()));
                    }
                }
                self.send(FsEvent::AttrsSet { result: summarize(&errors) });
            }
            Job::Apps(path) => {
                let apps = b.apps_for(&path);
                self.send(FsEvent::Apps { path, apps });
            }
            Job::OpenWith { app_id, paths, make_default } => {
                let result = b.open_with(&app_id, &paths, make_default).map_err(|e| e.to_string());
                self.send(FsEvent::Launched { result });
            }
            Job::OpenDefault(paths) => {
                let result = b.open_default(&paths).map_err(|e| e.to_string());
                self.send(FsEvent::Launched { result });
            }
            Job::Print(paths) => self.send(FsEvent::Launched { result: print(&paths) }),
            Job::DirSize { id, paths } => {
                let ctx = self.clone();
                let _ = std::thread::Builder::new().name("explorer-size".into()).spawn(move || {
                    let b = (ctx.make)();
                    ops::dir_size(&b, &paths, &|| ctx.is_cancelled(id), &mut |totals, done| {
                        ctx.send(FsEvent::DirSize { id, totals, done });
                    });
                    ctx.forget(id);
                });
            }
            Job::Search { id, root, query, recursive } => {
                let ctx = self.clone();
                let _ = std::thread::Builder::new().name("explorer-search".into()).spawn(move || {
                    let b = (ctx.make)();
                    ops::search(&b, &root, &query, recursive, &|| ctx.is_cancelled(id), &mut |entries, done| {
                        ctx.send(FsEvent::SearchBatch { id, entries, done });
                    });
                    ctx.forget(id);
                });
            }
            Job::Trash { op, paths } => {
                let (mut errors, mut done, mut unsupported) = (Vec::new(), Vec::new(), Vec::new());
                for p in &paths {
                    if self.is_cancelled(op) {
                        errors.insert(0, "Cancelled".into());
                        break;
                    }
                    match b.trash(p) {
                        Ok(()) => done.push((p.clone(), p.clone())),
                        Err(e) if e.is_trash_unsupported() => unsupported.push(p.clone()),
                        Err(e) => errors.push(format!("{}: {e}", p.display())),
                    }
                }
                self.forget(op);
                self.send(FsEvent::OpDone { op, kind: OpKind::Trash, result: summarize(&errors), done, unsupported });
            }
            Job::Restore { op, paths } => {
                let mut errors = Vec::new();
                let mut done = Vec::new();
                for p in &paths {
                    if self.is_cancelled(op) {
                        errors.insert(0, "Cancelled".into());
                        break;
                    }
                    match b.restore_trashed(p) {
                        Ok(()) => done.push((p.clone(), p.clone())),
                        Err(e) => errors.push(e.to_string()),
                    }
                }
                self.done(op, OpKind::Restore, &errors, done);
            }
            Job::DeletePermanent { op, paths } => {
                let errors = ops::delete(b, &paths, &|| self.is_cancelled(op));
                self.done(op, OpKind::Delete, &errors, Vec::new());
            }
            Job::Copy { op, sources, dest_dir, cut, policy } => {
                let kind = if cut { OpKind::Move } else { OpKind::Copy };
                let tx = self.tx.clone();
                let r = ops::transfer(b, &sources, &dest_dir, cut, policy, &|| self.is_cancelled(op), &mut |d, t, cur| {
                    let _ = tx.unbounded_send(FsEvent::OpProgress {
                        op,
                        kind,
                        done_bytes: d,
                        total_bytes: t,
                        current: cur.to_path_buf(),
                    });
                });
                match r {
                    Transfer::Done { created, errors } => self.done(op, kind, &errors, created),
                    Transfer::Conflicts(names) => {
                        self.forget(op);
                        self.send(FsEvent::Conflict { op, sources, dest_dir, cut, names });
                    }
                }
            }
            Job::Link { op, sources, dest_dir } => {
                let mut errors = Vec::new();
                let mut done = Vec::new();
                for src in &sources {
                    if self.is_cancelled(op) {
                        errors.insert(0, "Cancelled".into());
                        break;
                    }
                    let Some(name) = src.file_name() else { continue };
                    let planned = dest_dir.join(name);
                    let dst = if b.exists(&planned) {
                        super::naming::auto_rename(b, &planned, false)
                    } else {
                        Some(planned)
                    };
                    let Some(dst) = dst else {
                        errors.push(format!("{}: no free name", src.display()));
                        continue;
                    };
                    match b.symlink(src, &dst) {
                        Ok(()) => done.push((src.clone(), dst)),
                        Err(e) => errors.push(format!("{}: {e}", src.display())),
                    }
                }
                self.done(op, OpKind::Link, &errors, done);
            }
            Job::Extract { op, archive, dest_dir } => {
                let stem = archive
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .map(|n| strip_archive_ext(&n))
                    .unwrap_or_else(|| "extracted".into());
                let r = create_unique(b, &dest_dir, &stem, true, |p| b.create_dir(p)).and_then(|name| {
                    let dst = dest_dir.join(&name);
                    archive::extract(&archive, "", &dst).map(|_| dst.clone()).map_err(|e| {
                        let _ = b.remove_tree(&dst);
                        e.to_string()
                    })
                });
                match r {
                    Ok(dst) => {
                        // a single top-level folder is lifted up one level
                        // ("a.zip" holding "a/" gives "a", not "a/a")
                        let dst = lift_single_child(b, &dst);
                        self.done(op, OpKind::Extract, &[], vec![(archive, dst)]);
                    }
                    Err(e) => self.done(op, OpKind::Extract, &[e], Vec::new()),
                }
            }
            Job::Compress { op, sources, dest_dir: parent, format } => {
                let Some(first) = sources.first() else { return };
                // one item names the archive: a folder by its full name
                // ("v1.2" stays "v1.2"), a file without its extension
                let base = match (sources.len(), b.is_dir(first)) {
                    (1, true) => first.file_name(),
                    (1, false) => first.file_stem(),
                    _ => None,
                }
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| "Archive".into());
                let name = format!("{base}.{}", format.extension());
                let dst = if b.exists(&parent.join(&name)) {
                    super::naming::auto_rename(b, &parent.join(&name), false)
                } else {
                    Some(parent.join(&name))
                };
                match dst {
                    None => self.done(op, OpKind::Compress, &["no free name".into()], Vec::new()),
                    Some(dst) => match archive::compress(format, &sources, &dst) {
                        Ok(()) => self.done(op, OpKind::Compress, &[], vec![(first.clone(), dst)]),
                        Err(e) => self.done(op, OpKind::Compress, &[e.to_string()], Vec::new()),
                    },
                }
            }
        }
    }
}

/// True if renaming `from` to `to` would replace another item. On a
/// case-insensitive file system "a.txt" -> "A.txt" finds `from` itself
/// under `to`; only an entry spelled exactly like `to` is a real clash.
fn name_taken(b: &impl Backend, from: &Path, to: &Path) -> bool {
    if !b.exists(to) {
        return false;
    }
    let (Some(dir), Some(name)) = (to.parent(), to.file_name()) else { return true };
    if from.parent() != Some(dir) {
        return true;
    }
    match b.list(dir) {
        Ok(entries) => entries.iter().any(|e| std::ffi::OsStr::new(&e.name) == name && e.path != from),
        Err(_) => true,
    }
}

/// "photos.tar.gz" -> "photos".
fn strip_archive_ext(name: &str) -> String {
    let lower = name.to_lowercase();
    for ext in [".tar.gz", ".tar.bz2", ".tar.xz", ".tar.zst"] {
        if lower.ends_with(ext) && name.len() > ext.len() {
            return name[..name.len() - ext.len()].to_string();
        }
    }
    match name.rfind('.') {
        Some(i) if i > 0 => name[..i].to_string(),
        _ => name.to_string(),
    }
}

/// If `dir` holds exactly one folder with the same name, move that
/// folder's content up and return `dir`; else `dir` unchanged.
fn lift_single_child(b: &impl Backend, dir: &Path) -> PathBuf {
    let Ok(children) = b.list(dir) else { return dir.to_path_buf() };
    let [only] = children.as_slice() else { return dir.to_path_buf() };
    if !only.is_dir() || Some(only.name.as_str()) != dir.file_name().and_then(|n| n.to_str()) {
        return dir.to_path_buf();
    }
    let Ok(inner) = b.list(&only.path) else { return dir.to_path_buf() };
    for e in inner {
        if b.rename_fast(&e.path, &dir.join(&e.name)).is_err() {
            return dir.to_path_buf();
        }
    }
    let _ = b.remove(&only.path);
    dir.to_path_buf()
}

/// Send files to the default printer.
fn print(paths: &[PathBuf]) -> Result<(), String> {
    #[cfg(windows)]
    for p in paths {
        let arg = format!("Start-Process -FilePath '{}' -Verb Print", p.display().to_string().replace('\'', "''"));
        std::process::Command::new("powershell")
            .args(["-NoProfile", "-Command", &arg])
            .spawn()
            .map_err(|e| e.to_string())?;
    }
    #[cfg(not(windows))]
    {
        let out = std::process::Command::new("lp").args(paths).output().map_err(|e| format!("lp: {e}"))?;
        if !out.status.success() {
            return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
        }
    }
    Ok(())
}
