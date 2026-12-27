//! Change feed: subscribe to searchd's USN-derived events for the include roots and turn them
//! into store operations.
//!
//! [`map_change`] is pure (event + scopes + ignore list -> [`StoreOp`]s); [`apply_ops`] performs them.

use std::io;
use std::path::Path;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::Arc;
use std::time::Duration;

use winseek_ipc::pipe::connect;
use winseek_ipc::{read_message, write_message, ChangeKind, Request, Response, PIPE_NAME};
use winseek_store::{in_scope_with, Ignore, Scopes, Store};

use super::git;

use super::crawler::{crawl_moved_in, kind_in, kind_of, skip_attrs, KIND_CODE, KIND_IMAGE};
use super::gitignore;
use super::guard;
use super::identity::{file_info, FileInfo, ATTR_DIRECTORY};
use super::Tier1;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoreOp {
    /// Read identity from disk and insert / refresh the row.
    Upsert {
        path: String,
    },
    RemovePath {
        path: String,
    },
    RemoveUnder {
        path: String,
    },
    /// File rename; falls back to `Upsert { new }` when the old path is unknown (moved in).
    RenamePath {
        old: String,
        new: String,
    },
    /// Folder rename; falls back to a crawl of `new` when no row lived under `old`.
    RenameUnder {
        old: String,
        new: String,
    },
}

/// Pure mapping from one searchd change event to store operations.
pub fn map_change(
    scopes: &Scopes,
    ignore: &Ignore,
    index_code: bool,
    kind: ChangeKind,
    path: &str,
    old_path: Option<&str>,
    is_dir: bool,
) -> Vec<StoreOp> {
    let wanted = |p: &str| {
        kind_in(p, index_code, guard::in_code_project_in(scopes, p)).is_some()
            && in_scope_with(scopes, ignore, p)
    };
    match kind {
        ChangeKind::Created | ChangeKind::Modified => {
            if !is_dir && wanted(path) {
                vec![StoreOp::Upsert { path: path.into() }]
            } else {
                vec![]
            }
        }
        // Rows only exist for in-scope files, so no scope check: removing is always safe.
        ChangeKind::Deleted => {
            if is_dir {
                vec![StoreOp::RemoveUnder { path: path.into() }]
            } else {
                vec![StoreOp::RemovePath { path: path.into() }]
            }
        }
        ChangeKind::Renamed => match old_path {
            None => map_change(
                scopes,
                ignore,
                index_code,
                ChangeKind::Created,
                path,
                None,
                is_dir,
            ),
            Some(old) if is_dir => {
                if in_scope_with(scopes, ignore, path) {
                    vec![StoreOp::RenameUnder {
                        old: old.into(),
                        new: path.into(),
                    }]
                } else {
                    vec![StoreOp::RemoveUnder { path: old.into() }]
                }
            }
            Some(old) => {
                if wanted(path) {
                    vec![StoreOp::RenamePath {
                        old: old.into(),
                        new: path.into(),
                    }]
                } else {
                    vec![StoreOp::RemovePath { path: old.into() }]
                }
            }
        },
    }
}

/// Drop the ops that would index a source file its `.gitignore` chain ignores. `ignored` answers
/// for one path (injectable; the real one reads the `.gitignore` files from disk). A rename whose
/// target is ignored becomes a removal of the old row.
pub fn drop_gitignored(ops: Vec<StoreOp>, ignored: &dyn Fn(&str) -> bool) -> Vec<StoreOp> {
    let is_ignored_code = |p: &str| kind_of(p, true) == Some(KIND_CODE) && ignored(p);
    ops.into_iter()
        .filter_map(|op| match op {
            StoreOp::Upsert { path } if is_ignored_code(&path) => None,
            StoreOp::RenamePath { old, new } if is_ignored_code(&new) => {
                Some(StoreOp::RemovePath { path: old })
            }
            op => Some(op),
        })
        .collect()
}

