//! Filesystem layer.
//!
//! The rest of the app only sees [`Backend`], [`Scheduler`] and the plain
//! data types in [`model`]. Paths are dispatched by [`VfsBackend`]:
//!
//! - ordinary paths → the platform backend (GIO on unix, std + Win32 on
//!   Windows);
//! - paths *inside* an archive (`a.zip/dir/file`) → [`archive`], read-only.
//!   The archive file itself is an ordinary file for every operation.
//!
//! All backend calls are synchronous and run on the worker threads of
//! [`scheduler`], never on the UI thread.

pub mod archive;
#[cfg(unix)]
mod gio_backend;
pub mod model;
mod naming;
mod ops;
mod scheduler;
#[cfg(not(unix))]
mod std_backend;

#[cfg(unix)]
pub(crate) use gio_backend::writable;
#[cfg(not(unix))]
pub(crate) use std_backend::writable;
pub use model::{
    is_image_name, AppInfo, ConflictPolicy, DriveInfo, DriveKind, Entry, EntryKind, FsError, Stat, StatKind, Volume,
    IMAGE_EXTS,
};
pub use ops::Totals;
pub use scheduler::{spawn, EventReceiver, FsEvent, Job, OpId, OpKind, Scheduler};

use std::path::{Path, PathBuf};

/// Label, file system name and kind of a drive root (This PC tiles).
#[cfg(not(unix))]
pub(crate) fn drive_details(root: &Path) -> (Option<String>, Option<String>, DriveKind) {
    std_backend::drive_details(root)
}

#[cfg(unix)]
pub(crate) fn drive_details(_root: &Path) -> (Option<String>, Option<String>, DriveKind) {
    (None, None, DriveKind::Unknown)
}

