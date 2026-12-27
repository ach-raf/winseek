//! Initial / re-scope crawl: walk the include roots and queue supported files (images, Office /
//! text documents and, when opted in, source code).
//!
//! Skips reparse points (junctions, symlinks, OneDrive placeholders - reading those could
//! trigger a cloud download), hidden+system entries and anything `in_scope_with` rejects.

use std::path::Path;
use std::sync::Mutex;

use winseek_store::{in_scope_with, Ignore, Scopes, Store};

use super::git::RepoCtx;
use super::gitignore::Chain;
use super::guard;
use super::identity::{file_info, ATTR_DIRECTORY, ATTR_HIDDEN, ATTR_REPARSE_POINT, ATTR_SYSTEM};

pub const KIND_IMAGE: &str = "image";
/// Office / OpenDocument / plain text / RTF (and legacy Office, which is recorded as skipped).
pub const KIND_DOC: &str = "doc";
/// PDF documents (pdfium text layer, scans rendered + OCR-ed).
pub const KIND_PDF: &str = "pdf";
/// Source code; only crawled when the `index_code` setting is on.
pub const KIND_CODE: &str = "code";
/// Audio files: ~30 s windows embedded from the waveform (needs the ffmpeg sidecar).
pub const KIND_AUDIO: &str = "audio";
/// Video files: one frame per shot plus the soundtrack windows (needs the ffmpeg sidecar).
pub const KIND_VIDEO: &str = "video";
const AUDIO_EXTS: &[&str] = &[
    "mp3", "wav", "flac", "m4a", "aac", "ogg", "oga", "opus", "wma",
];
// No `ts` (TypeScript wins that extension).
const VIDEO_EXTS: &[&str] = &[
    "mp4", "m4v", "mkv", "mov", "avi", "webm", "wmv", "flv", "mpg", "mpeg", "mts", "m2ts",
];
const IMAGE_EXTS: &[&str] = &["jpg", "jpeg", "png", "webp", "bmp", "gif", "heic", "heif"];
const DOC_EXTS: &[&str] = &[
    "docx", "docm", "dotx", "dotm", "xlsx", "xlsm", "xltx", "xltm", "pptx", "pptm", "ppsx", "potx",
    "odt", "ott", "ods", "ots", "odp", "otp", "doc", "dot", "xls", "xlt", "ppt", "pps", "pot",
    "rtf", "txt", "md", "markdown", "csv", "tsv", "log",
    // SVG drawings are indexed by their visible text.
    "svg",
];
const CODE_EXTS: &[&str] = &[
    "rs", "py", "pyi", "js", "jsx", "mjs", "cjs", "ts", "tsx", "java", "kt", "kts", "scala", "c",
    "h", "cc", "cpp", "cxx", "hpp", "hh", "cs", "go", "rb", "php", "swift", "m", "mm", "dart",
    "lua", "r", "jl", "ex", "exs", "erl", "hs", "ml", "clj", "sh", "bash", "zsh", "ps1", "psm1",
    "bat", "cmd", "sql", "html", "htm", "css", "scss", "sass", "less", "vue", "svelte", "json",
    "toml", "yaml", "yml", "xml", "ini", "cfg", "gradle", "cmake", "proto", "graphql", "tf",
    "ipynb",
    // DigUp's source coverage (Rules.sourceExtensions): shader / GPU / hardware description,
    // build and template languages, more scripting languages.
    "pyx", "hxx", "cts", "groovy", "fs", "fish", "pl", "pm", "astro", "gql", "hcl", "nix", "zig",
    "cljs", "elm", "mli", "vim", "el", "lisp", "asm", "s", "metal", "glsl", "hlsl", "wgsl", "cu",
    "cuh", "ino", "v", "sv", "tex", "mk",
];
/// Prose that lives next to code; it joins the code index when its folder is a code project.
const CODE_PROSE_EXTS: &[&str] = &["md", "markdown", "txt", "rst", "adoc", "org", "typ"];

/// Build files known by their name alone (DigUp `codeFileNames`): no extension to match, and
/// among the first things a developer looks for. Compared lower-cased; `Dockerfile.` also
/// matches the flavour variants (`Dockerfile.dev`).
const CODE_FILE_NAMES: &[&str] = &[
    "makefile",
    "gnumakefile",
    "dockerfile",
    "containerfile",
    "justfile",
    "rakefile",
    "gemfile",
    "podfile",
    "brewfile",
    "procfile",
    "vagrantfile",
    "jenkinsfile",
];

/// True for a file that belongs to the code index by its name alone.
pub fn is_code_name(path: &str) -> bool {
    let name = Path::new(path)
        .file_name()
        .map(|n| n.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    name.starts_with("dockerfile.") || CODE_FILE_NAMES.contains(&name.as_str())
}

/// True for the image formats the worker can decode.
pub fn is_supported_image(path: &str) -> bool {
    Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| IMAGE_EXTS.iter().any(|x| e.eq_ignore_ascii_case(x)))
}

fn ext_in(path: &str, list: &[&str]) -> bool {
    Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| list.iter().any(|x| e.eq_ignore_ascii_case(x)))
}

