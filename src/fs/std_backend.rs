//! std::fs backend (non-unix, i.e. Windows native or under Wine). Shell
//! features (Recycle Bin, "Open with", attributes) go through the Win32
//! API; everything else is plain std.

use super::model::{stat_from_std, AppInfo, Stat};
use super::{Backend, Entry, EntryKind, FsError, Volume};
use std::path::{Path, PathBuf};

pub struct StdBackend;

impl StdBackend {
    pub fn new() -> Self {
        Self
    }
}

/// Extensions Windows launches directly (the "Run" drag target).
fn is_executable_name(name: &str, kind: EntryKind) -> bool {
    kind == EntryKind::File
        && name
            .rsplit_once('.')
            .is_some_and(|(_, ext)| matches!(ext.to_ascii_lowercase().as_str(), "exe" | "bat" | "cmd" | "com" | "ps1"))
}

impl Backend for StdBackend {
    fn list(&self, path: &Path) -> Result<Vec<Entry>, FsError> {
        let mut out = Vec::new();
        for entry in std::fs::read_dir(path)? {
            let Ok(entry) = entry else { continue };
            let name = entry.file_name().to_string_lossy().into_owned();
            let is_symlink = entry.file_type().is_ok_and(|t| t.is_symlink());
            // kind follows links; a broken link still lists (as Other)
            let meta = std::fs::metadata(entry.path());
            let (kind, size, modified) = meta
                .as_ref()
                .map(|m| {
                    let kind = if m.is_dir() {
                        EntryKind::Dir
                    } else if m.is_file() {
                        EntryKind::File
                    } else {
                        EntryKind::Other
                    };
                    (kind, m.len(), m.modified().ok().and_then(super::model::unix_secs))
                })
                .unwrap_or((EntryKind::Other, 0, None));
            out.push(Entry {
                path: entry.path(),
                is_executable: is_executable_name(&name, kind),
                is_hidden: name.starts_with('.') || meta.as_ref().is_ok_and(is_hidden_attr),
                is_symlink,
                symlink_target: is_symlink
                    .then(|| std::fs::read_link(entry.path()).ok())
                    .flatten()
                    .map(|p| p.to_string_lossy().into_owned()),
                name,
                kind,
                size,
                modified,
            });
        }
        Ok(out)
    }

    fn volumes(&self) -> Vec<Volume> {
        // the drive bitmask: no drive is touched, so empty card readers
        // and disconnected network drives cannot stall
        let mask = win::logical_drives();
        ('A'..='Z')
            .enumerate()
            .filter(|(i, _)| mask & (1u32 << i) != 0)
            .map(|(_, letter)| Volume {
                name: format!("{letter}:"),
                mount: PathBuf::from(format!("{letter}:\\")),
                fs_type: None,
            })
            .collect()
    }

    fn create_dir(&self, path: &Path) -> Result<(), FsError> {
        std::fs::create_dir(path)?;
        Ok(())
    }

    fn rename(&self, from: &Path, to: &Path) -> Result<(), FsError> {
        std::fs::rename(from, to)?;
        Ok(())
    }

    fn trash(&self, path: &Path) -> Result<(), FsError> {
        win::recycle(path)
    }

    fn restore_trashed(&self, original: &Path) -> Result<(), FsError> {
        Err(FsError(format!(
            "restoring {} from the Recycle Bin is not supported on this platform",
            original.display()
        )))
    }

    fn remove(&self, path: &Path) -> Result<(), FsError> {
        // files, links (file or folder links) and empty folders
        let meta = std::fs::symlink_metadata(path)?;
        if meta.is_dir() {
            std::fs::remove_dir(path)?;
        } else if meta.file_type().is_symlink() && std::fs::metadata(path).is_ok_and(|m| m.is_dir()) {
            std::fs::remove_dir(path).or_else(|_| std::fs::remove_file(path))?;
        } else {
            std::fs::remove_file(path)?;
        }
        Ok(())
    }