/// Perform `ops` against `store`. `probe` reads file identity (injectable for tests).
/// `recrawl` is called for a folder moved into scope from somewhere we had no rows for.
/// Returns the number of ops that changed something.
pub fn apply_ops(
    store: &mut Store,
    scopes: &Scopes,
    ops: &[StoreOp],
    probe: &dyn Fn(&str) -> io::Result<FileInfo>,
    recrawl: &mut dyn FnMut(&str),
) -> usize {
    let mut changed = 0;
    let upsert = |store: &mut Store, path: &str| -> bool {
        match probe(path) {
            Ok(i) => store
                .upsert_file(
                    &i.key,
                    path,
                    i.size,
                    i.mtime_ms,
                    kind_in(path, true, guard::in_code_project_in(scopes, path))
                        .unwrap_or(KIND_IMAGE),
                )
                .is_ok(),
            Err(_) => false, // gone again before we got to it; its Deleted event follows
        }
    };
    for op in ops {
        let did = match op {
            StoreOp::Upsert { path } => upsert(store, path),
            StoreOp::RemovePath { path } => store.remove_path(path).unwrap_or(false),
            StoreOp::RemoveUnder { path } => store.remove_under(path).unwrap_or(0) > 0,
            StoreOp::RenamePath { old, new } => match store.rename_path(old, new) {
                Ok(true) => true,
                Ok(false) => upsert(store, new),
                Err(_) => false,
            },
            StoreOp::RenameUnder { old, new } => match store.rename_under(old, new) {
                Ok(0) => {
                    recrawl(new);
                    true
                }
                Ok(_) => true,
                Err(_) => false,
            },
        };
        changed += usize::from(did);
    }
    changed
}

/// Edits come in bursts (save, format, build, git, a hot log/csv/image rewritten every few
/// seconds): a changed file is re-read only once its path has been quiet this long. Without it
/// every intermediate write reset the row to pending and re-ran extraction and embedding.
pub const CHANGE_QUIET: Duration = Duration::from_secs(60);

/// Per-path "quiet since" bookkeeping for changed files of every kind. Pure: time is passed in.
#[derive(Debug, Default)]
pub struct ChangeDebounce {
    due: std::collections::HashMap<String, std::time::Instant>,
}

impl ChangeDebounce {
    /// A change to `path` at `now`: (re)start its quiet period.
    pub fn touch(&mut self, path: &str, now: std::time::Instant) {
        self.due.insert(path.to_lowercase(), now + CHANGE_QUIET);
    }
    pub fn cancel(&mut self, path: &str) {
        self.due.remove(&path.to_lowercase());
    }
    pub fn cancel_under(&mut self, dir: &str) {
        let d = format!("{}\\", dir.trim_end_matches('\\').to_lowercase());
        self.due.retain(|p, _| !p.starts_with(&d));
    }
    /// A folder renamed: held re-reads under `old` move to the same relative path under `new`.
    pub fn rename_under(&mut self, old: &str, new: &str) {
        let old_prefix = format!("{}\\", old.trim_end_matches('\\').to_lowercase());
        let new_root = new.trim_end_matches('\\');
        let mut moved = Vec::new();
        self.due.retain(|p, due| {
            if let Some(rest) = p.strip_prefix(&old_prefix) {
                moved.push((format!("{new_root}\\{rest}").to_lowercase(), *due));
                false
            } else {
                true
            }
        });
        for (p, due) in moved {
            self.due.insert(p, due);
        }
    }
    pub fn is_empty(&self) -> bool {
        self.due.is_empty()
    }
    /// Paths whose quiet period is over; they leave the table.
    pub fn take_due(&mut self, now: std::time::Instant) -> Vec<String> {
        let ready: Vec<String> = self
            .due
            .iter()
            .filter(|(_, t)| **t <= now)
            .map(|(p, _)| p.clone())
            .collect();
        for p in &ready {
            self.due.remove(p);
        }
        ready
    }
}

/// Split `ops` into what to apply now and upserts to hold back until the path is quiet. Every
/// upsert is held (code, documents, images, media — any file can be rewritten in a hot loop);
/// removals apply at once and cancel the held path; renames apply at once and move the held
/// re-read to the new path (for a folder rename, to the new folder).
pub fn defer_changes(ops: Vec<StoreOp>, deb: &mut ChangeDebounce, now: std::time::Instant) -> Vec<StoreOp> {
    let mut now_ops = Vec::new();
    for op in ops {
        match &op {
            StoreOp::Upsert { path } => deb.touch(path, now),
            StoreOp::RemovePath { path } => {
                deb.cancel(path);
                now_ops.push(op);
            }
            StoreOp::RemoveUnder { path } => {
                deb.cancel_under(path);
                now_ops.push(op);
            }
            StoreOp::RenamePath { old, new } => {
                // the row moves now, the re-read waits for quiet
                deb.cancel(old);
                deb.touch(new, now);
                now_ops.push(op);
            }
            StoreOp::RenameUnder { old, new } => {
                deb.rename_under(old, new);
                now_ops.push(op);
            }
        }
    }
    now_ops
}

