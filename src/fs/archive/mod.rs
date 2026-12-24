//! Archive VFS — archives openable as folders (TechSpec-after-iced).
//!
//! Extensible backend registry (D16), tried in order with fallthrough on
//! error:
//!   1. `seven_so` — dlopen `7z.so` (7-Zip / 7zip-zstd shared library),
//!      native COM `IInArchive` interface. Primary; no per-call process spawn.
//!   2. `tar`      — `tar` CLI for .tar.gz / .tar.xz (and friends).
//!   3. `cli`      — the original `7z` executable backend (reserved fallback).
//!
//! Reserved for later: a RARLab (closed-source) backend for rar-exclusive
//! volumes — implement `ArchiveBackend` and insert into `registry()`.
//!
//! Read-only for now (extract/copy-in planned).

mod cli;
mod seven_so;
mod tar;

use super::{Entry, EntryKind, FsError};
use std::path::{Path, PathBuf};

/// Extensions we treat as navigable archives (7z's format list, archives only).
pub const ARCHIVE_EXTS: &[&str] = &[
    "7z", "zip", "rar", "tar", "gz", "tgz", "bz2", "tbz2", "xz", "txz", "zst", "tzst",
    // (text encodings like uue/xxe/b64 are left out: too many false hits)
    "cab", "iso", "arj", "lzh", "lha", "ar", "cpio", "deb", "rpm",
    "squashfs", "wim", "swm", "esd", "fat", "ntfs", "dmg", "hfs", "lzma", "lz4", "z", "taz",
];

/// One raw record from an archive listing (full inner path, '/' separators).
pub struct ArchiveItem {
    pub path: String,
    pub size: u64,
    pub is_dir: bool,
    pub modified: Option<i64>,
}

/// Archive listing seam. New backends (RARLab…) implement this and join the
/// registry; the rest of the app only sees [`list`]/[`resolve`].
pub trait ArchiveBackend: Send + Sync {
    fn name(&self) -> &'static str;
    /// Whether this backend claims the file (usually by extension).
    fn can_open(&self, path: &Path) -> bool;
    /// All entries of the archive (flat, full inner paths).
    fn list(&self, archive: &Path) -> Result<Vec<ArchiveItem>, FsError>;
    /// Extract `members` (raw names as listed) into `dst`, keeping their
    /// inner paths. Backends that cannot extract keep the default.
    fn extract(&self, _archive: &Path, _members: &[String], _dst: &Path) -> Result<(), FsError> {
        Err(FsError(format!("the {} backend cannot extract", self.name())))
    }
}

/// Backend registry, ordered (overridable via `EXPLORER_ARCHIVE_ORDER`,
/// e.g. "tar,so,cli").
fn registry() -> &'static [Box<dyn ArchiveBackend>] {
    static REG: std::sync::OnceLock<Vec<Box<dyn ArchiveBackend>>> = std::sync::OnceLock::new();
    REG.get_or_init(|| {
        let mut all: Vec<Box<dyn ArchiveBackend>> = vec![
            Box::new(seven_so::SevenZipSo),
            Box::new(tar::TarCli),
            Box::new(cli::SevenZipCli),
        ];
        if let Some(order) = crate::debug::archive_order() {
            let wanted: Vec<&str> = order.split(',').map(str::trim).collect();
            all.sort_by_key(|b| {
                wanted.iter().position(|w| *w == b.name()).unwrap_or(usize::MAX)
            });
        }
        all
    })
}

pub fn is_archive_path(path: &Path) -> bool {
    ext_of(path)
        .map(|e| ARCHIVE_EXTS.contains(&e.as_str()))
        .unwrap_or(false)
}

/// Lowercased extension of `path` (None if no extension).
pub(crate) fn ext_of(path: &Path) -> Option<String> {
    path.extension()
        .map(|e| e.to_string_lossy().to_lowercase())
}

/// Split a path into (archive_path, inner_path). The archive is the longest
/// prefix with an archive extension that is a regular *file* on disk (a
/// folder named "backup.zip" is a folder); inner uses '/' separators.
/// Returns None if no archive prefix exists.
pub fn resolve(path: &Path) -> Option<(PathBuf, String)> {
    resolve_with(path, |p| std::fs::metadata(p).map(|m| m.is_file()).unwrap_or(false))
}

