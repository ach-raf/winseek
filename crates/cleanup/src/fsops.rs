//! Filesystem measurement, preview and permanent deletion for cache rules.
//! Nothing here follows reparse points (symlinks/junctions): they are skipped while measuring and
//! only the link itself is removed while deleting, never its target.

use crate::{is_safe_root, CleanupPreview, Machine, PreviewEntry, RuleKind, RuleSpec};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

pub(crate) const SAMPLE_MAX: usize = 12;

#[derive(Debug, Default)]
pub(crate) struct Outcome {
    pub freed: u64,
    pub deleted: u64,
    pub skipped: u64,
    pub errors: u64,
    pub skipped_samples: Vec<String>,
    pub error_samples: Vec<String>,
}

impl Outcome {
    fn fail(&mut self, path: &Path, err: &std::io::Error) {
        // ERROR_SHARING_VIOLATION (32) / ERROR_LOCK_VIOLATION (33): another program has the file
        // open. Those are expected skips, not failures.
        let code = err.raw_os_error().unwrap_or(0);
        if code == 32 || code == 33 {
            self.skipped += 1;
            if self.skipped_samples.len() < SAMPLE_MAX {
                self.skipped_samples
                    .push(path.to_string_lossy().into_owned());
            }
        } else {
            self.errors += 1;
            eprintln!("cleanup: failed to delete {}: {err}", path.display());
            if self.error_samples.len() < SAMPLE_MAX {
                self.error_samples
                    .push(format!("{} — {err}", path.display()));
            }
        }
    }

    fn refuse(&mut self, path: &Path, reason: &str) {
        self.errors += 1;
        eprintln!("cleanup: refused {} ({reason})", path.display());
        if self.error_samples.len() < SAMPLE_MAX {
            self.error_samples
                .push(format!("{} — {reason}", path.display()));
        }
    }
}

#[cfg(windows)]
fn is_reparse(meta: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    // FILE_ATTRIBUTE_REPARSE_POINT
    (meta.file_attributes() & 0x400) != 0
}

#[cfg(not(windows))]
fn is_reparse(meta: &std::fs::Metadata) -> bool {
    meta.file_type().is_symlink()
}

/// Metadata for a directory entry without an extra open-by-path syscall where the platform allows
/// it, and never following symlinks. Missing files between listing and reading are skipped quietly;
/// other failures are logged (the deletion pass reports them as errors when it matters).
fn entry_metadata(entry: &std::fs::DirEntry) -> Option<std::fs::Metadata> {
    match entry.metadata() {
        Ok(m) => Some(m),
        Err(e) if e.kind() == ErrorKind::NotFound => None,
        Err(e) => {
            eprintln!(
                "cleanup: cannot read metadata of {}: {e}",
                entry.path().display()
            );
            None
        }
    }
}

fn mtime_secs(meta: &std::fs::Metadata) -> Option<u64> {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
}

fn cutoff_for(spec: &RuleSpec, m: &Machine) -> Option<u64> {
    spec.age_days
        .map(|d| m.now_unix.saturating_sub(u64::from(d) * 86_400))
}

/// Sum of file bytes and file count under `root`. With `cutoff`, only files modified before it
/// count (the Temp rule). Directories and reparse points contribute nothing.
pub(crate) fn walk_stats(root: &Path, cutoff: Option<u64>) -> (u64, u64) {
    let meta = match std::fs::symlink_metadata(root) {
        Ok(m) => m,
        Err(e) if e.kind() != ErrorKind::NotFound => {
            eprintln!("cleanup: cannot read {}: {e}", root.display());
            return (0, 0);
        }
        Err(_) => return (0, 0),
    };
    if is_reparse(&meta) {
        return (0, 0);
    }
    if meta.is_file() {
        if let Some(cut) = cutoff {
            if mtime_secs(&meta).is_none_or(|t| t >= cut) {
                return (0, 0);
            }
        }
        return (meta.len(), 1);
    }
    if !meta.is_dir() {
        return (0, 0);
    }
    let mut bytes = 0u64;
    let mut files = 0u64;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let rd = match std::fs::read_dir(&dir) {
            Ok(rd) => rd,
            Err(e) => {
                eprintln!("cleanup: cannot list {}: {e}", dir.display());
                continue;
            }
        };
        for entry in rd {
            let entry = match entry {
                Ok(e) => e,
                Err(e) => {
                    eprintln!("cleanup: cannot read entry in {}: {e}", dir.display());
                    continue;
                }
            };
            let path = entry.path();
            let Some(meta) = entry_metadata(&entry) else {
                continue;
            };
            if is_reparse(&meta) {
                continue;
            }
            if meta.is_dir() {
                stack.push(path);
            } else if meta.is_file() {
                if let Some(cut) = cutoff {
                    if mtime_secs(&meta).is_none_or(|t| t >= cut) {
                        continue;
                    }
                }
                bytes = bytes.saturating_add(meta.len());
                files += 1;
            }
        }
    }
    (bytes, files)
}

