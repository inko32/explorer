//! GIO backend (unix). Runs synchronously on the fs worker threads.

use super::model::{stat_from_std, AppInfo, Stat};
use super::{Backend, Entry, EntryKind, FsError, Volume};
use gio::prelude::*;
use std::path::{Path, PathBuf};

const ATTRIBUTES: &str = "standard::name,standard::type,standard::size,standard::is-hidden,standard::is-symlink,standard::symlink-target,access::can-execute,time::modified";

pub struct GioBackend;

impl GioBackend {
    pub fn new() -> Self {
        Self
    }
}

fn no_cancel() -> Option<&'static gio::Cancellable> {
    None
}

impl Backend for GioBackend {
    fn list(&self, path: &Path) -> Result<Vec<Entry>, FsError> {
        let file = gio::File::for_path(path);
        let enumerator = file.enumerate_children(ATTRIBUTES, gio::FileQueryInfoFlags::NONE, no_cancel())?;
        let hidden_list = read_dot_hidden(path);
        let mut out = Vec::new();
        for info in enumerator.into_iter().flatten() {
            let name = info.name().to_string_lossy().into_owned();
            let child = file.child(info.name());
            let path = child.path().unwrap_or_else(|| path.join(&name));
            let kind = match info.file_type() {
                gio::FileType::Directory => EntryKind::Dir,
                gio::FileType::Regular => EntryKind::File,
                _ => EntryKind::Other,
            };
            // GIO reports no time for some symlinks: fall back to std
            let modified = Some(super::model::unix_secs(info.modification_time()))
                .flatten()
                .or_else(|| std::fs::metadata(&path).ok().and_then(|m| m.modified().ok()).and_then(super::model::unix_secs));
            let is_symlink = info.is_symlink();
            out.push(Entry {
                is_hidden: info.is_hidden() || name.starts_with('.') || hidden_list.contains(&name),
                is_executable: kind == EntryKind::File && info.boolean("access::can-execute"),
                symlink_target: info.symlink_target().map(|t| t.to_string_lossy().into_owned()).filter(|_| is_symlink),
                size: info.size().max(0) as u64,
                name,
                path,
                kind,
                modified,
                is_symlink,
            });
        }
        Ok(out)
    }

    fn volumes(&self) -> Vec<Volume> {
        let monitor = gio::VolumeMonitor::get();
        let mut out: Vec<Volume> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for mount in monitor.mounts() {
            if mount.is_shadowed() {
                continue;
            }
            let Some(path) = mount.root().path() else { continue };
            if !seen.insert(path.clone()) {
                continue;
            }
            let fs_type = self.fs_type(&path);
            if fs_type.as_deref().is_some_and(is_pseudo_fs) {
                continue;
            }
            out.push(Volume { name: mount.name().to_string(), mount: path, fs_type });
        }
        out.sort_by(|a, b| a.mount.cmp(&b.mount));
        out
    }

    fn create_dir(&self, path: &Path) -> Result<(), FsError> {
        gio::File::for_path(path).make_directory(no_cancel())?;
        Ok(())
    }

    fn rename(&self, from: &Path, to: &Path) -> Result<(), FsError> {
        gio::File::for_path(from).move_(
            &gio::File::for_path(to),
            gio::FileCopyFlags::NOFOLLOW_SYMLINKS,
            no_cancel(),
            None::<&mut dyn FnMut(i64, i64)>,
        )?;
        Ok(())
    }

    fn trash(&self, path: &Path) -> Result<(), FsError> {
        match gio::File::for_path(path).trash(no_cancel()) {
            Ok(()) => Ok(()),
            // no trash here (USB stick, network share): the caller asks
            // before deleting permanently
            Err(e) if e.kind::<gio::IOErrorEnum>() == Some(gio::IOErrorEnum::NotSupported) => {
                Err(FsError::trash_unsupported())
            }
            Err(e) => Err(e.into()),
        }
    }

    fn restore_trashed(&self, original: &Path) -> Result<(), FsError> {
        let trash = gio::File::for_uri("trash:///");
        let en = trash.enumerate_children(
            "standard::name,trash::orig-path,trash::deletion-date",
            gio::FileQueryInfoFlags::NONE,
            no_cancel(),
        )?;
        // the newest trashed item with this original path
        let mut best: Option<(i64, gio::File)> = None;
        for info in en.into_iter().flatten() {
            let orig = info.attribute_byte_string("trash::orig-path").map(PathBuf::from);
            if orig.as_deref() != Some(original) {
                continue;
            }
            let when = info.deletion_date().map(|d| d.to_unix()).unwrap_or(0);
            if best.as_ref().is_none_or(|(t, _)| when > *t) {
                best = Some((when, trash.child(info.name())));
            }
        }
        let (_, item) = best.ok_or_else(|| FsError(format!("{} is not in the trash", original.display())))?;
        if std::fs::symlink_metadata(original).is_ok() {
            return Err(FsError(format!("{} already exists", original.display())));
        }
        item.move_(
            &gio::File::for_path(original),
            gio::FileCopyFlags::NOFOLLOW_SYMLINKS,
            no_cancel(),
            None::<&mut dyn FnMut(i64, i64)>,
        )?;
        Ok(())
    }

    fn remove(&self, path: &Path) -> Result<(), FsError> {
        // removes files, symlinks (not their targets) and empty folders
        gio::File::for_path(path).delete(no_cancel())?;
        Ok(())
    }