    fn copy_file(&self, src: &Path, dst: &Path, progress: &mut dyn FnMut(u64, u64)) -> Result<(), FsError> {
        let src_meta = std::fs::metadata(src)?;
        let total = src_meta.len();
        // chunked so progress reports real movement
        let mut reader = std::fs::File::open(src)?;
        let mut writer = std::fs::File::create(dst)?;
        let mut done = 0u64;
        let mut buf = vec![0u8; 1024 * 1024];
        loop {
            let n = std::io::Read::read(&mut reader, &mut buf)?;
            if n == 0 {
                break;
            }
            std::io::Write::write_all(&mut writer, &buf[..n])?;
            done += n as u64;
            progress(done, total);
        }
        if let Ok(t) = src_meta.modified() {
            let _ = writer.set_modified(t);
        }
        drop(writer);
        let _ = std::fs::set_permissions(dst, src_meta.permissions());
        Ok(())
    }

    fn stat(&self, path: &Path) -> Result<Stat, FsError> {
        Ok(stat_from_std(path, &std::fs::symlink_metadata(path)?))
    }

    fn is_dir(&self, path: &Path) -> bool {
        path.is_dir()
    }

    fn fs_type(&self, _path: &Path) -> Option<String> {
        None
    }

    fn space(&self, path: &Path) -> Option<(u64, u64)> {
        win::disk_space(path)
    }

    fn set_hidden(&self, path: &Path, hidden: bool) -> Result<(), FsError> {
        win::set_attribute(path, 0x2, hidden)
    }

    fn set_mode(&self, _path: &Path, _mode: u32) -> Result<(), FsError> {
        Err(FsError("permission bits are not supported on this platform".into()))
    }

    fn apps_for(&self, _path: &Path) -> Vec<AppInfo> {
        // the shell's own chooser is used instead (see open_with)
        Vec::new()
    }

    fn open_with(&self, _app_id: &str, paths: &[PathBuf], _make_default: bool) -> Result<(), FsError> {
        // the system "Open with" dialog takes one file; the chosen app
        // is then the default for that type and opens the rest
        let Some((first, rest)) = paths.split_first() else { return Ok(()) };
        std::process::Command::new("rundll32.exe").arg("shell32.dll,OpenAs_RunDLL").arg(first).spawn()?;
        if !rest.is_empty() {
            return Err(FsError("Open with applies to the first file only".into()));
        }
        Ok(())
    }

    fn open_default(&self, paths: &[PathBuf]) -> Result<(), FsError> {
        // explorer.exe takes the path as one argument; `cmd /C start`
        // would parse "&", "|" etc. in file names as commands
        for p in paths {
            std::process::Command::new("explorer.exe").arg(p).spawn()?;
        }
        Ok(())
    }
}

#[cfg(windows)]
fn is_hidden_attr(m: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    m.file_attributes() & (0x2 | 0x4) != 0 // HIDDEN | SYSTEM
}

#[cfg(not(windows))]
fn is_hidden_attr(_m: &std::fs::Metadata) -> bool {
    false
}

/// Windows can't cheaply tell whether a folder is writable (ACLs); the
/// read-only attribute is checked and real errors surface when the
/// operation runs. Called on drag target enter.
pub(crate) fn writable(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.is_dir() || !m.permissions().readonly())
}

/// Label, file system name and kind of a drive root.
pub(crate) fn drive_details(root: &Path) -> (Option<String>, Option<String>, super::DriveKind) {
    win::drive_details(root)
}

#[cfg(windows)]
mod win {
    use super::FsError;
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;

    fn wide(p: &Path) -> Vec<u16> {
        p.as_os_str().encode_wide().chain(std::iter::once(0)).collect()
    }

    pub fn logical_drives() -> u32 {
        // SAFETY: no arguments; returns a bitmask
        unsafe { windows_sys::Win32::Storage::FileSystem::GetLogicalDrives() }
    }

