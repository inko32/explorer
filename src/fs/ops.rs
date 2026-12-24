//! Long-running file operations: copy/move with conflict policies,
//! extraction of archive entries, recursive search and folder sizes.
//! Everything goes through [`Backend`]; nothing here touches the UI.

use super::model::{ConflictPolicy, Entry, StatKind};
use super::naming::auto_rename;
use super::{archive, inside_archive, Backend};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Progress callback: (bytes done, bytes total, current source).
pub type Progress<'a> = &'a mut dyn FnMut(u64, u64, &Path);

/// Outcome of [`transfer`].
pub enum Transfer {
    /// Ran (fully or partly). `created` pairs each finished top-level
    /// source with its final destination; `errors` lists per-item
    /// failures ("Cancelled" first when stopped).
    Done { created: Vec<(PathBuf, PathBuf)>, errors: Vec<String> },
    /// `ConflictPolicy::Ask` and these top-level names already exist in
    /// the destination. Nothing was touched.
    Conflicts(Vec<String>),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Node {
    Dir,
    File(u64),
    Link,
}

/// Copy or move `sources` into `dest_dir`.
///
/// - Moves try a same-volume rename per top-level source first (instant,
///   keeps metadata); copy + delete is the fallback.
/// - Symlinks are copied as links, never followed.
/// - Archive *files* copy like any file; entries *inside* an archive are
///   extracted to a temporary folder and moved into place.
/// - Files are written to a hidden `.name.part` sibling and renamed into
///   place, so a failure never leaves a truncated target.
/// - A copy into the source's own folder always keeps both ("name (2)");
///   a move into it is a no-op.
/// - Sources are deleted after a move only if nothing below them failed
///   or was skipped; otherwise only the copied files are removed.
pub fn transfer(
    backend: &impl Backend,
    sources: &[PathBuf],
    dest_dir: &Path,
    cut: bool,
    policy: ConflictPolicy,
    cancelled: &dyn Fn() -> bool,
    progress: Progress,
) -> Transfer {
    let mut errors: Vec<String> = Vec::new();
    for src in sources {
        if dest_dir == src.as_path() || dest_dir.starts_with(src) {
            errors.push(format!("{}: the destination folder is inside the source folder", src.display()));
            return Transfer::Done { created: Vec::new(), errors };
        }
    }

    let same_dir = |src: &Path| src.parent() == Some(dest_dir);

    if policy == ConflictPolicy::Ask {
        let conflicts: Vec<String> = sources
            .iter()
            .filter(|s| !same_dir(s))
            .filter_map(|s| s.file_name())
            .filter(|n| backend.exists(&dest_dir.join(n)))
            .map(|n| n.to_string_lossy().into_owned())
            .collect();
        if !conflicts.is_empty() {
            return Transfer::Conflicts(conflicts);
        }
    }

    let mut created = Vec::new();
    let mut t = Run { backend, cancelled, progress, done: 0, total: 0, errors: Vec::new() };

    for src in sources {
        if cancelled() {
            break;
        }
        let Some(name) = src.file_name() else {
            t.errors.push(format!("no file name in {}", src.display()));
            continue;
        };
        if cut && same_dir(src) {
            continue;
        }
        let policy = if same_dir(src) { ConflictPolicy::KeepBoth } else { policy };
        let planned = dest_dir.join(name);

        if inside_archive(src) {
            if let Some(dst) = t.extract_one(src, dest_dir, &planned, policy) {
                created.push((src.clone(), dst));
            }
            continue;
        }

        let src_kind = match backend.stat(src) {
            Ok(s) => s.kind,
            Err(e) => {
                t.errors.push(format!("{}: {e}", src.display()));
                continue;
            }
        };
        let Some(dst) = t.resolve_top(src, &planned, src_kind == StatKind::Dir, policy) else {
            continue; // skipped
        };

        // fast path: a move on the same volume onto a free name (or over
        // a file being replaced)
        if cut
            && (!backend.exists(&dst) || (src_kind != StatKind::Dir && policy == ConflictPolicy::Replace))
            && backend.rename_fast(src, &dst).is_ok()
        {
            created.push((src.clone(), dst));
            continue;
        }

        if let Some(kept) = t.copy_tree(src, &dst, policy) {
            if cut {
                t.remove_source(src, &kept);
            }
            if kept.failed.is_empty() {
                created.push((src.clone(), dst));
            }
        }
    }

    errors.append(&mut t.errors);
    if cancelled() {
        errors.insert(0, "Cancelled".into());
    }
    Transfer::Done { created, errors }
}

/// Paths below one source that were not copied (failed or skipped):
/// they, and the folders containing them, survive a move.
#[derive(Default)]
struct Kept {
    failed: Vec<PathBuf>,
    skipped: Vec<PathBuf>,
    copied: Vec<PathBuf>,
}

struct Run<'a, B: Backend> {
    backend: &'a B,
    cancelled: &'a dyn Fn() -> bool,
    progress: Progress<'a>,
    done: u64,
    total: u64,
    errors: Vec<String>,
}