/// [`resolve`] with an injectable "is a regular file" test (unit tests
/// resolve paths that do not exist on disk).
fn resolve_with(path: &Path, is_file: impl Fn(&Path) -> bool) -> Option<(PathBuf, String)> {
    let comps: Vec<_> = path.components().collect();
    let mut archive_end = None;
    for i in 1..=comps.len() {
        let prefix: PathBuf = comps[..i].iter().collect();
        // extension test first: the stat only runs for archive-looking names
        if is_archive_path(&prefix) && is_file(&prefix) {
            archive_end = Some(i);
        }
    }
    let end = archive_end?;
    let archive: PathBuf = comps[..end].iter().collect();
    let inner: Vec<String> = comps[end..]
        .iter()
        .filter_map(|c| match c {
            std::path::Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    Some((archive, inner.join("/")))
}

/// List the immediate children of `inner` inside `archive`, via the first
/// backend that claims the file and succeeds.
pub fn list(archive: &Path, inner: &str) -> Result<Vec<Entry>, FsError> {
    let items = cached_items(archive)?;
    Ok(children(&items, archive, inner))
}

/// Parsed listings of recently opened archives, keyed by path and
/// validated by (mtime, size): `is_dir` and every folder step inside an
/// archive would otherwise re-run 7z/tar on the whole file.
type CacheEntry = (PathBuf, Option<std::time::SystemTime>, u64, std::sync::Arc<Vec<ArchiveItem>>);
const CACHE_CAP: usize = 8;

fn cached_items(archive: &Path) -> Result<std::sync::Arc<Vec<ArchiveItem>>, FsError> {
    static CACHE: std::sync::Mutex<Vec<CacheEntry>> = std::sync::Mutex::new(Vec::new());
    let meta = std::fs::metadata(archive)?;
    let (mtime, len) = (meta.modified().ok(), meta.len());
    if let Ok(cache) = CACHE.lock()
        && let Some((_, _, _, items)) =
            cache.iter().find(|(p, m, l, _)| p == archive && *m == mtime && *l == len)
    {
        return Ok(items.clone());
    }
    let items = std::sync::Arc::new(list_items(archive)?);
    if let Ok(mut cache) = CACHE.lock() {
        cache.retain(|(p, ..)| p != archive);
        if cache.len() >= CACHE_CAP {
            cache.remove(0);
        }
        cache.push((archive.to_path_buf(), mtime, len, items.clone()));
    }
    Ok(items)
}

/// Members passed on one extract command line at most; beyond that the
/// whole archive is extracted (command-line length limits).
const MAX_MEMBERS: usize = 1000;

/// Extract the entry `inner` ("" = everything) of `archive` into `dst`
/// (created if missing). The entry keeps its inner path below `dst`, so
/// "a/b" ends up at `dst/a/b`. Returns that path.
pub fn extract(archive: &Path, inner: &str, dst: &Path) -> Result<PathBuf, FsError> {
    let items = cached_items(archive)?;
    let prefix = format!("{inner}/");
    let mut members: Vec<String> = items
        .iter()
        .filter(|i| {
            let rel = i.path.trim_start_matches("./").trim_end_matches('/');
            inner.is_empty() || rel == inner || rel.starts_with(&prefix)
        })
        .map(|i| i.path.clone())
        .collect();
    if inner.is_empty() || members.len() > MAX_MEMBERS {
        members.clear(); // = everything
    } else if members.is_empty() {
        return Err(FsError(format!("{inner} is not in {}", archive.display())));
    }
    // every name that will be written must stay below `dst`; when the
    // whole archive is extracted that is every item
    let written: Vec<&str> = if members.is_empty() {
        items.iter().map(|i| i.path.as_str()).collect()
    } else {
        members.iter().map(String::as_str).collect()
    };
    if let Some(bad) = written.iter().find(|p| !is_safe_member(p)) {
        return Err(FsError(format!("refusing to extract unsafe path {bad:?}")));
    }
    std::fs::create_dir_all(dst)?;
    let mut last_err = None;
    for b in registry() {
        if !b.can_open(archive) {
            continue;
        }
        match b.extract(archive, &members, dst) {
            Ok(()) => {
                check_links_contained(dst, dst)?;
                return Ok(if inner.is_empty() { dst.to_path_buf() } else { dst.join(inner) });
            }
            Err(e) => last_err = Some(e),
        }
    }
    Err(last_err.unwrap_or_else(|| FsError("no archive backend can extract this file".into())))
}

/// A member name is safe when it is relative and never climbs: no root,
/// no drive prefix, no ".." component (either separator).
fn is_safe_member(name: &str) -> bool {
    let n = name.trim_start_matches("./");
    if n.starts_with('/') || n.starts_with('\\') || n.as_bytes().get(1) == Some(&b':') {
        return false;
    }
    !n.split(['/', '\\']).any(|c| c == "..")
}

/// Fail if any symlink below `dir` points outside `root` (a crafted
/// archive can plant "x -> /etc" and then write "x/passwd" through it;
/// the caller discards the whole extraction on error).
fn check_links_contained(root: &Path, dir: &Path) -> Result<(), FsError> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let ft = entry.file_type()?;
        if ft.is_symlink() {
            let target = std::fs::read_link(&path)?;
            let resolved = normalize(&path.parent().unwrap_or(root).join(&target));
            if target.is_absolute() || !resolved.starts_with(root) {
                return Err(FsError(format!(
                    "archive link {} points outside the destination",
                    path.strip_prefix(root).unwrap_or(&path).display()
                )));
            }
        } else if ft.is_dir() {
            check_links_contained(root, &path)?;
        }
    }
    Ok(())
}

