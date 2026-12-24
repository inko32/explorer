//! Free-name selection: "name (2).ext", "New folder (3)".

use super::Backend;
use std::path::{Path, PathBuf};

/// Multi-part extensions kept together ("a.tar.gz" -> "a (2).tar.gz").
const COMPOUND_EXTS: &[&str] = &[".tar.gz", ".tar.bz2", ".tar.xz", ".tar.zst", ".tar.lz4", ".tar.lzma"];

/// Split a file name into (stem, extension with dot).
fn split_name(file: &str, is_dir: bool) -> (String, String) {
    if is_dir {
        return (file.to_string(), String::new());
    }
    let lower = file.to_lowercase();
    if let Some(c) = COMPOUND_EXTS.iter().find(|c| lower.ends_with(*c) && lower.len() > c.len()) {
        let at = file.len() - c.len();
        return (file[..at].to_string(), file[at..].to_string());
    }
    match file.rfind('.') {
        // a leading dot is a hidden name, not an extension
        Some(i) if i > 0 => (file[..i].to_string(), file[i..].to_string()),
        _ => (file.to_string(), String::new()),
    }
}

/// First free "stem (n)ext" next to `dst` (n = 2..=999); None if all are
/// taken. Folders never get an extension split ("v1.2" -> "v1.2 (2)").
pub fn auto_rename(backend: &impl Backend, dst: &Path, is_dir: bool) -> Option<PathBuf> {
    let parent = dst.parent()?;
    let (stem, ext) = split_name(&dst.file_name()?.to_string_lossy(), is_dir);
    (2..1000)
        .map(|n| parent.join(format!("{stem} ({n}){ext}")))
        .find(|c| !backend.exists(c))
}

/// Create `base` in `parent` ("New folder", "New folder (2)", …) with
/// `create`; returns the name used. Names taken by anything (files
/// included) are skipped; a race with another process tries the next.
pub fn create_unique(
    backend: &impl Backend,
    parent: &Path,
    base: &str,
    is_dir: bool,
    create: impl Fn(&Path) -> Result<(), super::FsError>,
) -> Result<String, String> {
    let (stem, ext) = split_name(base, is_dir);
    for n in 1..1000 {
        let name = if n == 1 { base.to_string() } else { format!("{stem} ({n}){ext}") };
        let path = parent.join(&name);
        if backend.exists(&path) {
            continue;
        }
        match create(&path) {
            Ok(()) => return Ok(name),
            Err(_) if backend.exists(&path) => continue,
            Err(e) => return Err(e.to_string()),
        }
    }
    Err(format!("no free name for \"{base}\""))
}

#[cfg(test)]
mod tests {
    use super::split_name;

    #[test]
    fn split_keeps_compound_and_hidden_names() {
        assert_eq!(split_name("a.tar.gz", false), ("a".into(), ".tar.gz".into()));
        assert_eq!(split_name("x.txt", false), ("x".into(), ".txt".into()));
        assert_eq!(split_name(".bashrc", false), (".bashrc".into(), String::new()));
        assert_eq!(split_name("v1.2", true), ("v1.2".into(), String::new()));
    }
}