impl<B: Backend> Run<'_, B> {
    /// Final top-level destination under `policy`; None = skip.
    fn resolve_top(&mut self, src: &Path, planned: &Path, src_is_dir: bool, policy: ConflictPolicy) -> Option<PathBuf> {
        let Ok(existing) = self.backend.stat(planned) else {
            return Some(planned.to_path_buf());
        };
        let dst_is_dir = existing.kind == StatKind::Dir;
        match policy {
            ConflictPolicy::KeepBoth | ConflictPolicy::Ask => match auto_rename(self.backend, planned, src_is_dir) {
                Some(p) => Some(p),
                None => {
                    self.errors.push(format!("{}: no free name", src.display()));
                    None
                }
            },
            // folders merge under both Replace and Skip
            _ if src_is_dir && dst_is_dir => Some(planned.to_path_buf()),
            _ if src_is_dir != dst_is_dir => {
                self.errors.push(format!(
                    "{}: a {} with this name already exists",
                    planned.display(),
                    if dst_is_dir { "folder" } else { "file" }
                ));
                None
            }
            ConflictPolicy::Skip => None,
            ConflictPolicy::Replace => Some(planned.to_path_buf()),
        }
    }

    /// Copy the tree at `src` to `dst`. None when the top level itself
    /// could not be planned.
    fn copy_tree(&mut self, src: &Path, dst: &Path, policy: ConflictPolicy) -> Option<Kept> {
        // plan (explicit stack, links not followed), parents first
        let mut plan: Vec<(PathBuf, PathBuf, Node)> = Vec::new();
        let mut kept = Kept::default();
        let mut stack = vec![(src.to_path_buf(), dst.to_path_buf())];
        while let Some((s, d)) = stack.pop() {
            let node = match self.backend.stat(&s) {
                Ok(st) => match st.kind {
                    StatKind::Dir => Node::Dir,
                    StatKind::Link => Node::Link,
                    _ => Node::File(st.size),
                },
                Err(e) => {
                    self.errors.push(format!("{}: {e}", s.display()));
                    kept.failed.push(s);
                    continue;
                }
            };
            if node == Node::Dir {
                match self.backend.list(&s) {
                    Ok(children) => {
                        for e in children.into_iter().rev() {
                            let d2 = d.join(&e.name);
                            stack.push((e.path, d2));
                        }
                    }
                    Err(e) => {
                        self.errors.push(format!("{}: {e}", s.display()));
                        kept.failed.push(s.clone());
                        continue;
                    }
                }
            }
            if let Node::File(n) = node {
                self.total += n;
            }
            plan.push((s, d, node));
        }
        if plan.is_empty() {
            return None;
        }

        for (s, d, node) in &plan {
            if (self.cancelled)() {
                kept.failed.push(s.clone());
                break;
            }
            if kept.failed.iter().chain(&kept.skipped).any(|f| s.starts_with(f) && s != f) {
                continue; // below a failed or skipped folder
            }
            let exists = self.backend.stat(d).ok();
            let r = match node {
                Node::Dir => match exists.map(|e| e.kind) {
                    Some(StatKind::Dir) => Ok(()), // merge
                    Some(_) => Err(format!("{}: a file with this name already exists", d.display())),
                    None => self.backend.create_dir(d).map_err(|e| e.to_string()),
                },
                Node::File(_) | Node::Link if exists.is_some() => match policy {
                    ConflictPolicy::Skip => {
                        kept.skipped.push(s.clone());
                        continue;
                    }
                    _ if exists.as_ref().is_some_and(|e| e.kind == StatKind::Dir) => {
                        Err(format!("{}: a folder with this name already exists", d.display()))
                    }
                    // only reachable while merging into an existing folder
                    ConflictPolicy::KeepBoth | ConflictPolicy::Ask => match auto_rename(self.backend, d, false) {
                        Some(free) => self.copy_leaf(s, &free, *node, false),
                        None => Err(format!("{}: no free name", d.display())),
                    },
                    ConflictPolicy::Replace => self.copy_leaf(s, d, *node, true),
                },
                _ => self.copy_leaf(s, d, *node, false),
            };
            match r {
                Ok(()) => kept.copied.push(s.clone()),
                Err(e) => {
                    self.errors.push(format!("{}: {e}", s.display()));
                    kept.failed.push(s.clone());
                }
            }
        }
        Some(kept)
    }

    /// Copy one file or link; `replace` overwrites the existing target.
    fn copy_leaf(&mut self, src: &Path, dst: &Path, node: Node, replace: bool) -> Result<(), String> {
        let b = self.backend;
        if node == Node::Link {
            if replace {
                b.remove(dst).map_err(|e| e.to_string())?;
            }
            return b.copy_link(src, dst).map_err(|e| e.to_string());
        }
        let name = dst.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let part = dst.with_file_name(format!(".{name}.part"));
        let _ = b.remove(&part);
        let (before, total) = (self.done, self.total);
        let mut last = Instant::now();
        let progress = &mut self.progress;
        let r = b.copy_file(src, &part, &mut |d, _| {
            if last.elapsed() > Duration::from_millis(100) {
                last = Instant::now();
                progress(before + d, total, src);
            }
        });
        let r = r.and_then(|()| b.rename_fast(&part, dst));
        if let Err(e) = r {
            let _ = b.remove(&part);
            return Err(e.to_string());
        }
        if let Node::File(n) = node {
            self.done += n;
        }
        (self.progress)(self.done, self.total, src);
        Ok(())
    }

    /// After a move: delete the source, keeping whatever was not copied.
    fn remove_source(&mut self, src: &Path, kept: &Kept) {
        if kept.failed.is_empty() && kept.skipped.is_empty() {
            if let Err(e) = self.backend.remove_tree(src) {
                self.errors.push(format!("{} was copied but could not be removed: {e}", src.display()));
            }
            return;
        }
        // partial: remove copied files, then the folders that became
        // empty (deepest first; non-empty ones fail and stay)
        let mut dirs = Vec::new();
        for p in &kept.copied {
            match self.backend.stat(p).map(|s| s.kind) {
                Ok(StatKind::Dir) => dirs.push(p.clone()),
                Ok(_) => {
                    let _ = self.backend.remove(p);
                }
                Err(_) => {}
            }
        }
        dirs.sort_by_key(|d| std::cmp::Reverse(d.components().count()));
        for d in dirs {
            let _ = self.backend.remove(&d);
        }
    }

    /// Extract the archive entry `src` into `dest_dir` (temporary folder
    /// + move). Returns the final path.
    fn extract_one(&mut self, src: &Path, dest_dir: &Path, planned: &Path, policy: ConflictPolicy) -> Option<PathBuf> {
        let (archive, inner) = archive::resolve(src)?;
        let is_dir = self.backend.is_dir(src);
        let dst = self.resolve_top(src, planned, is_dir, policy)?;
        let tmp = dest_dir.join(format!(".explorer-extract-{}", std::process::id()));
        let r = archive::extract(&archive, &inner, &tmp).map_err(|e| e.to_string()).and_then(|extracted| {
            if self.backend.exists(&dst) {
                // merge/replace into the existing target
                match self.copy_tree(&extracted, &dst, policy) {
                    Some(k) if k.failed.is_empty() => Ok(()),
                    _ => Err("some items could not be extracted".into()),
                }
            } else {
                self.backend.rename_fast(&extracted, &dst).map_err(|e| e.to_string())
            }
        });
        let _ = self.backend.remove_tree(&tmp);
        match r {
            Ok(()) => Some(dst),
            Err(e) => {
                self.errors.push(format!("{}: {e}", src.display()));
                None
            }
        }
    }
}