    /// Move to the Recycle Bin (SHFileOperationW + FOF_ALLOWUNDO). A
    /// location without a Recycle Bin is reported as unsupported.
    pub fn recycle(path: &Path) -> Result<(), FsError> {
        use windows_sys::Win32::UI::Shell::*;
        // pFrom is a double-NUL-terminated list
        let mut from = wide(path);
        from.push(0);
        let mut op: SHFILEOPSTRUCTW = unsafe { std::mem::zeroed() };
        op.wFunc = FO_DELETE;
        op.pFrom = from.as_ptr();
        op.fFlags = (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_SILENT | FOF_WANTNUKEWARNING) as u16;
        // SAFETY: `op` and `from` outlive the call
        let rc = unsafe { SHFileOperationW(&mut op) };
        if rc != 0 {
            return Err(FsError(format!("{}: delete failed (shell error {rc:#x})", path.display())));
        }
        if op.fAnyOperationsAborted != 0 {
            // FOF_WANTNUKEWARNING: the shell would have deleted
            // permanently and the (suppressed) prompt aborted it
            return Err(FsError::trash_unsupported());
        }
        Ok(())
    }

    pub fn disk_space(path: &Path) -> Option<(u64, u64)> {
        use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
        let w = wide(path);
        let (mut free, mut total) = (0u64, 0u64);
        // SAFETY: valid NUL-terminated path and out pointers
        let ok = unsafe { GetDiskFreeSpaceExW(w.as_ptr(), &mut free, &mut total, std::ptr::null_mut()) };
        (ok != 0).then_some((free, total))
    }

    pub fn drive_details(root: &Path) -> (Option<String>, Option<String>, crate::fs::DriveKind) {
        use crate::fs::DriveKind;
        use windows_sys::Win32::Storage::FileSystem::{GetDriveTypeW, GetVolumeInformationW};
        let w = wide(root);
        // SAFETY: valid NUL-terminated root path ("C:\\")
        let kind = match unsafe { GetDriveTypeW(w.as_ptr()) } {
            2 => DriveKind::Removable,
            3 => DriveKind::Fixed,
            4 => DriveKind::Network,
            5 => DriveKind::Optical,
            6 => DriveKind::Ram,
            _ => DriveKind::Unknown,
        };
        let mut name = [0u16; 261];
        let mut fs = [0u16; 261];
        // SAFETY: both buffers outlive the call; sizes are in u16 units
        let ok = unsafe {
            GetVolumeInformationW(
                w.as_ptr(),
                name.as_mut_ptr(),
                name.len() as u32,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                fs.as_mut_ptr(),
                fs.len() as u32,
            )
        };
        if ok == 0 {
            return (None, None, kind);
        }
        let s = |b: &[u16]| {
            let n = b.iter().position(|&c| c == 0).unwrap_or(b.len());
            let v = String::from_utf16_lossy(&b[..n]);
            (!v.is_empty()).then_some(v)
        };
        (s(&name), s(&fs), kind)
    }

    pub fn set_attribute(path: &Path, bit: u32, on: bool) -> Result<(), FsError> {
        use windows_sys::Win32::Storage::FileSystem::{GetFileAttributesW, SetFileAttributesW, INVALID_FILE_ATTRIBUTES};
        let w = wide(path);
        // SAFETY: valid NUL-terminated path
        let cur = unsafe { GetFileAttributesW(w.as_ptr()) };
        if cur == INVALID_FILE_ATTRIBUTES {
            return Err(std::io::Error::last_os_error().into());
        }
        let new = if on { cur | bit } else { cur & !bit };
        // SAFETY: as above
        if unsafe { SetFileAttributesW(w.as_ptr(), new) } == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        Ok(())
    }
}

/// Non-Windows build of the std backend (only used in tests).
#[cfg(not(windows))]
mod win {
    use super::FsError;
    use std::path::Path;

    pub fn logical_drives() -> u32 {
        0
    }
    pub fn recycle(_: &Path) -> Result<(), FsError> {
        Err(FsError::trash_unsupported())
    }
    pub fn disk_space(_: &Path) -> Option<(u64, u64)> {
        None
    }
    pub fn drive_details(_: &Path) -> (Option<String>, Option<String>, crate::fs::DriveKind) {
        (None, None, crate::fs::DriveKind::Unknown)
    }
    pub fn set_attribute(_: &Path, _: u32, _: bool) -> Result<(), FsError> {
        Err(FsError("not supported".into()))
    }
}