/// Which Tier 1 reader a path belongs to: `image`, `pdf`, `doc`, or `code` (only when `index_code`).
/// Source files that are minified / generated / vendored / secret-looking are never `code`.
pub fn kind_of(path: &str, index_code: bool) -> Option<&'static str> {
    if guard::is_temp_name(path) {
        None
    } else if is_supported_image(path) {
        Some(KIND_IMAGE)
    } else if ext_in(path, &["pdf"]) {
        Some(KIND_PDF)
    } else if ext_in(path, DOC_EXTS) {
        Some(KIND_DOC)
    } else if ext_in(path, VIDEO_EXTS) {
        Some(KIND_VIDEO)
    } else if ext_in(path, AUDIO_EXTS) {
        Some(KIND_AUDIO)
    } else if index_code
        && (ext_in(path, CODE_EXTS) || is_code_name(path))
        && !guard::skip_code_file(path)
    {
        Some(KIND_CODE)
    } else {
        None
    }
}

/// [`kind_of`] knowing whether the file sits inside a code project.
///
/// In a project only screenshots are read (their text is the point; photos and documents there
/// are build assets), and only with `index_code` is anything else read: source, notebooks and the
/// project's prose go to the separate code index. Outside a project nothing changes.
pub fn kind_in(path: &str, index_code: bool, in_project: bool) -> Option<&'static str> {
    if !in_project {
        return kind_of(path, index_code);
    }
    if is_supported_image(path) {
        return super::ocr::is_screenshot(path, None, None).then_some(KIND_IMAGE);
    }
    if !index_code || guard::skip_code_file(path) {
        return None;
    }
    (ext_in(path, CODE_EXTS) || ext_in(path, CODE_PROSE_EXTS) || is_code_name(path))
        .then_some(KIND_CODE)
}