/// Delete `paths` permanently (folders recursively, links as links),
/// stopping between top-level items once `cancelled`.
pub fn delete(backend: &impl Backend, paths: &[PathBuf], cancelled: &dyn Fn() -> bool) -> Vec<String> {
    let mut errors = Vec::new();
    for p in paths {
        if cancelled() {
            errors.insert(0, "Cancelled".to_string());
            break;
        }
        if let Err(e) = backend.remove_tree(p) {
            errors.push(format!("{}: {e}", p.display()));
        }
    }
    errors
}

// ---------------------------------------------------------------------------
// search

/// Name matcher: `*`/`?` wildcards when present, else a substring;
/// always case-insensitive.
pub struct Matcher {
    pattern: Vec<char>,
    glob: bool,
}

impl Matcher {
    pub fn new(query: &str) -> Self {
        let q = query.trim().to_lowercase();
        Self { glob: q.contains(['*', '?']), pattern: q.chars().collect() }
    }

    pub fn matches(&self, name: &str) -> bool {
        let name: Vec<char> = name.to_lowercase().chars().collect();
        if self.glob {
            glob(&self.pattern, &name)
        } else {
            name.windows(self.pattern.len().max(1)).any(|w| w == self.pattern.as_slice())
                || self.pattern.is_empty()
        }
    }
}