/// Bytes and file count a cache rule would reclaim right now.
pub(crate) fn rule_stats(spec: &RuleSpec, m: &Machine) -> (u64, u64) {
    if spec.kind != RuleKind::Cache {
        return (0, 0);
    }
    let cutoff = cutoff_for(spec, m);
    let mut bytes = 0u64;
    let mut files = 0u64;
    for root in &spec.roots {
        if !is_safe_root(root, m) {
            eprintln!("cleanup: refusing unsafe root {}", root.display());
            continue;
        }
        let (b, f) = walk_stats(root, cutoff);
        bytes = bytes.saturating_add(b);
        files += f;
    }
    (bytes, files)
}

fn collect_old_files(root: &Path, cutoff: u64, out: &mut Vec<(PathBuf, u64, Option<u64>)>) {
    let Ok(meta) = std::fs::symlink_metadata(root) else {
        return;
    };
    if is_reparse(&meta) || !meta.is_dir() {
        return;
    }
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in rd.flatten() {
            let path = entry.path();
            let Some(meta) = entry_metadata(&entry) else {
                continue;
            };
            if is_reparse(&meta) {
                continue;
            }
            if meta.is_dir() {
                stack.push(path);
            } else if meta.is_file() && mtime_secs(&meta).is_some_and(|t| t < cutoff) {
                out.push((path, meta.len(), mtime_secs(&meta)));
            }
        }
    }
}

/// Exact contents a cache rule would delete right now, largest first, capped at `limit` entries.
pub(crate) fn rule_preview(spec: &RuleSpec, m: &Machine, limit: usize) -> CleanupPreview {
    let cutoff = cutoff_for(spec, m);
    let mut entries: Vec<PreviewEntry> = Vec::new();
    let mut total = 0u64;
    let mut count = 0u64;

    if let Some(cut) = cutoff {
        let mut files = Vec::new();
        for root in &spec.roots {
            if is_safe_root(root, m) {
                collect_old_files(root, cut, &mut files);
            }
        }
        for (path, size, modified) in &files {
            total = total.saturating_add(*size);
            count += 1;
            entries.push(PreviewEntry {
                path: path.to_string_lossy().into_owned(),
                size: *size,
                is_dir: false,
                files: 1,
                modified: *modified,
            });
        }
    } else {
        for root in &spec.roots {
            if !is_safe_root(root, m) {
                continue;
            }
            let Ok(rd) = std::fs::read_dir(root) else {
                continue;
            };
            for entry in rd.flatten() {
                let path = entry.path();
                let Some(meta) = entry_metadata(&entry) else {
                    continue;
                };
                if is_reparse(&meta) {
                    continue;
                }
                let (size, files) = if meta.is_dir() {
                    walk_stats(&path, None)
                } else if meta.is_file() {
                    (meta.len(), 1)
                } else {
                    continue;
                };
                total = total.saturating_add(size);
                count += files;
                entries.push(PreviewEntry {
                    path: path.to_string_lossy().into_owned(),
                    size,
                    is_dir: meta.is_dir(),
                    files,
                    modified: mtime_secs(&meta),
                });
            }
        }
    }

    entries.sort_by(|a, b| {
        b.size
            .cmp(&a.size)
            .then_with(|| a.path.to_lowercase().cmp(&b.path.to_lowercase()))
    });
    let truncated = limit > 0 && entries.len() > limit;
    if truncated {
        entries.truncate(limit);
    }
    CleanupPreview {
        rule_id: spec.id.to_string(),
        entries,
        total,
        count,
        truncated,
    }
}

fn is_empty_dir(path: &Path) -> bool {
    std::fs::read_dir(path)
        .map(|mut it| it.next().is_none())
        .unwrap_or(false)
}

// Clearing the read-only attribute is required on Windows before a read-only cache file can be
// deleted; the file is about to be removed, so this is not the "hide a read-only problem" pattern
// the lint warns about.
#[allow(clippy::permissions_set_readonly_false)]
fn remove_file_force(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == ErrorKind::PermissionDenied => {
            // Read-only files need the attribute cleared before Windows lets them go.
            if let Ok(meta) = std::fs::symlink_metadata(path) {
                let mut perms = meta.permissions();
                if perms.readonly() {
                    perms.set_readonly(false);
                    if let Err(se) = std::fs::set_permissions(path, perms) {
                        eprintln!(
                            "cleanup: cannot clear read-only on {}: {se}",
                            path.display()
                        );
                    }
                }
            }
            std::fs::remove_file(path)
        }
        Err(e) => Err(e),
    }
}

