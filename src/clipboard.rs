//! File lists on the system clipboard, so copy/paste works with other
//! file managers.
//!
//! - Wayland / X11: `x-special/gnome-copied-files` ("copy"/"cut" + file
//!   URIs; understood by GNOME, KDE, Xfce) through `wl-copy`/`wl-paste`
//!   or `xclip`. Without those tools only the internal clipboard works.
//! - Windows: `CF_HDROP` plus the "Preferred DropEffect" format.
//!
//! All functions are best effort: failures leave the internal clipboard
//! as the only source.

use std::path::PathBuf;

/// Put `paths` on the system clipboard (`cut` marks a move).
pub fn write_files(paths: &[PathBuf], cut: bool) {
    imp::write(paths, cut);
}

/// Files on the system clipboard and whether they were cut.
pub fn read_files() -> Option<(Vec<PathBuf>, bool)> {
    imp::read()
}

/// Clear a consumed cut from the system clipboard.
pub fn clear_files() {
    imp::clear();
}

#[cfg(unix)]
mod imp {
    use std::io::Write as _;
    use std::path::PathBuf;
    use std::process::{Command, Stdio};

    const MIME: &str = "x-special/gnome-copied-files";

    fn wayland() -> bool {
        std::env::var_os("WAYLAND_DISPLAY").is_some()
    }

    fn uri(p: &std::path::Path) -> String {
        let mut s = String::from("file://");
        for b in p.to_string_lossy().bytes() {
            match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' => s.push(b as char),
                _ => s.push_str(&format!("%{b:02X}")),
            }
        }
        s
    }

    fn unuri(u: &str) -> Option<PathBuf> {
        let rest = u.strip_prefix("file://")?;
        let mut out = Vec::new();
        let b = rest.as_bytes();
        let mut i = 0;
        while i < b.len() {
            if b[i] == b'%' && i + 2 < b.len() {
                if let Ok(v) = u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).ok()?, 16) {
                    out.push(v);
                    i += 3;
                    continue;
                }
            }
            out.push(b[i]);
            i += 1;
        }
        Some(PathBuf::from(String::from_utf8_lossy(&out).into_owned()))
    }

    pub fn write(paths: &[PathBuf], cut: bool) {
        let mut text = String::from(if cut { "cut" } else { "copy" });
        for p in paths {
            text.push('\n');
            text.push_str(&uri(p));
        }
        let mut cmd = if wayland() {
            let mut c = Command::new("wl-copy");
            c.args(["--type", MIME]);
            c
        } else {
            let mut c = Command::new("xclip");
            c.args(["-selection", "clipboard", "-t", MIME, "-i"]);
            c
        };
        let Ok(mut child) = cmd.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() else {
            return;
        };
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(text.as_bytes());
        }
        // wl-copy/xclip fork a server and exit; reap the launcher
        std::thread::spawn(move || {
            let _ = child.wait();
        });
    }

    pub fn read() -> Option<(Vec<PathBuf>, bool)> {
        let out = if wayland() {
            Command::new("wl-paste").args(["--no-newline", "--type", MIME]).output().ok()?
        } else {
            Command::new("xclip").args(["-selection", "clipboard", "-t", MIME, "-o"]).output().ok()?
        };
        if !out.status.success() {
            return None;
        }
        let text = String::from_utf8_lossy(&out.stdout);
        let mut lines = text.lines();
        let cut = match lines.next()?.trim() {
            "cut" => true,
            "copy" => false,
            _ => return None,
        };
        let paths: Vec<PathBuf> = lines.filter_map(|l| unuri(l.trim())).collect();
        Some((paths, cut))
    }

    pub fn clear() {
        if wayland() {
            let _ = Command::new("wl-copy").arg("--clear").status();
        }
    }
}

#[cfg(windows)]
mod imp {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::path::PathBuf;
    use windows_sys::Win32::System::DataExchange::*;
    use windows_sys::Win32::System::Memory::*;
    use windows_sys::Win32::UI::Shell::{DragQueryFileW, DROPFILES, HDROP};