/// Iterative wildcard match (`*` any run, `?` one char).
fn glob(p: &[char], s: &[char]) -> bool {
    let (mut pi, mut si, mut star, mut mark) = (0, 0, None, 0);
    while si < s.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == s[si]) {
            pi += 1;
            si += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = si;
            pi += 1;
        } else if let Some(st) = star {
            pi = st + 1;
            mark += 1;
            si = mark;
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|&c| c == '*')
}

/// Kernel pseudo file systems never searched (unless the search starts
/// inside one).
const SKIP_ROOTS: &[&str] = &["/proc", "/sys", "/dev", "/run"];

/// Walk `root` and report matching entries in batches via `emit`
/// (`done` = last call). Symlinked folders are not entered; archives
/// are not searched.
pub fn search(
    backend: &impl Backend,
    root: &Path,
    query: &str,
    recursive: bool,
    cancelled: &dyn Fn() -> bool,
    emit: &mut dyn FnMut(Vec<Entry>, bool),
) {
    let m = Matcher::new(query);
    let mut batch = Vec::new();
    let mut last = Instant::now();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        if cancelled() {
            return;
        }
        let Ok(children) = backend.list(&dir) else { continue };
        for e in children {
            if recursive
                && e.is_dir()
                && !e.is_symlink
                && !archive::is_archive_path(&e.path)
                && !SKIP_ROOTS.iter().any(|r| e.path.starts_with(r) && !root.starts_with(r))
            {
                stack.push(e.path.clone());
            }
            if m.matches(&e.name) {
                batch.push(e);
            }
        }
        if batch.len() >= 200 || (!batch.is_empty() && last.elapsed() > Duration::from_millis(100)) {
            emit(std::mem::take(&mut batch), false);
            last = Instant::now();
        }
    }
    emit(batch, true);
}

/// Totals of a folder size count.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Totals {
    pub bytes: u64,
    pub files: u64,
    pub dirs: u64,
}