    fn copy_file(&self, src: &Path, dst: &Path, progress: &mut dyn FnMut(u64, u64)) -> Result<(), FsError> {
        let total = std::fs::metadata(src).map(|m| m.len()).unwrap_or(0);
        gio::File::for_path(src).copy(
            &gio::File::for_path(dst),
            gio::FileCopyFlags::NOFOLLOW_SYMLINKS | gio::FileCopyFlags::ALL_METADATA,
            no_cancel(),
            Some(&mut |done: i64, _total: i64| progress(done.max(0) as u64, total)),
        )?;
        Ok(())
    }

    fn stat(&self, path: &Path) -> Result<Stat, FsError> {
        let meta = std::fs::symlink_metadata(path)?;
        let mut st = stat_from_std(path, &meta);
        st.hidden = st.hidden || path.file_name().is_some_and(|n| {
            path.parent().is_some_and(|p| read_dot_hidden(p).contains(&n.to_string_lossy().into_owned()))
        });
        Ok(st)
    }

    fn is_dir(&self, path: &Path) -> bool {
        gio::File::for_path(path).query_file_type(gio::FileQueryInfoFlags::NONE, no_cancel())
            == gio::FileType::Directory
    }

    fn fs_type(&self, path: &Path) -> Option<String> {
        gio::File::for_path(path)
            .query_filesystem_info("filesystem::type", no_cancel())
            .ok()
            .and_then(|fi| fi.attribute_string("filesystem::type").map(|s| s.to_string()))
    }

    fn space(&self, path: &Path) -> Option<(u64, u64)> {
        let fi = gio::File::for_path(path)
            .query_filesystem_info("filesystem::free,filesystem::size", no_cancel())
            .ok()?;
        Some((fi.attribute_uint64("filesystem::free"), fi.attribute_uint64("filesystem::size")))
    }

    fn set_hidden(&self, path: &Path, hidden: bool) -> Result<(), FsError> {
        // GNOME/KDE read a `.hidden` file listing names of the folder
        let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else {
            return Err(FsError("no parent folder".into()));
        };
        let name = name.to_string_lossy().into_owned();
        if name.starts_with('.') && !hidden {
            return Err(FsError("names starting with '.' are always hidden".into()));
        }
        let mut list = read_dot_hidden(dir);
        list.retain(|n| n != &name);
        if hidden {
            list.push(name);
        }
        let file = dir.join(".hidden");
        if list.is_empty() {
            let _ = std::fs::remove_file(&file);
            return Ok(());
        }
        std::fs::write(&file, list.join("\n") + "\n")?;
        Ok(())
    }

    fn set_mode(&self, path: &Path, mode: u32) -> Result<(), FsError> {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))?;
        Ok(())
    }

    fn apps_for(&self, path: &Path) -> Vec<AppInfo> {
        let ctype = content_type(path);
        let default = gio::AppInfo::default_for_type(&ctype, false).map(|a| a.id().map(|s| s.to_string()));
        let default = default.flatten();
        let mut apps: Vec<AppInfo> = gio::AppInfo::all_for_type(&ctype)
            .into_iter()
            .filter_map(|a| {
                let id = a.id()?.to_string();
                Some(AppInfo { is_default: default.as_deref() == Some(id.as_str()), name: a.display_name().to_string(), id })
            })
            .collect();
        apps.sort_by(|a, b| b.is_default.cmp(&a.is_default).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
        apps.dedup_by(|a, b| a.id == b.id);
        apps
    }

    fn open_with(&self, app_id: &str, paths: &[PathBuf], make_default: bool) -> Result<(), FsError> {
        let first = paths.first().ok_or_else(|| FsError("nothing to open".into()))?;
        let ctype = content_type(first);
        let app = gio::AppInfo::all()
            .into_iter()
            .find(|a| a.id().as_deref() == Some(app_id))
            .ok_or_else(|| FsError(format!("application {app_id} not found")))?;
        if make_default {
            app.set_as_default_for_type(&ctype)?;
        }
        let files: Vec<gio::File> = paths.iter().map(gio::File::for_path).collect();
        app.launch(&files, None::<&gio::AppLaunchContext>)?;
        Ok(())
    }

    fn open_default(&self, paths: &[PathBuf]) -> Result<(), FsError> {
        for p in paths {
            let uri = gio::File::for_path(p).uri();
            gio::AppInfo::launch_default_for_uri(&uri, None::<&gio::AppLaunchContext>)?;
        }
        Ok(())
    }
}

/// Names listed in `dir/.hidden` (GNOME/KDE convention).
fn read_dot_hidden(dir: &Path) -> Vec<String> {
    std::fs::read_to_string(dir.join(".hidden"))
        .map(|t| t.lines().map(str::trim).filter(|l| !l.is_empty()).map(String::from).collect())
        .unwrap_or_default()
}

fn content_type(path: &Path) -> glib::GString {
    gio::content_type_guess(Some(path), None::<&[u8]>).0
}

fn is_pseudo_fs(fs: &str) -> bool {
    matches!(
        fs,
        "proc" | "sysfs" | "devpts" | "devtmpfs" | "tmpfs" | "cgroup" | "cgroup2" | "pstore"
            | "securityfs" | "debugfs" | "tracefs" | "configfs" | "fusectl" | "mqueue"
            | "hugetlbfs" | "ramfs" | "overlay" | "autofs" | "binfmt_misc" | "bpf" | "efivarfs"
            | "nfsd" | "nsfs" | "selinuxfs" | "squashfs"
    )
}

/// Whether the current user can write to `path` (GIO `access::can-write`;
/// a failed query counts as not writable). Called on drag target enter.
pub(crate) fn writable(path: &Path) -> bool {
    gio::File::for_path(path)
        .query_info("access::can-write", gio::FileQueryInfoFlags::NONE, no_cancel())
        .map(|i| i.boolean("access::can-write"))
        .unwrap_or(false)
}