/// Lexical normalization ("a/b/../c" -> "a/c"); no filesystem access.
fn normalize(p: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}

/// Archive formats [`compress`] can write.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Zip,
    SevenZ,
    TarXz,
}

impl Format {
    pub fn extension(self) -> &'static str {
        match self {
            Format::Zip => "zip",
            Format::SevenZ => "7z",
            Format::TarXz => "tar.xz",
        }
    }
}

/// Pack `sources` into the new archive `dst`. Items are stored relative
/// to their deepest common folder, so siblings keep bare names and
/// search results from several folders keep the folders between.
pub fn compress(format: Format, sources: &[PathBuf], dst: &Path) -> Result<(), FsError> {
    let parent = common_parent(sources).ok_or_else(|| FsError("nothing to compress".into()))?;
    let names: Vec<&Path> = sources.iter().filter_map(|p| p.strip_prefix(&parent).ok()).collect();
    let mut cmd = match format {
        Format::Zip | Format::SevenZ => {
            let mut c = std::process::Command::new("7z");
            c.arg("a").arg(if format == Format::Zip { "-tzip" } else { "-t7z" }).arg("--").arg(dst);
            c
        }
        Format::TarXz => {
            let mut c = std::process::Command::new("tar");
            c.arg("-cJf").arg(dst).arg("--");
            c
        }
    };
    let out = cmd
        .args(&names)
        .current_dir(&parent)
        .output()
        .map_err(|e| FsError(format!("{}: {e}", if format == Format::TarXz { "tar" } else { "7z" })))?;
    if !out.status.success() {
        let _ = std::fs::remove_file(dst);
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(FsError(err.trim().lines().last().unwrap_or("compression failed").to_string()));
    }
    Ok(())
}

/// The deepest folder containing every path (None for no paths).
fn common_parent(paths: &[PathBuf]) -> Option<PathBuf> {
    let mut common = paths.first()?.parent()?.to_path_buf();
    for p in &paths[1..] {
        while !p.starts_with(&common) {
            if !common.pop() {
                return None;
            }
        }
    }
    Some(common)
}

/// True if `path` points at a directory inside an archive (or an archive root).
pub fn is_dir(archive: &Path, inner: &str) -> bool {
    if inner.is_empty() {
        return true;
    }
    list(archive, &parent_of(inner))
        .map(|entries| entries.iter().any(|e| e.name == base_of(inner) && e.is_dir()))
        .unwrap_or(false)
}

fn parent_of(inner: &str) -> String {
    match inner.rfind('/') {
        Some(i) => inner[..i].to_string(),
        None => String::new(),
    }
}

fn base_of(inner: &str) -> &str {
    inner.rsplit('/').next().unwrap_or(inner)
}

/// Try every claiming backend in order; remember the last error for the
/// caller if all fail.
fn list_items(archive: &Path) -> Result<Vec<ArchiveItem>, FsError> {
    let mut last_err = None;
    for b in registry() {
        if !b.can_open(archive) {
            continue;
        }
        match b.list(archive) {
            Ok(v) => {
                tracing_backend(b.name());
                return Ok(v);
            }
            Err(e) => last_err = Some(e),
        }
    }
    Err(last_err.unwrap_or_else(|| FsError("no archive backend claims this file".into())))
}

fn tracing_backend(name: &str) {
    if crate::debug::trace() {
        eprintln!("[archive] backend: {name}");
    }
}