fn delete_entry(path: &Path, out: &mut Outcome) {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == ErrorKind::NotFound => return,
        Err(e) => {
            out.fail(path, &e);
            return;
        }
    };
    if is_reparse(&meta) {
        // Remove the link/junction itself; never walk into its target. A directory symlink must be
        // removed with remove_dir on Windows even though symlink_metadata().is_dir() is false.
        let res = if meta.is_dir() {
            std::fs::remove_dir(path)
        } else {
            match remove_file_force(path) {
                Ok(()) => Ok(()),
                Err(file_err) => match std::fs::remove_dir(path) {
                    Ok(()) => Ok(()),
                    Err(dir_err) => {
                        // Report the more informative failure: a directory link that is not a
                        // directory after all fails the second call with "not a directory".
                        if dir_err.kind() == ErrorKind::NotADirectory {
                            Err(file_err)
                        } else {
                            Err(dir_err)
                        }
                    }
                },
            }
        };
        match res {
            Ok(()) => out.deleted += 1,
            Err(e) => out.fail(path, &e),
        }
        return;
    }
    if meta.is_dir() {
        match std::fs::read_dir(path) {
            Ok(rd) => {
                for entry in rd {
                    match entry {
                        Ok(e) => delete_entry(&e.path(), out),
                        Err(e) => {
                            eprintln!("cleanup: cannot read entry in {}: {e}", path.display());
                            out.fail(path, &e);
                        }
                    }
                }
            }
            Err(e) => {
                out.fail(path, &e);
                return;
            }
        }
        match std::fs::remove_dir(path) {
            Ok(()) => {}
            // ERROR_DIR_NOT_EMPTY: locked children were skipped above (already counted).
            Err(e) if e.raw_os_error() == Some(145) => {}
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => {
                if is_empty_dir(path) {
                    out.fail(path, &e);
                } else {
                    eprintln!(
                        "cleanup: leaving {} (files inside were skipped): {e}",
                        path.display()
                    );
                }
            }
        }
    } else if meta.is_file() {
        let len = meta.len();
        match remove_file_force(path) {
            Ok(()) => {
                out.freed = out.freed.saturating_add(len);
                out.deleted += 1;
            }
            Err(e) => out.fail(path, &e),
        }
    }
}

/// Delete only files older than `cutoff` under `root`, then remove directories that became empty.
fn delete_old_in(root: &Path, cutoff: u64, out: &mut Outcome) {
    let mut stack = vec![root.to_path_buf()];
    let mut dirs: Vec<PathBuf> = Vec::new();
    while let Some(dir) = stack.pop() {
        let rd = match std::fs::read_dir(&dir) {
            Ok(rd) => rd,
            Err(e) => {
                out.fail(&dir, &e);
                continue;
            }
        };
        for entry in rd {
            let entry = match entry {
                Ok(e) => e,
                Err(e) => {
                    out.fail(&dir, &e);
                    continue;
                }
            };
            let path = entry.path();
            let meta = match entry.metadata() {
                Ok(m) => m,
                Err(e) if e.kind() == ErrorKind::NotFound => continue,
                Err(e) => {
                    out.fail(&path, &e);
                    continue;
                }
            };
            if is_reparse(&meta) {
                continue;
            }
            if meta.is_dir() {
                dirs.push(path.clone());
                stack.push(path);
            } else if meta.is_file() && mtime_secs(&meta).is_some_and(|t| t < cutoff) {
                let len = meta.len();
                match remove_file_force(&path) {
                    Ok(()) => {
                        out.freed = out.freed.saturating_add(len);
                        out.deleted += 1;
                    }
                    Err(e) => out.fail(&path, &e),
                }
            }
        }
    }
    // Deepest directories first; only remove ones that are actually empty (locked files keep
    // their folder alive, already counted as skipped above).
    dirs.sort_by_key(|p| std::cmp::Reverse(p.components().count()));
    for d in dirs {
        if is_empty_dir(&d) {
            if let Err(e) = std::fs::remove_dir(&d) {
                if e.kind() != ErrorKind::NotFound && e.raw_os_error() != Some(145) {
                    out.fail(&d, &e);
                }
            }
        }
    }
}

/// Permanently delete the contents of a cache rule's allowlisted roots. Roots themselves stay.
pub(crate) fn delete_rule(spec: &RuleSpec, m: &Machine) -> Outcome {
    let mut out = Outcome::default();
    if spec.kind != RuleKind::Cache {
        return out;
    }
    let cutoff = cutoff_for(spec, m);
    for root in &spec.roots {
        if !is_safe_root(root, m) {
            out.refuse(root, "unsafe cleanup path");
            continue;
        }
        let meta = match std::fs::symlink_metadata(root) {
            Ok(m) => m,
            Err(e) if e.kind() == ErrorKind::NotFound => continue,
            Err(e) => {
                out.fail(root, &e);
                continue;
            }
        };
        if is_reparse(&meta) {
            out.refuse(root, "cleanup root is a link or junction");
            continue;
        }
        if !meta.is_dir() {
            out.refuse(root, "cleanup root is not a directory");
            continue;
        }
        if let Some(cut) = cutoff {
            delete_old_in(root, cut, &mut out);
        } else {
            let rd = match std::fs::read_dir(root) {
                Ok(rd) => rd,
                Err(e) => {
                    out.fail(root, &e);
                    continue;
                }
            };
            for entry in rd {
                match entry {
                    Ok(e) => delete_entry(&e.path(), &mut out),
                    Err(e) => {
                        eprintln!("cleanup: cannot read entry in {}: {e}", root.display());
                        out.fail(root, &e);
                    }
                }
            }
        }
        eprintln!(
            "cleanup: {} — freed {} bytes, deleted {}, skipped {}, errors {}",
            spec.id, out.freed, out.deleted, out.skipped, out.errors
        );
    }
    out
}