/// A filesystem implementation. Methods with a default body use std and
/// only need overriding where the platform does better.
pub trait Backend: Send + 'static {
    /// Immediate children of `path`.
    fn list(&self, path: &Path) -> Result<Vec<Entry>, FsError>;
    /// Mounted volumes for "This PC" (pseudo filesystems filtered out).
    fn volumes(&self) -> Vec<Volume>;
    fn create_dir(&self, path: &Path) -> Result<(), FsError>;
    /// Create an empty file; fails if `path` exists.
    fn create_file(&self, path: &Path) -> Result<(), FsError> {
        std::fs::OpenOptions::new().write(true).create_new(true).open(path)?;
        Ok(())
    }
    /// Rename or move; may fall back to copying across file systems.
    fn rename(&self, from: &Path, to: &Path) -> Result<(), FsError>;
    /// Rename on the same file system only (never copies); replaces an
    /// existing *file* at `to`.
    fn rename_fast(&self, from: &Path, to: &Path) -> Result<(), FsError> {
        std::fs::rename(from, to)?;
        Ok(())
    }
    /// Move to the trash. A location without trash returns
    /// [`FsError::trash_unsupported`] and leaves the item untouched.
    fn trash(&self, path: &Path) -> Result<(), FsError>;
    /// Move the most recently trashed item that came from `original`
    /// back to `original`.
    fn restore_trashed(&self, original: &Path) -> Result<(), FsError>;
    /// Remove a file, a symlink (never its target) or an empty folder.
    fn remove(&self, path: &Path) -> Result<(), FsError>;
    /// Remove anything, folders recursively; symlinks are not followed.
    fn remove_tree(&self, path: &Path) -> Result<(), FsError> {
        if self.stat(path)?.kind == StatKind::Dir {
            std::fs::remove_dir_all(path)?;
            Ok(())
        } else {
            self.remove(path)
        }
    }
    /// Copy one regular file; `progress` gets (bytes_done, bytes_total).
    fn copy_file(&self, src: &Path, dst: &Path, progress: &mut dyn FnMut(u64, u64)) -> Result<(), FsError>;
    /// Copy a symlink as a link (same target text).
    fn copy_link(&self, src: &Path, dst: &Path) -> Result<(), FsError> {
        let target = std::fs::read_link(src)?;
        #[cfg(unix)]
        std::os::unix::fs::symlink(target, dst)?;
        #[cfg(windows)]
        if std::fs::metadata(src).is_ok_and(|m| m.is_dir()) {
            std::os::windows::fs::symlink_dir(target, dst)?;
        } else {
            std::os::windows::fs::symlink_file(target, dst)?;
        }
        Ok(())
    }
    /// Create a symlink at `link` pointing to `target`.
    fn symlink(&self, target: &Path, link: &Path) -> Result<(), FsError> {
        #[cfg(unix)]
        std::os::unix::fs::symlink(target, link)?;
        #[cfg(windows)]
        if target.is_dir() {
            std::os::windows::fs::symlink_dir(target, link)?;
        } else {
            std::os::windows::fs::symlink_file(target, link)?;
        }
        Ok(())
    }
    /// Metadata without following a final symlink.
    fn stat(&self, path: &Path) -> Result<Stat, FsError>;
    /// True if `path` exists (a broken symlink exists).
    fn exists(&self, path: &Path) -> bool {
        self.stat(path).is_ok()
    }
    /// True if `path` can be browsed as a folder (archives included).
    fn is_dir(&self, path: &Path) -> bool;
    /// File system type of a mounted path.
    fn fs_type(&self, path: &Path) -> Option<String>;
    /// (free, total) bytes of the volume holding `path`.
    fn space(&self, path: &Path) -> Option<(u64, u64)>;
    fn set_readonly(&self, path: &Path, readonly: bool) -> Result<(), FsError> {
        let mut perm = std::fs::metadata(path)?.permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        perm.set_readonly(readonly);
        std::fs::set_permissions(path, perm)?;
        Ok(())
    }
    fn set_hidden(&self, path: &Path, hidden: bool) -> Result<(), FsError>;
    /// Set POSIX permission bits (unix only).
    fn set_mode(&self, path: &Path, mode: u32) -> Result<(), FsError>;
    /// Applications registered for the type of `path`, default first.
    fn apps_for(&self, path: &Path) -> Vec<AppInfo>;
    /// Open `paths` with an application from [`Backend::apps_for`]
    /// (Windows: the system "Open with" dialog, `app_id` ignored).
    fn open_with(&self, app_id: &str, paths: &[PathBuf], make_default: bool) -> Result<(), FsError>;
    /// Open `paths` with their default applications.
    fn open_default(&self, paths: &[PathBuf]) -> Result<(), FsError>;
}

#[cfg(unix)]
use gio_backend::GioBackend as PlatformBackend;
#[cfg(not(unix))]
use std_backend::StdBackend as PlatformBackend;

/// The platform backend plus read-only archive browsing.
pub struct VfsBackend {
    inner: PlatformBackend,
}

impl VfsBackend {
    pub fn new() -> Self {
        Self { inner: PlatformBackend::new() }
    }
}

fn readonly() -> FsError {
    FsError("archives are read-only".into())
}

/// True when `path` points *into* an archive (an inner entry).
pub fn inside_archive(path: &Path) -> bool {
    archive::resolve(path).is_some_and(|(_, inner)| !inner.is_empty())
}

/// Refuse writes inside archives.
macro_rules! writable_path {
    ($($p:expr),+) => {
        if $(inside_archive($p))||+ {
            return Err(readonly());
        }
    };
}

impl Backend for VfsBackend {
    fn list(&self, path: &Path) -> Result<Vec<Entry>, FsError> {
        match archive::resolve(path) {
            Some((archive, inner)) => archive::list(&archive, &inner),
            None => self.inner.list(path),
        }
    }

    fn volumes(&self) -> Vec<Volume> {
        self.inner.volumes()
    }

    fn create_dir(&self, path: &Path) -> Result<(), FsError> {
        writable_path!(path);
        self.inner.create_dir(path)
    }

    fn create_file(&self, path: &Path) -> Result<(), FsError> {
        writable_path!(path);
        self.inner.create_file(path)
    }

    fn rename(&self, from: &Path, to: &Path) -> Result<(), FsError> {
        writable_path!(from, to);
        self.inner.rename(from, to)
    }