/// Recursively total `paths` (links not followed), reporting about every
/// 200 ms via `emit` (`done` = last call).
pub fn dir_size(
    backend: &impl Backend,
    paths: &[PathBuf],
    cancelled: &dyn Fn() -> bool,
    emit: &mut dyn FnMut(Totals, bool),
) {
    let mut t = Totals::default();
    let mut last = Instant::now();
    let mut stack: Vec<PathBuf> = paths.to_vec();
    while let Some(p) = stack.pop() {
        if cancelled() {
            return;
        }
        let Ok(st) = backend.stat(&p) else { continue };
        match st.kind {
            StatKind::Dir => {
                if !paths.contains(&p) {
                    t.dirs += 1;
                }
                if let Ok(children) = backend.list(&p) {
                    stack.extend(children.into_iter().map(|e| e.path));
                }
            }
            _ => {
                t.files += 1;
                t.bytes += st.size;
            }
        }
        if last.elapsed() > Duration::from_millis(200) {
            emit(t, false);
            last = Instant::now();
        }
    }
    emit(t, true);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs::VfsBackend;
    use std::io::Write as _;

    /// Scratch folder under the temp dir, removed on drop.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(tag: &str) -> Self {
            let p = std::env::temp_dir().join(format!("explorer-ops-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&p);
            std::fs::create_dir_all(&p).unwrap();
            Self(p)
        }

        fn file(&self, rel: &str, content: &str) -> PathBuf {
            let p = self.0.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::File::create(&p).unwrap().write_all(content.as_bytes()).unwrap();
            p
        }

        fn p(&self, rel: &str) -> PathBuf {
            self.0.join(rel)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn run(sources: &[PathBuf], dest: &Path, cut: bool, policy: ConflictPolicy) -> Transfer {
        transfer(&VfsBackend::new(), sources, dest, cut, policy, &|| false, &mut |_, _, _| {})
    }

    fn ok(t: Transfer) -> Vec<(PathBuf, PathBuf)> {
        match t {
            Transfer::Done { created, errors } => {
                assert!(errors.is_empty(), "{errors:?}");
                created
            }
            Transfer::Conflicts(c) => panic!("unexpected conflicts {c:?}"),
        }
    }

    fn read(p: &Path) -> String {
        std::fs::read_to_string(p).unwrap()
    }

    #[test]
    fn keep_both_renames_folder_and_children_follow() {
        let s = Scratch::new("keepboth");
        s.file("a/f/x.txt", "hello");
        s.file("b/f/y.txt", "keep");
        ok(run(&[s.p("a/f")], &s.p("b"), false, ConflictPolicy::KeepBoth));
        assert_eq!(read(&s.p("b/f/y.txt")), "keep");
        assert_eq!(read(&s.p("b/f (2)/x.txt")), "hello");
    }

    #[test]
    fn ask_reports_conflicts_and_touches_nothing() {
        let s = Scratch::new("ask");
        s.file("a/x.txt", "new");
        s.file("b/x.txt", "old");
        match run(&[s.p("a/x.txt")], &s.p("b"), true, ConflictPolicy::Ask) {
            Transfer::Conflicts(c) => assert_eq!(c, vec!["x.txt".to_string()]),
            Transfer::Done { .. } => panic!("expected conflicts"),
        }
        assert_eq!(read(&s.p("b/x.txt")), "old");
        assert!(s.p("a/x.txt").exists());
    }

    #[test]
    fn replace_merges_folders_and_overwrites_files() {
        let s = Scratch::new("replace");
        s.file("a/d/x.txt", "new");
        s.file("b/d/x.txt", "old");
        s.file("b/d/y.txt", "other");
        ok(run(&[s.p("a/d")], &s.p("b"), false, ConflictPolicy::Replace));
        assert_eq!(read(&s.p("b/d/x.txt")), "new");
        assert_eq!(read(&s.p("b/d/y.txt")), "other");
    }

    #[test]
    fn skip_move_keeps_skipped_source_files() {
        let s = Scratch::new("skip");
        s.file("a/d/x.txt", "new");
        s.file("a/d/z.txt", "moved");
        s.file("b/d/x.txt", "old");
        run(&[s.p("a/d")], &s.p("b"), true, ConflictPolicy::Skip);
        assert_eq!(read(&s.p("b/d/x.txt")), "old");
        assert_eq!(read(&s.p("b/d/z.txt")), "moved");
        // the skipped file stays at the source; the moved one is gone
        assert!(s.p("a/d/x.txt").exists());
        assert!(!s.p("a/d/z.txt").exists());
    }

    #[test]
    fn copy_into_same_folder_keeps_both() {
        let s = Scratch::new("samedir");
        s.file("a/x.txt", "hi");
        let created = ok(run(&[s.p("a/x.txt")], &s.p("a"), false, ConflictPolicy::Ask));
        assert_eq!(created[0].1, s.p("a/x (2).txt"));
    }

    #[test]
    fn archive_file_copies_as_a_file() {
        let s = Scratch::new("zipfile");
        s.file("a/data.zip", "not really a zip");
        ok(run(&[s.p("a/data.zip")], &s.p("b"), false, ConflictPolicy::Ask));
        assert_eq!(read(&s.p("b/data.zip")), "not really a zip");
    }

    #[cfg(unix)]
    #[test]
    fn symlink_cycle_is_copied_as_a_link() {
        let s = Scratch::new("cycle");
        s.file("a/d/x.txt", "x");
        std::os::unix::fs::symlink("..", s.p("a/d/loop")).unwrap();
        ok(run(&[s.p("a/d")], &s.p("b"), false, ConflictPolicy::Ask));
        assert!(std::fs::symlink_metadata(s.p("b/d/loop")).unwrap().file_type().is_symlink());
    }

    #[test]
    fn folder_into_itself_is_refused() {
        let s = Scratch::new("self");
        s.file("a/x.txt", "x");
        let Transfer::Done { errors, .. } = run(&[s.p("a")], &s.p("a/sub"), false, ConflictPolicy::Ask) else {
            panic!()
        };
        assert!(!errors.is_empty());
    }

    #[test]
    fn no_part_file_left_after_copy() {
        let s = Scratch::new("part");
        s.file("a/x.txt", "x");
        ok(run(&[s.p("a/x.txt")], &s.p("b"), false, ConflictPolicy::Ask));
        assert!(!s.p("b/.x.txt.part").exists());
    }

    #[test]
    fn glob_and_substring() {
        assert!(Matcher::new("*.TXT").matches("a.txt"));
        assert!(!Matcher::new("*.txt").matches("a.txt.bak"));
        assert!(Matcher::new("rep?rt").matches("Report"));
        assert!(Matcher::new("port").matches("report.pdf"));
    }
}
