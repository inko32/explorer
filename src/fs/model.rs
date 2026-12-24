//! Plain-data filesystem model. No GIO types leak past this file.

use std::fmt;
use std::path::PathBuf;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum EntryKind {
    Dir,
    File,
    Other,
}

#[derive(Clone, Debug)]
#[allow(dead_code)]
pub struct Entry {
    pub name: String,
    pub path: PathBuf,
    pub kind: EntryKind,
    pub size: u64,
    /// Last modification time as unix seconds (None if unknown).
    pub modified: Option<i64>,
    pub is_hidden: bool,
    pub is_symlink: bool,
    /// Executable permission (regular files only) — the drag target
    /// offers "Run with" for these.
    pub is_executable: bool,
    /// Symlink target as display text (when cheaply known).
    pub symlink_target: Option<String>,
}

impl Entry {
    pub fn is_dir(&self) -> bool {
        self.kind == EntryKind::Dir
    }
}

#[derive(Clone, Debug)]
#[allow(dead_code)]
pub struct Volume {
    pub name: String,
    pub mount: PathBuf,
    pub fs_type: Option<String>,
}

/// Drive type shown in the This PC overview.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DriveKind {
    Fixed,
    Removable,
    Network,
    Optical,
    Ram,
    Unknown,
}

/// One drive tile of the This PC overview (`Job::DriveInfo`).
#[derive(Debug, Clone)]
pub struct DriveInfo {
    pub mount: PathBuf,
    /// Volume label ("Data"); None when empty or unreadable.
    pub label: Option<String>,
    /// File system name ("NTFS").
    pub fs: Option<String>,
    pub kind: DriveKind,
    /// (free, total) bytes; None when not ready (empty card reader,
    /// no disc, disconnected network drive).
    pub space: Option<(u64, u64)>,
}

/// Image file extensions (lowercase), recognized app-wide: the ribbon
/// picture-tools context and the preview pane. `svg` counts as an image
/// for the context; the preview pane can't rasterize it (see pane.rs).
pub const IMAGE_EXTS: &[&str] = &["bmp", "gif", "jpeg", "jpg", "png", "svg", "webp"];

/// True when `name` has an image extension.
pub fn is_image_name(name: &str) -> bool {
    name.rsplit_once('.')
        .map(|(_, ext)| IMAGE_EXTS.contains(&ext.to_lowercase().as_str()))
        .unwrap_or(false)
}

#[derive(Debug)]
pub struct FsError(pub String);

/// Message of the "this location has no trash" error. The worker keeps
/// such items aside (not deleted) and the UI offers a permanent delete.
pub const TRASH_UNSUPPORTED: &str = "this location does not support the trash";

impl FsError {
    pub fn trash_unsupported() -> Self {
        FsError(TRASH_UNSUPPORTED.into())
    }

    pub fn is_trash_unsupported(&self) -> bool {
        self.0 == TRASH_UNSUPPORTED
    }
}

impl fmt::Display for FsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl From<std::io::Error> for FsError {
    fn from(e: std::io::Error) -> Self {
        FsError(e.to_string())
    }
}

#[cfg(unix)]
impl From<glib::Error> for FsError {
    fn from(e: glib::Error) -> Self {
        FsError(e.message().to_string())
    }
}

/// What a path is, without following a final symlink.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum StatKind {
    Dir,
    File,
    Link,
    Other,
}

/// Metadata for the properties dialog and the copy planner.
#[derive(Clone, Debug)]
pub struct Stat {
    pub kind: StatKind,
    pub size: u64,
    /// Allocated size on disk (None when unknown).
    pub size_on_disk: Option<u64>,
    pub modified: Option<i64>,
    pub created: Option<i64>,
    pub accessed: Option<i64>,
    pub readonly: bool,
    pub hidden: bool,
    /// POSIX permission bits (unix only).
    pub mode: Option<u32>,
    pub uid: Option<u32>,
    pub gid: Option<u32>,
    pub link_target: Option<PathBuf>,
    /// The link target does not exist.
    pub link_broken: bool,
}

/// An application that can open a file type.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppInfo {
    /// Backend-specific id (desktop file id on unix).
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

/// What to do when a copy/move target name already exists.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ConflictPolicy {
    /// Stop before touching anything and report the conflicts
    /// (`FsEvent::Conflict`); the UI asks and resends the job.
    Ask,
    /// Overwrite files; merge folders.
    Replace,
    /// Keep the existing files; merge folders.
    Skip,
    /// Copy under a free name ("name (2)").
    KeepBoth,
}

/// Unix seconds of a `SystemTime` (None before the epoch).
pub fn unix_secs(t: std::time::SystemTime) -> Option<i64> {
    t.duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_secs() as i64)
}

/// [`Stat`] from std metadata (`meta` from `symlink_metadata`).
pub fn stat_from_std(path: &std::path::Path, meta: &std::fs::Metadata) -> Stat {
    let ft = meta.file_type();
    let kind = if ft.is_symlink() {
        StatKind::Link
    } else if ft.is_dir() {
        StatKind::Dir
    } else if ft.is_file() {
        StatKind::File
    } else {
        StatKind::Other
    };
    let link_target = ft.is_symlink().then(|| std::fs::read_link(path).ok()).flatten();
    let link_broken = ft.is_symlink() && std::fs::metadata(path).is_err();
    #[cfg(unix)]
    let (mode, uid, gid, size_on_disk) = {
        use std::os::unix::fs::MetadataExt;
        (Some(meta.mode() & 0o7777), Some(meta.uid()), Some(meta.gid()), Some(meta.blocks() * 512))
    };
    #[cfg(not(unix))]
    let (mode, uid, gid, size_on_disk) = (None, None, None, None);
    #[cfg(windows)]
    let hidden = {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes() & 0x2 != 0
    };
    #[cfg(not(windows))]
    let hidden = path
        .file_name()
        .is_some_and(|n| n.to_string_lossy().starts_with('.'));
    Stat {
        kind,
        size: meta.len(),
        size_on_disk,
        modified: meta.modified().ok().and_then(unix_secs),
        created: meta.created().ok().and_then(unix_secs),
        accessed: meta.accessed().ok().and_then(unix_secs),
        readonly: meta.permissions().readonly(),
        hidden,
        mode,
        uid,
        gid,
        link_target,
        link_broken,
    }
}