    const CF_HDROP: u32 = 15;
    const DROPEFFECT_COPY: u32 = 1;
    const DROPEFFECT_MOVE: u32 = 2;

    fn effect_format() -> u32 {
        let name: Vec<u16> = "Preferred DropEffect\0".encode_utf16().collect();
        // SAFETY: NUL-terminated name
        unsafe { RegisterClipboardFormatW(name.as_ptr()) }
    }

    /// Copy `bytes` into a new movable global block.
    unsafe fn global(bytes: &[u8]) -> Option<*mut core::ffi::c_void> {
        let h = unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes.len()) };
        if h.is_null() {
            return None;
        }
        let p = unsafe { GlobalLock(h) } as *mut u8;
        if p.is_null() {
            return None;
        }
        unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
            GlobalUnlock(h);
        }
        Some(h)
    }

    pub fn write(paths: &[PathBuf], cut: bool) {
        // DROPFILES header + double-NUL-terminated UTF-16 path list
        let mut list: Vec<u16> = Vec::new();
        for p in paths {
            list.extend(p.as_os_str().encode_wide());
            list.push(0);
        }
        list.push(0);
        let header = DROPFILES { pFiles: std::mem::size_of::<DROPFILES>() as u32, pt: unsafe { std::mem::zeroed() }, fNC: 0, fWide: 1 };
        let mut bytes = Vec::new();
        // SAFETY: DROPFILES is plain data
        bytes.extend_from_slice(unsafe {
            std::slice::from_raw_parts(&header as *const _ as *const u8, std::mem::size_of::<DROPFILES>())
        });
        bytes.extend(list.iter().flat_map(|w| w.to_le_bytes()));
        let effect = if cut { DROPEFFECT_MOVE } else { DROPEFFECT_COPY }.to_le_bytes();
        // SAFETY: clipboard calls on this thread; ownership of the global
        // blocks passes to the system on success
        unsafe {
            if OpenClipboard(std::ptr::null_mut()) == 0 {
                return;
            }
            EmptyClipboard();
            if let Some(h) = global(&bytes) {
                SetClipboardData(CF_HDROP, h);
            }
            if let Some(h) = global(&effect) {
                SetClipboardData(effect_format(), h);
            }
            CloseClipboard();
        }
    }

    pub fn read() -> Option<(Vec<PathBuf>, bool)> {
        // SAFETY: clipboard access is bracketed by Open/CloseClipboard
        unsafe {
            if IsClipboardFormatAvailable(CF_HDROP) == 0 || OpenClipboard(std::ptr::null_mut()) == 0 {
                return None;
            }
            let h = GetClipboardData(CF_HDROP) as HDROP;
            let mut paths = Vec::new();
            if !h.is_null() {
                let n = DragQueryFileW(h, u32::MAX, std::ptr::null_mut(), 0);
                for i in 0..n {
                    let len = DragQueryFileW(h, i, std::ptr::null_mut(), 0) as usize;
                    let mut buf = vec![0u16; len + 1];
                    DragQueryFileW(h, i, buf.as_mut_ptr(), buf.len() as u32);
                    buf.truncate(len);
                    paths.push(PathBuf::from(std::ffi::OsString::from_wide(&buf)));
                }
            }
            let mut cut = false;
            let e = GetClipboardData(effect_format());
            if !e.is_null() {
                let p = GlobalLock(e) as *const u32;
                if !p.is_null() {
                    cut = *p & DROPEFFECT_MOVE != 0;
                    GlobalUnlock(e);
                }
            }
            CloseClipboard();
            Some((paths, cut))
        }
    }

    pub fn clear() {
        // SAFETY: as above
        unsafe {
            if OpenClipboard(std::ptr::null_mut()) != 0 {
                EmptyClipboard();
                CloseClipboard();
            }
        }
    }
}