/// Turn a flat item list into the immediate children of `inner`.
fn children(items: &[ArchiveItem], archive: &Path, inner: &str) -> Vec<Entry> {
    let prefix = if inner.is_empty() {
        String::new()
    } else {
        format!("{}/", inner.trim_end_matches('/'))
    };
    let mut out: Vec<Entry> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for item in items {
        let rel = item.path.trim_start_matches("./").trim_end_matches('/').to_string();
        if !rel.starts_with(&prefix) {
            continue;
        }
        let rest = &rel[prefix.len()..];
        if rest.is_empty() {
            continue;
        }
        let (name, deeper) = match rest.find('/') {
            Some(i) => (&rest[..i], true),
            None => (rest, false),
        };
        if name.is_empty() || !seen.insert(name.to_string()) {
            continue;
        }
        let is_dir = item.is_dir || deeper;
        out.push(Entry {
            name: name.to_string(),
            path: archive.join(&prefix).join(name),
            kind: if is_dir { EntryKind::Dir } else { EntryKind::File },
            size: if is_dir { 0 } else { item.size },
            modified: item.modified,
            is_hidden: name.starts_with('.'),
            is_symlink: false,
            is_executable: false,
            symlink_target: None,
        });
    }
    out
}

/// days since 1970-01-01 for a civil date (Howard Hinnant's algorithm).
pub(crate) fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_picks_longest_archive_prefix() {
        let (a, inner) = resolve_with(Path::new("/tmp/x/test.7z/dir/file.txt"), |_| true).unwrap();
        assert_eq!(a, PathBuf::from("/tmp/x/test.7z"));
        assert_eq!(inner, "dir/file.txt");
        assert!(resolve_with(Path::new("/tmp/plain/dir"), |_| true).is_none());
        // a *folder* named like an archive is just a folder
        assert!(resolve_with(Path::new("/tmp/x/backup.zip/a"), |_| false).is_none());
    }

    /// Integration smoke test: builds real fixtures with the system tools
    /// (skipped silently when they are missing) and lists them through every
    /// backend that claims them.
    #[test]
    fn backends_list_real_fixtures() {
        let dir = std::env::temp_dir().join("explorer_archive_test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src/sub")).unwrap();
        std::fs::write(dir.join("src/hello.txt"), b"hello world").unwrap();
        std::fs::write(dir.join("src/sub/nested.bin"), b"12345").unwrap();

        let mut fixtures: Vec<PathBuf> = Vec::new();
        let seven = std::process::Command::new("7z")
            .args(["a", "-y", "-bd"])
            .arg(dir.join("fix.7z"))
            .arg(dir.join("src"))
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if seven {
            fixtures.push(dir.join("fix.7z"));
        }
        for (name, args) in [
            ("fix.tar.gz", vec!["-czf"]),
            ("fix.tar.xz", vec!["-cJf"]),
        ] {
            let ok = std::process::Command::new("tar")
                .args(args)
                .arg(dir.join(name))
                .arg("-C")
                .arg(&dir)
                .arg("src")
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
            if ok {
                fixtures.push(dir.join(name));
            }
        }
        assert!(!fixtures.is_empty(), "neither 7z nor tar available to build fixtures");

        for fx in &fixtures {
            let claims: Vec<&str> = registry()
                .iter()
                .filter(|b| b.can_open(fx))
                .map(|b| b.name())
                .collect();
            assert!(!claims.is_empty(), "no backend claims {}", fx.display());
            let items = list_items(fx)
                .unwrap_or_else(|e| panic!("listing {} failed: {e}", fx.display()));
            let names: Vec<&str> = items.iter().map(|i| i.path.as_str()).collect();
            let hello = items
                .iter()
                .find(|i| i.path.ends_with("hello.txt"))
                .unwrap_or_else(|| panic!("{}: hello.txt missing ({names:?}, backend order: {claims:?})", fx.display()));
            assert_eq!(hello.size, 11, "size via COM/CLI ({claims:?})",);
            assert!(
                hello.modified.is_some(),
                "mtime missing for {} ({claims:?})",
                fx.display()
            );
            assert!(
                items.iter().any(|i| i.path.contains("sub")),
                "{}: sub/ missing ({names:?})",
                fx.display()
            );
            // with tar forced first, the tar backend must serve tarballs
            if fx.extension().is_some_and(|e| e == "gz" || e == "xz") {
                if std::env::var("EXPLORER_ARCHIVE_ORDER").is_ok() {
                    tracing_backend("(order forced)");
                }
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