const BACKOFF_START: Duration = Duration::from_secs(1);
const BACKOFF_MAX: Duration = Duration::from_secs(30);

/// Next reconnect delay (doubling, capped).
pub fn next_backoff(cur: Duration) -> Duration {
    (cur * 2).min(BACKOFF_MAX)
}

/// Thread body: connect, subscribe, apply events; reconnect with backoff; resubscribe when
/// the scopes change (noticed at the next event or poll tick).
pub fn run(t: Arc<Tier1>) {
    super::lower_thread_priority();
    let mut backoff = BACKOFF_START;
    let mut held = ChangeDebounce::default();
    loop {
        let snap = t.snapshot();
        let (scopes, gen) = (&snap.scopes, snap.gen);
        if scopes.include.is_empty() {
            std::thread::sleep(Duration::from_secs(2));
            continue;
        }
        let conn = match connect(PIPE_NAME, Duration::from_millis(500)) {
            Ok(c) => c,
            Err(_) => {
                std::thread::sleep(backoff);
                backoff = next_backoff(backoff);
                continue;
            }
        };
        let mut conn = conn;
        if write_message(
            &mut conn,
            &Request::Subscribe {
                id: 1,
                roots: scopes.include.clone(),
            },
        )
        .is_err()
        {
            std::thread::sleep(backoff);
            backoff = next_backoff(backoff);
            continue;
        }
        backoff = BACKOFF_START;
        // A reader thread owns the blocking pipe read; if we drop the receiver (scope change)
        // it exits at its next message, closing the connection.
        let (tx, rx) = mpsc::channel::<io::Result<Response>>();
        std::thread::spawn(move || {
            let mut conn = conn;
            loop {
                let r = read_message::<_, Response>(&mut conn);
                let stop = r.is_err();
                if tx.send(r).is_err() || stop {
                    return;
                }
            }
        });
        loop {
            match rx.recv_timeout(Duration::from_millis(500)) {
                Ok(Ok(Response::Change {
                    kind,
                    path,
                    old_path,
                    is_dir,
                })) => {
                    let ops = map_change(
                        scopes,
                        &snap.ignore,
                        snap.index_code,
                        kind,
                        &path,
                        old_path.as_deref(),
                        is_dir,
                    );
                    let ops = defer_changes(ops, &mut held, std::time::Instant::now());
                    if !ops.is_empty() {
                        t.apply_ops(&ops);
                    }
                }
                Ok(Ok(_)) => {} // Error / unrelated: ignore
                Ok(Err(_)) | Err(RecvTimeoutError::Disconnected) => break, // pipe closed: reconnect
                Err(RecvTimeoutError::Timeout) => {}
            }
            if !held.is_empty() {
                let due: Vec<StoreOp> = held
                    .take_due(std::time::Instant::now())
                    .into_iter()
                    .map(|path| StoreOp::Upsert { path })
                    .collect();
                if !due.is_empty() {
                    t.apply_ops(&due);
                }
            }
            if t.snapshot().gen != gen {
                break; // resubscribe with the new roots
            }
        }
    }
}

/// Read a change's file identity the way the crawl would: skip directories, reparse points,
/// hidden+system entries, cloud placeholders, and anything inside a directory the crawl never
/// enters. A change the crawl would not read never reaches the store.
pub fn probe_change(scopes: &Scopes, path: &str) -> io::Result<FileInfo> {
    if guard::under_skipped_dir(scopes, path) {
        return Err(io::Error::from(io::ErrorKind::Unsupported));
    }
    let i = file_info(Path::new(path))?;
    if skip_attrs(i.attrs) || guard::is_cloud_only(i.attrs) || i.attrs & ATTR_DIRECTORY != 0 {
        return Err(io::Error::from(io::ErrorKind::Unsupported));
    }
    Ok(i)
}