/// Entries the crawler never looks at.
pub fn skip_attrs(attrs: u32) -> bool {
    attrs & ATTR_REPARSE_POINT != 0
        || attrs & (ATTR_HIDDEN | ATTR_SYSTEM) == (ATTR_HIDDEN | ATTR_SYSTEM)
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct CrawlStats {
    pub dirs: u64,
    pub files_seen: u64,
    pub upserted: u64,
    pub errors: u64,
}

/// Normalize one include root: strip trailing separators, keep `C:\` as the drive root.
fn include_root_path(r: &str) -> std::path::PathBuf {
    let mut p = std::path::PathBuf::from(r.trim_end_matches(['\\', '/']));
    // `C:` alone means the drive's current directory; keep the trailing slash for drive roots.
    if p.as_os_str().len() == 2 && p.to_string_lossy().ends_with(':') {
        p.push("\\");
    }
    p
}

/// Walk every include root. `stop` is polled per entry (return true to abort).
///
/// With `index_code`, source files are queued too, minus whatever the `.gitignore` files between
/// the include root and the file ignore.
///
/// Each include root is chosen by the user and is indexed whole regardless of project markers:
/// only project folders found inside it are gated ([`kind_in`]). The feed's
/// [`crawl_moved_in`] treats a moved-in folder as a subfolder instead.
pub fn crawl(
    store: &Mutex<Store>,
    scopes: &Scopes,
    ignore: &Ignore,
    index_code: bool,
    stop: &dyn Fn() -> bool,
) -> CrawlStats {
    let roots: Vec<(std::path::PathBuf, bool)> = scopes
        .include
        .iter()
        .map(|r| (include_root_path(r), true))
        .collect();
    crawl_roots(store, scopes, ignore, index_code, stop, roots)
}

/// Walk one moved-in folder as a subfolder of the real scopes: it is not a chosen root, so if
/// the folder itself is a project folder its content is gated like any nested project.
pub fn crawl_moved_in(
    store: &Mutex<Store>,
    scopes: &Scopes,
    ignore: &Ignore,
    index_code: bool,
    dir: &Path,
    stop: &dyn Fn() -> bool,
) -> CrawlStats {
    crawl_roots(
        store,
        scopes,
        ignore,
        index_code,
        stop,
        vec![(dir.to_path_buf(), false)],
    )
}

fn crawl_roots(
    store: &Mutex<Store>,
    scopes: &Scopes,
    ignore: &Ignore,
    index_code: bool,
    stop: &dyn Fn() -> bool,
    roots: Vec<(std::path::PathBuf, bool)>,
) -> CrawlStats {
    let mut st = CrawlStats::default();
    // (directory, .gitignore chain, inside a code project, is a top-of-walk root, is a chosen
    // include root, repo context)
    let mut stack: Vec<(std::path::PathBuf, Chain, bool, bool, bool, RepoCtx)> = roots
        .into_iter()
        .map(|(p, is_chosen)| {
            // A root inside a repo (the include root below the repo root) inherits its rules.
            let repo = if index_code {
                RepoCtx::for_root(&p)
            } else {
                RepoCtx::Outside
            };
            // The chosen root starts outside the project restriction; the walk checks project
            // markers on its subdirectories only.
            (p, Chain::default(), false, true, is_chosen, repo)
        })
        .collect();
    while let Some((dir, parent_chain, parent_in_project, is_top, is_chosen, parent_repo)) =
        stack.pop()
    {
        if stop() {
            break;
        }
        // A directory tagged with a valid CACHEDIR.TAG is cache: skip it and its whole subtree.
        if winseek_folder::is_cache_dir(&dir) {
            continue;
        }
        let chain = if index_code {
            parent_chain.descend(&dir)
        } else {
            parent_chain
        };
        // A directory holding .git starts its own repository (nested repos, submodules,
        // worktrees); otherwise the walk carries the enclosing one.
        let repo = if index_code {
            RepoCtx::descend(&dir, &parent_repo)
        } else {
            parent_repo
        };
        let Ok(rd) = std::fs::read_dir(&dir) else {
            st.errors += 1;
            continue;
        };
        st.dirs += 1;
        use std::os::windows::fs::MetadataExt;
        // One pass over the directory: entry names first (project marker, dataset shape), then the work.
        let mut entries: Vec<(std::path::PathBuf, u32)> = Vec::new();
        for entry in rd.flatten() {
            if stop() {
                return st;
            }
            match entry.metadata() {
                Ok(md) => entries.push((entry.path(), md.file_attributes())),
                Err(_) => st.errors += 1,
            }
        }
        let name_of = |p: &std::path::Path| {
            p.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
        };
        let (mut files, mut dirs, mut all): (Vec<String>, Vec<String>, Vec<String>) =
            (vec![], vec![], vec![]);
        for (p, attrs) in &entries {
            let n = name_of(p);
            all.push(n.clone());
            if attrs & ATTR_DIRECTORY != 0 {
                dirs.push(n);
            } else {
                files.push(n);
            }
        }
        // Dataset folders are noise; a root the user chose explicitly is exempt (like the ignore list).
        if !is_top && guard::looks_like_dataset(&name_of(&dir), &files, &dirs) {
            continue;
        }
        // The chosen root is exempt from the project markers; a project folder found inside it
        // (or the moved-in folder of a recrawl) gates its content and descendants.
        let in_project = !is_chosen && (parent_in_project || guard::is_project_root(&all));
        for (path, attrs) in entries {
            if stop() {
                return st;
            }
            if skip_attrs(attrs) || guard::is_cloud_only(attrs) {
                continue;
            }
            let ps = path.to_string_lossy();
            if attrs & ATTR_DIRECTORY != 0 {
                if in_scope_with(scopes, ignore, &ps) {
                    stack.push((path, chain.clone(), in_project, false, false, repo.clone()));
                }
                continue;
            }
            let Some(kind) = kind_in(&ps, index_code, in_project) else {
                continue;
            };
            if !in_scope_with(scopes, ignore, &ps)
                || (kind == KIND_CODE && repo.excludes(&ps, || chain.ignored(&ps, false)))
            {
                continue;
            }
            st.files_seen += 1;
            match file_info(&path) {
                Ok(info) => {
                    let r = store.lock().unwrap_or_else(|e| e.into_inner()).upsert_file(
                        &info.key,
                        &ps,
                        info.size,
                        info.mtime_ms,
                        kind,
                    );
                    match r {
                        Ok(_) => st.upserted += 1,
                        Err(_) => st.errors += 1,
                    }
                }
                Err(_) => st.errors += 1,
            }
        }
    }
    st
}

/// Skip reasons worth a second look later: the file may have been hydrated / the codec installed.
pub const RETRY_SKIPS: &[&str] = &["cloud_only", "no_heic_codec", "still_writing"];

/// Remove rows indexed before the current rules existed: out of scope or hard-denied, not readable
/// under the code-project rules, or inside a dataset-looking folder. Returns the rows removed.
/// Nothing is purged when there is no include root (a transient empty scope must not wipe the index).
pub fn purge_stale(
    store: &Mutex<Store>,
    scopes: &Scopes,
    ignore: &Ignore,
    index_code: bool,
) -> usize {
    use std::collections::HashMap;
    if scopes.include.is_empty() {
        return 0;
    }
    let rows = store
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .all_file_paths()
        .unwrap_or_default();
    let parent_of = |p: &str| {
        p.rsplit_once('\\')
            .map(|x| x.0.to_string())
            .unwrap_or_default()
    };
    let mut per_dir: HashMap<String, usize> = HashMap::new();
    for (p, _) in &rows {
        *per_dir.entry(parent_of(p).to_lowercase()).or_default() += 1;
    }
    let roots: Vec<String> = scopes
        .include
        .iter()
        .map(|r| r.trim_end_matches(['\\', '/']).to_lowercase())
        .collect();
    let mut dataset: HashMap<String, bool> = HashMap::new();
    let mut project: HashMap<String, bool> = HashMap::new();
    let mut gone: Vec<String> = Vec::new();
    for (path, kind) in &rows {
        let dir = parent_of(path).to_lowercase();
        let in_project = *project
            .entry(dir.clone())
            .or_insert_with(|| guard::in_code_project_in(scopes, path));
        let mut drop_it = guard::under_cache_dir(scopes, path)
            || !in_scope_with(scopes, ignore, path)
            || (kind != KIND_CODE && kind_in(path, index_code, in_project).is_none());
        if !drop_it && kind == KIND_IMAGE && per_dir[&dir] >= 20 && !roots.contains(&dir) {
            drop_it = *dataset
                .entry(dir.clone())
                .or_insert_with(|| dir_is_dataset(&parent_of(path)));
        }
        if !drop_it && kind == KIND_CODE {
            drop_it = !index_code || kind_in(path, true, in_project) != Some(KIND_CODE);
        }
        if drop_it {
            gone.push(path.clone());
        }
    }
    let mut s = store.lock().unwrap_or_else(|e| e.into_inner());
    gone.iter()
        .filter(|p| s.remove_path(p).unwrap_or(false))
        .count()
}

fn dir_is_dataset(dir: &str) -> bool {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return false;
    };
    let (mut files, mut dirs) = (Vec::new(), Vec::new());
    for e in rd.flatten() {
        let n = e.file_name().to_string_lossy().into_owned();
        if e.file_type().is_ok_and(|t| t.is_dir()) {
            dirs.push(n);
        } else {
            files.push(n);
        }
    }
    let name = dir.rsplit('\\').next().unwrap_or(dir);
    guard::looks_like_dataset(name, &files, &dirs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use winseek_store::IndexMeta;

    fn store() -> Mutex<Store> {
        let m = IndexMeta {
            model_id: "t".into(),
            llama_build: "b".into(),
            quant: "q".into(),
            image_budget: 280,
            dims: 4,
        };
        Mutex::new(Store::open_in_memory(&m).unwrap())
    }

    fn paths(s: &Mutex<Store>) -> Vec<String> {
        let mut p: Vec<String> = s
            .lock()
            .unwrap()
            .next_pending(5000)
            .unwrap()
            .into_iter()
            .map(|f| f.path)
            .collect();
        p.sort();
        p
    }

    #[test]
    fn supported_extensions() {
        for ok in [
            "a.JPG",
            "a.jpeg",
            "x.png",
            "x.WebP",
            "b.bmp",
            "c.gif",
            "p.HEIC",
            "p.heif",
            r"C:\d.e\f.Png",
        ] {
            assert!(is_supported_image(ok), "{ok}");
        }
        for no in ["a.txt", "png", "a.jpg.bak", "a.heic.bak", "a."] {
            assert!(!is_supported_image(no), "{no}");
        }
    }

    #[test]
    fn attr_skipping() {
        assert!(skip_attrs(ATTR_REPARSE_POINT));
        assert!(skip_attrs(ATTR_HIDDEN | ATTR_SYSTEM));
        assert!(!skip_attrs(ATTR_HIDDEN));
        assert!(!skip_attrs(ATTR_SYSTEM));
        assert!(!skip_attrs(0x20));
    }

    #[test]
    fn crawl_respects_scope_and_extensions() {
        let d = crate::tier1::test_tmp();
        let r = d.path();
        for f in [
            "a.jpg",
            "b.exe",
            "sub/c.PNG",
            "sub/deep/d.gif",
            "skip/e.jpg",
            "node_modules/f.jpg",
            "g.heic",
        ] {
            let p = r.join(f);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, b"x").unwrap();
        }
        let scopes = Scopes {
            include: vec![r.to_string_lossy().into_owned()],
            exclude: vec![r.join("skip").to_string_lossy().into_owned()],
            ..Default::default()
        };
        let s = store();
        let st = crawl(&s, &scopes, &Ignore::defaults(), false, &|| false);
        assert_eq!(st.upserted, 4, "{st:?}");
        let got: Vec<String> = paths(&s)
            .into_iter()
            .map(|p| p.strip_prefix(&*r.to_string_lossy()).unwrap().to_string())
            .collect();
        assert_eq!(
            got,
            [r"\a.jpg", r"\g.heic", r"\sub\c.PNG", r"\sub\deep\d.gif"]
        );
        // re-crawl is idempotent
        crawl(&s, &scopes, &Ignore::defaults(), false, &|| false);
        assert_eq!(s.lock().unwrap().stats().unwrap().files, 4);
    }

    #[test]
    fn crawl_and_purge_skip_directories_with_a_valid_cache_tag() {
        let d = crate::tier1::test_tmp();
        let r = d.path();
        let put = |rel: &str, body: &[u8]| {
            let p = r.join(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, body).unwrap();
        };
        let mut sig = winseek_folder::CACHEDIR_SIGNATURE.to_vec();
        sig.extend_from_slice(b"\n# cache\n");
        put(r"a.jpg", b"x");
        put(r"cache\blob.jpg", b"x");
        put(r"cache\sub\deep.jpg", b"x");
        put(r"cache\CACHEDIR.TAG", &sig);
        put(r"ordinary\b.jpg", b"x");
        put(r"ordinary\CACHEDIR.TAG", b"not a cache tag");
        let scopes = Scopes {
            include: vec![r.to_string_lossy().into_owned()],
            ..Default::default()
        };
        let s = store();
        let st = crawl(&s, &scopes, &Ignore::defaults(), false, &|| false);
        let got: Vec<String> = paths(&s)
            .into_iter()
            .map(|p| p.strip_prefix(&*r.to_string_lossy()).unwrap().to_string())
            .collect();
        assert_eq!(got, [r"\a.jpg", r"\ordinary\b.jpg"], "{st:?}");

        // A chosen root that is itself a cache directory is not crawled.
        let root = crate::tier1::test_tmp();
        fs::write(root.path().join("CACHEDIR.TAG"), &sig).unwrap();
        fs::write(root.path().join("x.jpg"), b"x").unwrap();
        let root_scopes = Scopes {
            include: vec![root.path().to_string_lossy().into_owned()],
            ..Default::default()
        };
        let rs = store();
        let st = crawl(&rs, &root_scopes, &Ignore::defaults(), false, &|| false);
        assert_eq!(st.upserted, 0);
        assert!(paths(&rs).is_empty());

        // Rows already indexed before the tag appeared are removed by the stale purge.
        let old = crate::tier1::test_tmp();
        let or = old.path();
        fs::create_dir_all(or.join("cache")).unwrap();
        fs::write(or.join("cache").join("old.jpg"), b"x").unwrap();
        let oscopes = Scopes {
            include: vec![or.to_string_lossy().into_owned()],
            ..Default::default()
        };
        let os = store();
        assert_eq!(
            crawl(&os, &oscopes, &Ignore::defaults(), false, &|| false).upserted,
            1
        );
        fs::write(or.join("cache").join("CACHEDIR.TAG"), &sig).unwrap();
        assert_eq!(purge_stale(&os, &oscopes, &Ignore::defaults(), false), 1);
        assert!(paths(&os).is_empty());
    }

    #[test]
    fn kinds_by_extension() {
        assert_eq!(kind_of("a.JPG", false), Some(KIND_IMAGE));
        assert_eq!(
            kind_of("IMG_1.HEIC", false),
            Some(KIND_IMAGE),
            "decoded through the Windows codec"
        );
        for doc in [
            "a.docx", "a.XLSX", "a.pptx", "a.odt", "a.txt", "a.md", "a.csv", "a.log", "a.rtf",
            "a.doc", "a.xls", "a.ppt", "a.SVG",
        ] {
            assert_eq!(kind_of(doc, false), Some(KIND_DOC), "{doc}");
        }
        assert_eq!(kind_of("Invoice.PDF", false), Some(KIND_PDF));
        assert_eq!(kind_of(r"D:\Media\Trip.MKV", false), Some(KIND_VIDEO));
        assert_eq!(kind_of("memo.m4a", false), Some(KIND_AUDIO));
        assert_eq!(
            kind_of("app.ts", false),
            None,
            "ts stays TypeScript, never video"
        );
        assert_eq!(kind_of("a.pdf", true), Some(KIND_PDF));
        for code in ["a.rs", "a.PY", "a.tsx", "a.json", "b.c"] {
            assert_eq!(kind_of(code, false), None, "{code} needs the opt-in");
            assert_eq!(kind_of(code, true), Some(KIND_CODE), "{code}");
        }
        for code in [
            "a.pyx", "a.hxx", "a.cts", "a.groovy", "a.fs", "a.fish", "a.pl", "a.pm", "a.astro",
            "a.gql", "a.hcl", "a.nix", "a.zig", "a.cljs", "a.elm", "a.mli", "a.vim", "a.el",
            "a.lisp", "a.asm", "a.s", "a.metal", "a.glsl", "a.hlsl", "a.wgsl", "a.cu", "a.cuh",
            "a.ino", "a.v", "a.sv", "a.tex", "a.mk",
        ] {
            assert_eq!(kind_of(code, true), Some(KIND_CODE), "{code}");
        }
        for named in [
            "Makefile",
            "makefile",
            "GNUmakefile",
            "Dockerfile",
            "Containerfile",
            "Justfile",
            "Rakefile",
            "Gemfile",
            "Podfile",
            "Brewfile",
            "Procfile",
            "Vagrantfile",
            "Jenkinsfile",
            "Dockerfile.dev",
            "dockerfile.prod",
        ] {
            assert_eq!(kind_of(named, true), Some(KIND_CODE), "{named}");
        }
        for no in [
            "a.exe",
            "a.dll",
            "a",
            "app.min.js",
            "x.js.map",
            "package-lock.json",
            "vendor/x.go",
            "Makefile.bak",
            "makefile2",
        ] {
            assert_eq!(kind_of(no, true), None, "{no}");
        }
    }

    #[test]
    fn licenses_are_never_code_and_prose_gains_the_doc_flavours_in_a_project() {
        // Extension-less license names reach the code branch and are rejected there; a
        // LICENSE.md outside a project is a document like any other text file.
        for lic in ["LICENSE", "COPYING", "COPYING.LESSER", "NOTICE"] {
            assert_eq!(kind_of(lic, true), None, "{lic}");
        }
        // In a project the prose extensions would join the code index - except licenses.
        assert_eq!(kind_in("LICENSE.md", true, true), None, "license prose");
        assert_eq!(
            kind_in("CHANGELOG.md", true, true),
            Some(KIND_CODE),
            "real prose stays"
        );
        for prose in ["docs/a.adoc", "notes.org", "spec.typ"] {
            assert_eq!(kind_in(prose, true, true), Some(KIND_CODE), "{prose}");
            assert_eq!(
                kind_in(prose, true, false),
                None,
                "{prose} outside a project"
            );
        }
    }

    #[test]
    fn crawl_picks_documents_always_and_code_only_when_opted_in_honouring_gitignore() {
        let d = crate::tier1::test_tmp();
        let r = d.path();
        let files = [
            ("notes.txt", "n"),
            ("deck.pptx", "n"),
            ("main.rs", "n"),
            ("gen/out.rs", "n"),
            ("gen/readme.md", "n"),
            ("sub/lib.rs", "n"),
            ("sub/skipme.rs", "n"),
            ("sub/keep.log", "n"),
            (".gitignore", "gen/\n*.log\n"),
            ("sub/.gitignore", "skipme.rs\n!keep.log\n"),
        ];
        for (f, c) in files {
            let p = r.join(f);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, c).unwrap();
        }
        let scopes = Scopes {
            include: vec![r.to_string_lossy().into_owned()],
            exclude: vec![],
            ..Default::default()
        };
        let rel = |s: &Mutex<Store>| -> Vec<String> {
            paths(s)
                .into_iter()
                .map(|p| {
                    p.strip_prefix(&*r.to_string_lossy())
                        .unwrap()
                        .trim_start_matches('\\')
                        .to_string()
                })
                .collect()
        };
        let off = store();
        crawl(&off, &scopes, &Ignore::defaults(), false, &|| false);
        assert_eq!(
            rel(&off),
            [
                r"deck.pptx",
                r"gen\readme.md",
                r"notes.txt",
                r"sub\keep.log"
            ]
        );

        let on = store();
        crawl(&on, &scopes, &Ignore::defaults(), true, &|| false);
        assert_eq!(
            rel(&on),
            [
                r"deck.pptx",
                r"gen\readme.md",
                r"main.rs",
                r"notes.txt",
                r"sub\keep.log",
                r"sub\lib.rs"
            ]
        );
        // documents are never filtered by .gitignore; kinds are recorded
        let kinds: Vec<(String, String)> = on
            .lock()
            .unwrap()
            .next_pending(100)
            .unwrap()
            .into_iter()
            .map(|f| (f.path.rsplit('\\').next().unwrap().to_string(), f.kind))
            .collect();
        assert!(kinds.contains(&("main.rs".into(), "code".into())));
        assert!(kinds.contains(&("notes.txt".into(), "doc".into())));
    }

    #[test]
    fn crawl_lets_git_decide_inside_a_repository() {
        if !std::process::Command::new("git")
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success())
        {
            eprintln!("skipping: no git binary");
            return;
        }
        let d = crate::tier1::test_tmp();
        let r = d.path();
        let st = std::process::Command::new("git")
            .args(["init", "-q"])
            .current_dir(r)
            .output()
            .unwrap();
        assert!(st.status.success(), "git init failed");
        let files = [
            ("main.rs", "n"),
            ("gen/out.rs", "n"),
            ("notes.txt", "n"),
            // Only git knows this one: .git/info/exclude is invisible to the .gitignore chain.
            (".git/info/exclude", "gen/\n"),
        ];
        for (f, c) in files {
            let p = r.join(f);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, c).unwrap();
        }
        let scopes = Scopes {
            include: vec![r.to_string_lossy().into_owned()],
            exclude: vec![],
            ..Default::default()
        };
        let rel = |s: &Mutex<Store>| -> Vec<String> {
            paths(s)
                .into_iter()
                .map(|p| {
                    p.strip_prefix(&*r.to_string_lossy())
                        .unwrap()
                        .trim_start_matches('\\')
                        .to_string()
                })
                .collect()
        };
        let on = store();
        crawl(&on, &scopes, &Ignore::defaults(), true, &|| false);
        assert_eq!(
            rel(&on),
            ["main.rs", "notes.txt"],
            "git's info/exclude keeps gen/ out even though no .gitignore mentions it"
        );
    }

    #[test]
    fn kind_in_a_code_project_reads_only_screenshots_unless_code_search_is_on() {
        let p = r"D:\w\proj";
        for off in [false, true] {
            assert_eq!(
                kind_in(&format!(r"{p}\Screenshot 2024-01-01.png"), off, true),
                Some(KIND_IMAGE),
                "screenshot, code {off}"
            );
            assert_eq!(
                kind_in(&format!(r"{p}\assets\hero.jpg"), off, true),
                None,
                "photo, code {off}"
            );
            assert_eq!(
                kind_in(&format!(r"{p}\spec.pdf"), off, true),
                None,
                "pdf, code {off}"
            );
            assert_eq!(
                kind_in(&format!(r"{p}\clip.mp4"), off, true),
                None,
                "video, code {off}"
            );
        }
        assert_eq!(kind_in(&format!(r"{p}\src\main.rs"), false, true), None);
        assert_eq!(kind_in(&format!(r"{p}\notes.docx"), false, true), None);
        assert_eq!(
            kind_in(&format!(r"{p}\src\main.rs"), true, true),
            Some(KIND_CODE)
        );
        assert_eq!(
            kind_in(&format!(r"{p}\README.md"), true, true),
            Some(KIND_CODE),
            "project prose joins the code index"
        );
        assert_eq!(
            kind_in(&format!(r"{p}\a.ipynb"), true, true),
            Some(KIND_CODE)
        );
        assert_eq!(kind_in(&format!(r"{p}\notes.docx"), true, true), None);
        assert_eq!(kind_in(&format!(r"{p}\vendor\x.go"), true, true), None);
        assert_eq!(kind_in(&format!(r"{p}\.env"), true, true), None);
        // outside a project nothing changes
        assert_eq!(
            kind_in(r"D:\w\Photos\a.jpg", false, false),
            Some(KIND_IMAGE)
        );
        assert_eq!(
            kind_in(r"D:\w\Docs\notes.docx", false, false),
            Some(KIND_DOC)
        );
    }

    fn rel_paths(s: &Mutex<Store>, root: &Path) -> Vec<String> {
        paths(s)
            .into_iter()
            .map(|p| {
                p.strip_prefix(&*root.to_string_lossy())
                    .unwrap()
                    .trim_start_matches('\\')
                    .replace('\\', "/")
            })
            .collect()
    }

    #[test]
    fn crawl_inside_a_project_skips_photos_and_docs_but_keeps_screenshots() {
        let d = crate::tier1::test_tmp();
        let r = d.path();
        for (f, c) in [
            ("proj/Cargo.toml", "[package]"),
            ("proj/src/main.rs", "fn main(){}"),
            ("proj/docs/Screenshot 1.png", "x"),
            ("proj/docs/photo.jpg", "x"),
            ("proj/docs/spec.docx", "x"),
            ("Photos/trip.jpg", "x"),
            ("Docs/spec.docx", "x"),
        ] {
            let p = r.join(f);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, c).unwrap();
        }
        let scopes = Scopes {
            include: vec![r.to_string_lossy().into_owned()],
            exclude: vec![],
            ..Default::default()
        };
        let off = store();
        crawl(&off, &scopes, &Ignore::defaults(), false, &|| false);
        assert_eq!(
            rel_paths(&off, r),
            [
                "Docs/spec.docx",
                "Photos/trip.jpg",
                "proj/docs/Screenshot 1.png"
            ]
        );
        let on = store();
        crawl(&on, &scopes, &Ignore::defaults(), true, &|| false);
        assert_eq!(
            rel_paths(&on, r),
            [
                "Docs/spec.docx",
                "Photos/trip.jpg",
                "proj/Cargo.toml",
                "proj/docs/Screenshot 1.png",
                "proj/src/main.rs"
            ]
        );
        // A chosen root inside a project is read whole: only project folders found inside it
        // are gated.
        let inner = Scopes {
            include: vec![r.join("proj").join("docs").to_string_lossy().into_owned()],
            exclude: vec![],
            ..Default::default()
        };
        let s = store();
        crawl(&s, &inner, &Ignore::defaults(), false, &|| false);
        assert_eq!(
            rel_paths(&s, r),
            [
                "proj/docs/Screenshot 1.png",
                "proj/docs/photo.jpg",
                "proj/docs/spec.docx"
            ],
            "the chosen folder is indexed whole despite the enclosing project"
        );
    }

    #[test]
    fn chosen_root_with_project_markers_is_read_whole_but_nested_projects_are_gated() {
        let d = crate::tier1::test_tmp();
        let r = d.path().join("notes");
        for (f, c) in [
            // The chosen folder holds project markers itself.
            ("Cargo.toml", "[package]"),
            ("package.json", "{}"),
            (".git", "gitdir: x"),
            ("todo.docx", "x"),
            ("photo.jpg", "x"),
            // A .git-only subfolder is not a code project.
            ("pics/.git", "gitdir: x"),
            ("pics/trip.jpg", "x"),
            // A real project folder found inside the chosen root is gated.
            ("repo/Cargo.toml", "[package]"),
            ("repo/main.rs", "fn main(){}"),
            ("repo/design.docx", "x"),
            ("repo/assets/hero.jpg", "x"),
            ("repo/docs/Screenshot 1.png", "x"),
        ] {
            let p = r.join(f);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, c).unwrap();
        }
        let scopes = Scopes {
            include: vec![r.to_string_lossy().into_owned()],
            exclude: vec![],
            ..Default::default()
        };
        let off = store();
        crawl(&off, &scopes, &Ignore::defaults(), false, &|| false);
        assert_eq!(
            rel_paths(&off, &r),
            [
                "photo.jpg",
                "pics/trip.jpg",
                "repo/docs/Screenshot 1.png",
                "todo.docx"
            ],
            "root documents/photos and .git-only folders are read; a project folder inside is gated"
        );
        let on = store();
        crawl(&on, &scopes, &Ignore::defaults(), true, &|| false);
        assert_eq!(
            rel_paths(&on, &r),
            [
                "Cargo.toml",
                "package.json",
                "photo.jpg",
                "pics/trip.jpg",
                "repo/Cargo.toml",
                "repo/docs/Screenshot 1.png",
                "repo/main.rs",
                "todo.docx"
            ]
        );
    }

    #[test]
    fn moved_in_folder_is_gated_like_a_nested_project() {
        let d = crate::tier1::test_tmp();
        let r = d.path();
        for (f, c) in [
            ("proj/Cargo.toml", "[package]"),
            ("proj/main.rs", "fn main(){}"),
            ("proj/photo.jpg", "x"),
            ("proj/Screenshot 1.png", "x"),
        ] {
            let p = r.join(f);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, c).unwrap();
        }
        let scopes = Scopes {
            include: vec![r.to_string_lossy().into_owned()],
            exclude: vec![],
            ..Default::default()
        };
        let s = store();
        crawl_moved_in(
            &s,
            &scopes,
            &Ignore::defaults(),
            true,
            &r.join("proj"),
            &|| false,
        );
        assert_eq!(
            rel_paths(&s, r),
            [
                "proj/Cargo.toml",
                "proj/Screenshot 1.png",
                "proj/main.rs"
            ],
            "a moved-in project folder is a subfolder of the chosen root, not a chosen root"
        );
    }

    #[test]
    fn crawl_skips_dataset_folders_and_secret_names_even_with_an_empty_ignore_list() {
        let d = crate::tier1::test_tmp();
        let r = d.path();
        let mut files: Vec<String> = [
            "Photos/trip.jpg",
            "keys/server.pem",
            "keys/notes.txt",
            ".ssh/readme.txt",
            "datasets/a.jpg",
            "faces/labels.csv",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        files.extend((0..25).map(|i| format!("faces/p{i}.jpg")));
        files.extend((0..220).map(|i| format!("frames/{i:06}.jpg")));
        files.extend((0..220).map(|i| format!("camera/IMG_{i:04}.jpg")));
        for f in &files {
            let p = r.join(f);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, b"x").unwrap();
        }
        let scopes = Scopes {
            include: vec![r.to_string_lossy().into_owned()],
            exclude: vec![],
            ..Default::default()
        };
        let s = store();
        crawl(&s, &scopes, &Ignore::new::<&str>(&[]), false, &|| false);
        let got = rel_paths(&s, r);
        assert!(
            got.contains(&"Photos/trip.jpg".to_string()),
            "{} of {got:?}",
            got.len()
        );
        assert!(
            got.contains(&"keys/notes.txt".to_string()),
            "only the key file is denied"
        );
        assert!(
            !got.iter().any(|p| p.ends_with(".pem")
                || p.starts_with(".ssh")
                || p.starts_with("datasets/")
                || p.starts_with("faces/")
                || p.starts_with("frames/")),
            "{got:?}"
        );
        assert_eq!(
            got.iter().filter(|p| p.starts_with("camera/")).count(),
            220,
            "a camera roll is not a dataset"
        );
        // the user's own include root is exempt from the dataset rule
        let explicit = Scopes {
            include: vec![r.join("datasets").to_string_lossy().into_owned()],
            exclude: vec![],
            ..Default::default()
        };
        let e = store();
        crawl(&e, &explicit, &Ignore::new::<&str>(&[]), false, &|| false);
        assert_eq!(rel_paths(&e, r), ["datasets/a.jpg"]);
    }

    #[test]
    fn purge_removes_rows_that_break_todays_rules_and_keeps_the_rest() {
        let d = crate::tier1::test_tmp();
        let r = d.path();
        for (f, c) in [
            ("Photos/trip.jpg", "x"),
            ("keys/server.pem", "x"),
            ("proj/package.json", "{}"),
            ("proj/img/photo.jpg", "x"),
            ("proj/img/Screenshot 1.png", "x"),
        ] {
            let p = r.join(f);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, c).unwrap();
        }
        let s = store();
        {
            // rows as an older build would have written them
            let mut g = s.lock().unwrap();
            for (n, f) in [
                "Photos/trip.jpg",
                "keys/server.pem",
                "proj/img/photo.jpg",
                "proj/img/Screenshot 1.png",
            ]
            .iter()
            .enumerate()
            {
                let p = r.join(f).to_string_lossy().replace('/', "\\");
                let key = winseek_store::FileKey {
                    vol_guid: "v".into(),
                    frn: n as u64 + 1,
                };
                g.upsert_file(&key, &p, 1, 1, "image").unwrap();
            }
        }
        let scopes = Scopes {
            include: vec![r.to_string_lossy().into_owned()],
            exclude: vec![],
            ..Default::default()
        };
        assert_eq!(
            purge_stale(&s, &scopes, &Ignore::new::<&str>(&[]), false),
            2
        );
        assert_eq!(
            rel_paths(&s, r),
            ["Photos/trip.jpg", "proj/img/Screenshot 1.png"]
        );
        let none = Scopes::default();
        assert_eq!(
            purge_stale(&s, &none, &Ignore::defaults(), false),
            0,
            "an empty scope never wipes the index"
        );
    }

    #[test]
    fn purge_keeps_a_chosen_roots_own_documents_but_drops_gated_project_files() {
        let d = crate::tier1::test_tmp();
        let r = d.path();
        for (f, c) in [
            ("package.json", "{}"),
            (".git", "gitdir: x"),
            ("notes.docx", "x"),
            ("repo/Cargo.toml", "[package]"),
            ("repo/design.docx", "x"),
            ("repo/main.rs", "fn main(){}"),
            ("repo/flower.jpg", "x"),
        ] {
            let p = r.join(f);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, c).unwrap();
        }
        let s = store();
        {
            let mut g = s.lock().unwrap();
            for (n, (f, kind)) in [
                ("notes.docx", "doc"),
                ("repo/design.docx", "doc"),
                ("repo/main.rs", "code"),
                ("repo/flower.jpg", "image"),
            ]
            .iter()
            .enumerate()
            {
                let p = r.join(f).to_string_lossy().replace('/', "\\");
                let key = winseek_store::FileKey {
                    vol_guid: "v".into(),
                    frn: n as u64 + 1,
                };
                g.upsert_file(&key, &p, 1, 1, kind).unwrap();
            }
        }
        let scopes = Scopes {
            include: vec![r.to_string_lossy().into_owned()],
            exclude: vec![],
            ..Default::default()
        };
        // The chosen root's own document stays; inside the nested project only the screenshot
        // (none here) survives when code search is off.
        assert_eq!(
            purge_stale(&s, &scopes, &Ignore::new::<&str>(&[]), false),
            3
        );
        assert_eq!(rel_paths(&s, r), ["notes.docx"]);
    }

    #[test]
    fn crawl_stops_on_request() {
        let d = crate::tier1::test_tmp();
        fs::write(d.path().join("a.jpg"), b"x").unwrap();
        let scopes = Scopes {
            include: vec![d.path().to_string_lossy().into_owned()],
            ..Default::default()
        };
        let s = store();
        assert_eq!(
            crawl(&s, &scopes, &Ignore::defaults(), false, &|| true).upserted,
            0
        );
    }
}