    fn rename_fast(&self, from: &Path, to: &Path) -> Result<(), FsError> {
        writable_path!(from, to);
        self.inner.rename_fast(from, to)
    }

    fn trash(&self, path: &Path) -> Result<(), FsError> {
        writable_path!(path);
        self.inner.trash(path)
    }

    fn restore_trashed(&self, original: &Path) -> Result<(), FsError> {
        self.inner.restore_trashed(original)
    }

    fn remove(&self, path: &Path) -> Result<(), FsError> {
        writable_path!(path);
        self.inner.remove(path)
    }

    fn remove_tree(&self, path: &Path) -> Result<(), FsError> {
        writable_path!(path);
        self.inner.remove_tree(path)
    }

    fn copy_file(&self, src: &Path, dst: &Path, progress: &mut dyn FnMut(u64, u64)) -> Result<(), FsError> {
        // sources inside archives are extracted first (see ops::transfer)
        writable_path!(src, dst);
        self.inner.copy_file(src, dst, progress)
    }

    fn copy_link(&self, src: &Path, dst: &Path) -> Result<(), FsError> {
        writable_path!(src, dst);
        self.inner.copy_link(src, dst)
    }

    fn symlink(&self, target: &Path, link: &Path) -> Result<(), FsError> {
        writable_path!(link);
        self.inner.symlink(target, link)
    }

    fn stat(&self, path: &Path) -> Result<Stat, FsError> {
        let Some((archive, inner)) = archive::resolve(path).filter(|(_, i)| !i.is_empty()) else {
            return self.inner.stat(path);
        };
        let parent = inner.rsplit_once('/').map(|(p, _)| p).unwrap_or("");
        let name = inner.rsplit('/').next().unwrap_or(&inner);
        let e = archive::list(&archive, parent)?
            .into_iter()
            .find(|e| e.name == name)
            .ok_or_else(|| FsError(format!("{inner}: not found in {}", archive.display())))?;
        Ok(Stat {
            kind: if e.is_dir() { StatKind::Dir } else { StatKind::File },
            size: e.size,
            size_on_disk: None,
            modified: e.modified,
            created: None,
            accessed: None,
            readonly: true,
            hidden: e.is_hidden,
            mode: None,
            uid: None,
            gid: None,
            link_target: None,
            link_broken: false,
        })
    }

    fn is_dir(&self, path: &Path) -> bool {
        match archive::resolve(path) {
            Some((archive, inner)) => archive::is_dir(&archive, &inner),
            None => self.inner.is_dir(path),
        }
    }

    fn fs_type(&self, path: &Path) -> Option<String> {
        self.inner.fs_type(path)
    }

    fn space(&self, path: &Path) -> Option<(u64, u64)> {
        self.inner.space(path)
    }

    fn set_readonly(&self, path: &Path, readonly_: bool) -> Result<(), FsError> {
        writable_path!(path);
        self.inner.set_readonly(path, readonly_)
    }

    fn set_hidden(&self, path: &Path, hidden: bool) -> Result<(), FsError> {
        writable_path!(path);
        self.inner.set_hidden(path, hidden)
    }

    fn set_mode(&self, path: &Path, mode: u32) -> Result<(), FsError> {
        writable_path!(path);
        self.inner.set_mode(path, mode)
    }

    fn apps_for(&self, path: &Path) -> Vec<AppInfo> {
        self.inner.apps_for(path)
    }

    fn open_with(&self, app_id: &str, paths: &[PathBuf], make_default: bool) -> Result<(), FsError> {
        if paths.iter().any(|p| inside_archive(p)) {
            return Err(FsError("extract the file before opening it".into()));
        }
        self.inner.open_with(app_id, paths, make_default)
    }

    fn open_default(&self, paths: &[PathBuf]) -> Result<(), FsError> {
        if paths.iter().any(|p| inside_archive(p)) {
            return Err(FsError("extract the file before opening it".into()));
        }
        self.inner.open_default(paths)
    }
}