/// Real-world probe + recrawl wiring used by [`Tier1::apply_ops`].
pub fn real_apply(t: &Tier1, ops: &[StoreOp]) -> usize {
    let snap = t.snapshot();
    let recrawl = |dir: &str| {
        // The moved-in folder must itself be inside the real scopes (map_change checked that);
        // it is a subfolder of a chosen root, so a project folder there is gated.
        crawl_moved_in(
            &t.store,
            &snap.scopes,
            &snap.ignore,
            snap.index_code,
            Path::new(dir),
            &|| false,
        );
    };
    let ops = if snap.index_code {
        drop_gitignored(ops.to_vec(), &|p| {
            git::check_ignored(p).unwrap_or_else(|| gitignore::is_ignored(&snap.scopes.include, p))
        })
    } else {
        ops.to_vec()
    };
    let ops = &ops[..];
    let mut store = t.store.lock().unwrap_or_else(|e| e.into_inner());
    // Recrawl locks the store itself; run the store ops first, then the deferred crawls.
    let mut deferred: Vec<String> = Vec::new();
    // Same exclusions as the crawler (skip_attrs, cloud placeholders, skipped ancestor dirs,
    // directories).
    let probe = |p: &str| -> io::Result<FileInfo> { probe_change(&snap.scopes, p) };
    let n = apply_ops(&mut store, &snap.scopes, ops, &probe, &mut |d| {
        deferred.push(d.to_string())
    });
    drop(store);
    for d in deferred {
        recrawl(&d);
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;
    use winseek_store::{FileKey, IndexMeta};

    fn scopes() -> Scopes {
        Scopes {
            include: vec![r"C:\Pics".into()],
            exclude: vec![r"C:\Pics\private".into()],
            ..Default::default()
        }
    }

    fn map(kind: ChangeKind, path: &str, old: Option<&str>, dir: bool) -> Vec<StoreOp> {
        map_change(&scopes(), &Ignore::defaults(), false, kind, path, old, dir)
    }

    #[test]
    fn created_and_modified() {
        let up = vec![StoreOp::Upsert {
            path: r"C:\Pics\a.JPG".into(),
        }];
        assert_eq!(map(ChangeKind::Created, r"C:\Pics\a.JPG", None, false), up);
        assert_eq!(map(ChangeKind::Modified, r"C:\Pics\a.JPG", None, false), up);
        // unsupported, out of scope, excluded, directory
        assert!(map(ChangeKind::Created, r"C:\Pics\a.exe", None, false).is_empty());
        assert!(map(ChangeKind::Created, r"C:\Other\a.jpg", None, false).is_empty());
        assert!(map(ChangeKind::Created, r"C:\Pics\private\a.jpg", None, false).is_empty());
        assert!(map(ChangeKind::Created, r"C:\Pics\sub", None, true).is_empty());
        assert!(map(
            ChangeKind::Modified,
            r"C:\Pics\node_modules\a.jpg",
            None,
            false
        )
        .is_empty());
    }

    #[test]
    fn documents_always_and_code_only_with_the_opt_in() {
        let m = |idx: bool, p: &str| {
            map_change(
                &scopes(),
                &Ignore::defaults(),
                idx,
                ChangeKind::Created,
                p,
                None,
                false,
            )
        };
        assert_eq!(
            m(false, r"C:\Pics\n.docx"),
            vec![StoreOp::Upsert {
                path: r"C:\Pics\n.docx".into()
            }]
        );
        assert!(m(false, r"C:\Pics\lib.rs").is_empty());
        assert_eq!(
            m(true, r"C:\Pics\lib.rs"),
            vec![StoreOp::Upsert {
                path: r"C:\Pics\lib.rs".into()
            }]
        );
        assert!(m(true, r"C:\Pics\private\lib.rs").is_empty());
        // opt-in off: a renamed code file drops out
        let r = map_change(
            &scopes(),
            &Ignore::defaults(),
            false,
            ChangeKind::Renamed,
            r"C:\Pics\b.rs",
            Some(r"C:\Pics\a.rs"),
            false,
        );
        assert_eq!(
            r,
            vec![StoreOp::RemovePath {
                path: r"C:\Pics\a.rs".into()
            }]
        );
    }

    #[test]
    fn gitignored_code_is_dropped_but_documents_and_removals_are_not() {
        let ops = vec![
            StoreOp::Upsert {
                path: r"C:\Pics\gen\a.rs".into(),
            },
            StoreOp::Upsert {
                path: r"C:\Pics\gen\a.docx".into(),
            },
            StoreOp::Upsert {
                path: r"C:\Pics\ok.rs".into(),
            },
            StoreOp::RenamePath {
                old: r"C:\Pics\x.rs".into(),
                new: r"C:\Pics\gen\x.rs".into(),
            },
            StoreOp::RemovePath {
                path: r"C:\Pics\gen\gone.rs".into(),
            },
        ];
        let out = drop_gitignored(ops, &|p| p.contains("gen"));
        assert_eq!(
            out,
            vec![
                StoreOp::Upsert {
                    path: r"C:\Pics\gen\a.docx".into()
                },
                StoreOp::Upsert {
                    path: r"C:\Pics\ok.rs".into()
                },
                StoreOp::RemovePath {
                    path: r"C:\Pics\x.rs".into()
                },
                StoreOp::RemovePath {
                    path: r"C:\Pics\gen\gone.rs".into()
                },
            ]
        );
    }

    #[test]
    fn deleted_file_and_dir() {
        assert_eq!(
            map(ChangeKind::Deleted, r"C:\Pics\a.jpg", None, false),
            vec![StoreOp::RemovePath {
                path: r"C:\Pics\a.jpg".into()
            }]
        );
        assert_eq!(
            map(ChangeKind::Deleted, r"C:\Pics\sub", None, true),
            vec![StoreOp::RemoveUnder {
                path: r"C:\Pics\sub".into()
            }]
        );
        // deletes are not scope-filtered
        assert_eq!(
            map(ChangeKind::Deleted, r"C:\Gone\a.png", None, false).len(),
            1
        );
    }

    #[test]
    fn renamed_file() {
        assert_eq!(
            map(
                ChangeKind::Renamed,
                r"C:\Pics\b.jpg",
                Some(r"C:\Pics\a.jpg"),
                false
            ),
            vec![StoreOp::RenamePath {
                old: r"C:\Pics\a.jpg".into(),
                new: r"C:\Pics\b.jpg".into()
            }]
        );
        // moved out of scope / renamed to unsupported ext -> remove the old row
        for new in [
            r"C:\Elsewhere\b.jpg",
            r"C:\Pics\b.tmp",
            r"C:\Pics\private\b.jpg",
        ] {
            assert_eq!(
                map(ChangeKind::Renamed, new, Some(r"C:\Pics\a.jpg"), false),
                vec![StoreOp::RemovePath {
                    path: r"C:\Pics\a.jpg".into()
                }],
                "{new}"
            );
        }
        // no old path: behaves like Created
        assert_eq!(
            map(ChangeKind::Renamed, r"C:\Pics\n.jpg", None, false),
            vec![StoreOp::Upsert {
                path: r"C:\Pics\n.jpg".into()
            }]
        );
    }

    #[test]
    fn renamed_dir() {
        assert_eq!(
            map(
                ChangeKind::Renamed,
                r"C:\Pics\new",
                Some(r"C:\Pics\old"),
                true
            ),
            vec![StoreOp::RenameUnder {
                old: r"C:\Pics\old".into(),
                new: r"C:\Pics\new".into()
            }]
        );
        assert_eq!(
            map(ChangeKind::Renamed, r"D:\away", Some(r"C:\Pics\old"), true),
            vec![StoreOp::RemoveUnder {
                path: r"C:\Pics\old".into()
            }]
        );
    }

    #[test]
    fn chosen_root_is_read_whole_and_a_project_folder_inside_it_is_gated() {
        let d = crate::tier1::test_tmp();
        let root = d.path().join("notes");
        let nested = root.join("repo");
        let git_only = root.join("pics");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::create_dir_all(&git_only).unwrap();
        // The chosen folder holds project markers itself.
        std::fs::write(root.join("package.json"), b"{}").unwrap();
        std::fs::write(root.join(".git"), b"gitdir: x").unwrap();
        std::fs::write(root.join("todo.docx"), b"x").unwrap();
        std::fs::write(root.join("main.rs"), b"fn main(){}").unwrap();
        // A .git-only subfolder is not a code project.
        std::fs::write(git_only.join(".git"), b"gitdir: x").unwrap();
        std::fs::write(git_only.join("trip.jpg"), b"x").unwrap();
        // A real project folder inside the chosen root is gated.
        std::fs::write(nested.join("Cargo.toml"), b"[package]").unwrap();
        std::fs::write(nested.join("design.docx"), b"x").unwrap();
        std::fs::write(nested.join("main.rs"), b"fn main(){}").unwrap();
        std::fs::write(nested.join("shot.png"), b"x").unwrap();
        let scopes = Scopes {
            include: vec![root.to_string_lossy().into_owned()],
            ..Default::default()
        };
        let m = |idx: bool, p: &std::path::Path| {
            map_change(
                &scopes,
                &Ignore::new::<&str>(&[]),
                idx,
                ChangeKind::Created,
                &p.to_string_lossy(),
                None,
                false,
            )
        };
        let up = |p: &std::path::Path| {
            vec![StoreOp::Upsert {
                path: p.to_string_lossy().into_owned(),
            }]
        };
        // Documents in the chosen root are wanted even with its markers and code search off.
        assert_eq!(m(false, &root.join("todo.docx")), up(&root.join("todo.docx")));
        // A .git-only folder is not gated.
        assert_eq!(
            m(false, &git_only.join("trip.jpg")),
            up(&git_only.join("trip.jpg"))
        );
        // The nested project skips its documents/photos unless code search is on...
        assert!(m(false, &nested.join("design.docx")).is_empty());
        assert_eq!(
            m(true, &nested.join("main.rs")),
            up(&nested.join("main.rs"))
        );
        // ...and in a project only screenshots are image content.
        assert!(m(false, &nested.join("shot.png")).is_empty());
        // Code files at the chosen root follow index_code like any other folder.
        assert!(m(false, &root.join("main.rs")).is_empty());
        assert_eq!(m(true, &root.join("main.rs")), up(&root.join("main.rs")));
        // Outside the include roots nothing is wanted.
        assert!(m(false, &d.path().join("other").join("a.jpg")).is_empty());
    }

    fn store() -> Store {
        let m = IndexMeta {
            model_id: "t".into(),
            llama_build: "b".into(),
            quant: "q".into(),
            image_budget: 280,
            dims: 4,
        };
        Store::open_in_memory(&m).unwrap()
    }

    fn fake_probe(path: &str) -> io::Result<FileInfo> {
        if path.contains("gone") {
            return Err(io::Error::from(io::ErrorKind::NotFound));
        }
        let frn = path.bytes().map(u64::from).sum::<u64>();
        Ok(FileInfo {
            key: FileKey {
                vol_guid: "{v}".into(),
                frn,
            },
            size: 5,
            mtime_ms: 1,
            attrs: 0,
        })
    }

    #[test]
    fn apply_ops_against_store() {
        let mut s = store();
        let mut deferred = Vec::new();
        let run = |s: &mut Store, ops: Vec<StoreOp>, d: &mut Vec<String>| {
            apply_ops(s, &scopes(), &ops, &fake_probe, &mut |p| {
                d.push(p.to_string())
            })
        };
        assert_eq!(
            run(
                &mut s,
                vec![StoreOp::Upsert {
                    path: r"C:\Pics\a.jpg".into()
                }],
                &mut deferred
            ),
            1
        );
        assert_eq!(
            run(
                &mut s,
                vec![StoreOp::Upsert {
                    path: r"C:\Pics\gone.jpg".into()
                }],
                &mut deferred
            ),
            0
        );
        assert_eq!(s.stats().unwrap().files, 1);
        // rename of a known file keeps one row
        run(
            &mut s,
            vec![StoreOp::RenamePath {
                old: r"C:\Pics\a.jpg".into(),
                new: r"C:\Pics\b.jpg".into(),
            }],
            &mut deferred,
        );
        assert_eq!(s.next_pending(5).unwrap()[0].path, r"C:\Pics\b.jpg");
        assert_eq!(s.stats().unwrap().files, 1);
        // rename of an unknown file (moved into scope) upserts
        run(
            &mut s,
            vec![StoreOp::RenamePath {
                old: r"C:\Out\x.jpg".into(),
                new: r"C:\Pics\x.jpg".into(),
            }],
            &mut deferred,
        );
        assert_eq!(s.stats().unwrap().files, 2);
        // folder rename moves rows; unknown folder requests a crawl
        run(
            &mut s,
            vec![StoreOp::RenameUnder {
                old: r"C:\Pics".into(),
                new: r"C:\Pix".into(),
            }],
            &mut deferred,
        );
        assert!(s
            .next_pending(5)
            .unwrap()
            .iter()
            .all(|f| f.path.starts_with(r"C:\Pix\")));
        assert!(deferred.is_empty());
        run(
            &mut s,
            vec![StoreOp::RenameUnder {
                old: r"C:\Nowhere".into(),
                new: r"C:\Pix\in".into(),
            }],
            &mut deferred,
        );
        assert_eq!(deferred, [r"C:\Pix\in"]);
        // deletes
        assert_eq!(
            run(
                &mut s,
                vec![StoreOp::RemovePath {
                    path: r"C:\Pix\b.jpg".into()
                }],
                &mut deferred
            ),
            1
        );
        assert_eq!(
            run(
                &mut s,
                vec![StoreOp::RemoveUnder {
                    path: r"C:\Pix".into()
                }],
                &mut deferred
            ),
            1
        );
        assert_eq!(s.stats().unwrap().files, 0);
    }

    #[test]
    fn edits_of_every_kind_wait_for_a_quiet_minute_and_removals_cancel_them() {
        use std::time::Instant;
        let t0 = Instant::now();
        let mut deb = ChangeDebounce::default();
        let up = |p: &str| StoreOp::Upsert { path: p.into() };
        // A burst of saves: code, documents and images are all held.
        let now_ops = defer_changes(
            vec![up(r"C:\p\a.rs"), up(r"C:\p\n.docx"), up(r"C:\p\photo.jpg")],
            &mut deb,
            t0,
        );
        assert!(
            now_ops.is_empty(),
            "every upsert waits for its path to be quiet"
        );
        assert!(deb
            .take_due(t0 + CHANGE_QUIET - Duration::from_secs(1))
            .is_empty());
        // A second save to the document restarts only its clock.
        defer_changes(
            vec![up(r"C:\P\N.DOCX")],
            &mut deb,
            t0 + Duration::from_secs(50),
        );
        let mut due = deb.take_due(t0 + CHANGE_QUIET);
        due.sort();
        assert_eq!(due, [r"c:\p\a.rs", r"c:\p\photo.jpg"]);
        assert_eq!(
            deb.take_due(t0 + Duration::from_secs(50) + CHANGE_QUIET),
            [r"c:\p\n.docx"]
        );
        assert!(deb.is_empty());
        // Deleting (or moving away) a held file drops it; folders too.
        defer_changes(
            vec![up(r"C:\p\b.jpg"), up(r"C:\p\sub\c.txt")],
            &mut deb,
            t0,
        );
        let ops = defer_changes(
            vec![
                StoreOp::RemovePath {
                    path: r"C:\p\b.jpg".into(),
                },
                StoreOp::RemoveUnder {
                    path: r"C:\p\sub".into(),
                },
            ],
            &mut deb,
            t0,
        );
        assert_eq!(ops.len(), 2, "removals are never delayed");
        assert!(deb.is_empty());
        // A rename applies now, cancels the old held path and holds a re-read of the new one.
        defer_changes(vec![up(r"C:\p\x.jpg")], &mut deb, t0);
        let ops = defer_changes(
            vec![StoreOp::RenamePath {
                old: r"C:\p\x.jpg".into(),
                new: r"C:\p\y.jpg".into(),
            }],
            &mut deb,
            t0,
        );
        assert_eq!(ops.len(), 1, "the rename itself applies now");
        assert_eq!(deb.take_due(t0 + CHANGE_QUIET), [r"c:\p\y.jpg"]);
        // A folder rename moves held upserts to the new folder instead of dropping them.
        defer_changes(
            vec![up(r"C:\p\old\a.jpg"), up(r"C:\p\other\b.jpg")],
            &mut deb,
            t0,
        );
        let ops = defer_changes(
            vec![StoreOp::RenameUnder {
                old: r"C:\p\old".into(),
                new: r"C:\p\new".into(),
            }],
            &mut deb,
            t0,
        );
        assert_eq!(ops.len(), 1);
        let mut due = deb.take_due(t0 + CHANGE_QUIET);
        due.sort();
        assert_eq!(due, [r"c:\p\new\a.jpg", r"c:\p\other\b.jpg"]);
    }

    #[test]
    fn feed_probe_skips_files_the_crawl_would_not_read() {
        use std::os::windows::ffi::OsStrExt;
        use windows::core::PCWSTR;
        use windows::Win32::Storage::FileSystem::{
            SetFileAttributesW, FILE_ATTRIBUTE_OFFLINE, FILE_FLAGS_AND_ATTRIBUTES,
        };
        fn set_attrs(p: &std::path::Path, attrs: u32) {
            let wide: Vec<u16> = p
                .as_os_str()
                .encode_wide()
                .chain(std::iter::once(0))
                .collect();
            let r = unsafe {
                SetFileAttributesW(PCWSTR(wide.as_ptr()), FILE_FLAGS_AND_ATTRIBUTES(attrs))
            };
            assert!(r.is_ok(), "SetFileAttributesW({attrs:#x}): {r:?}");
        }
        let d = crate::tier1::test_tmp();
        let root = d.path();
        let scopes = Scopes {
            include: vec![root.to_string_lossy().into_owned()],
            ..Default::default()
        };
        let normal = root.join("normal.txt");
        std::fs::write(&normal, b"hello").unwrap();
        assert!(probe_change(&scopes, &normal.to_string_lossy()).is_ok());
        // A hidden+system file is skipped like the crawler skips it.
        let hidden = root.join("hidden.txt");
        std::fs::write(&hidden, b"x").unwrap();
        let hs = crate::tier1::identity::ATTR_HIDDEN | crate::tier1::identity::ATTR_SYSTEM;
        set_attrs(&hidden, hs);
        assert!(probe_change(&scopes, &hidden.to_string_lossy()).is_err());
        // A file inside a hidden+system folder is skipped too (the crawl never enters it).
        let dir = root.join("secretdir");
        let inner = dir.join("inside.txt");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&inner, b"x").unwrap();
        set_attrs(&dir, hs);
        assert!(probe_change(&scopes, &inner.to_string_lossy()).is_err());
        // Cloud placeholders are skipped before any read.
        let cloud = root.join("cloud.txt");
        std::fs::write(&cloud, b"x").unwrap();
        let cur = {
            use std::os::windows::fs::MetadataExt;
            std::fs::metadata(&cloud).unwrap().file_attributes()
        };
        set_attrs(&cloud, cur | FILE_ATTRIBUTE_OFFLINE.0);
        assert!(probe_change(&scopes, &cloud.to_string_lossy()).is_err());
        // A directory itself is never a file change.
        assert!(probe_change(&scopes, &dir.to_string_lossy()).is_err());
        // A normal file in a normal subfolder still probes fine.
        let sub = root.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        let ok_sub = sub.join("more.txt");
        std::fs::write(&ok_sub, b"x").unwrap();
        assert!(probe_change(&scopes, &ok_sub.to_string_lossy()).is_ok());
        // Reset attributes so cleanup does not have to fight them.
        set_attrs(&hidden, 0x80);
        set_attrs(&dir, 0x10);
        set_attrs(&cloud, cur);
    }

    #[test]
    fn feed_probe_skips_cache_directories_with_a_valid_tag() {
        let d = crate::tier1::test_tmp();
        let root = d.path();
        let scopes = Scopes {
            include: vec![root.to_string_lossy().into_owned()],
            ..Default::default()
        };
        let mut sig = winseek_folder::CACHEDIR_SIGNATURE.to_vec();
        sig.extend_from_slice(b"\n# cache\n");
        let cache = root.join("cache");
        std::fs::create_dir_all(&cache).unwrap();
        std::fs::write(cache.join("CACHEDIR.TAG"), &sig).unwrap();
        let inside = cache.join("a.txt");
        std::fs::write(&inside, b"x").unwrap();
        assert!(probe_change(&scopes, &inside.to_string_lossy()).is_err());
        // An ordinary (non-signature) CACHEDIR.TAG does not hide its folder.
        let ordinary = root.join("ordinary");
        std::fs::create_dir_all(&ordinary).unwrap();
        std::fs::write(ordinary.join("CACHEDIR.TAG"), b"not a cache tag").unwrap();
        let kept = ordinary.join("b.txt");
        std::fs::write(&kept, b"x").unwrap();
        assert!(probe_change(&scopes, &kept.to_string_lossy()).is_ok());
        // A chosen root that is itself a cache directory is hidden too.
        let root_scopes = Scopes {
            include: vec![cache.to_string_lossy().into_owned()],
            ..Default::default()
        };
        assert!(probe_change(&root_scopes, &inside.to_string_lossy()).is_err());
    }

    #[test]
    fn backoff_doubles_and_caps() {
        let mut b = BACKOFF_START;
        let mut seq = vec![];
        for _ in 0..7 {
            seq.push(b.as_secs());
            b = next_backoff(b);
        }
        assert_eq!(seq, [1, 2, 4, 8, 16, 30, 30]);
    }
}
